//! Opt-in public-fixture benchmark of the production discovery manager.
//!
//! Build with --no-default-features --features database,scan-runtime. Arguments
//! are absolute FACTS.json FROZEN_LABELS.json NEW_RECEIPTS.jsonl hosted|super
//! --validate-only|--seed-only|--stage-check|--planner-repair-check|
//! --selector-argument-check|--continue-research-check|--planner-progress-check|
//! --credit-scope-check|--branch-binding-check|--continue-selection-check|
//! --media-kind-clause-check|--dispatch.
//! Dispatch additionally requires FERREX_DISCOVERY_BENCHMARK_DISPATCH=1 and an
//! empty local DATABASE_URL named ferrex_discovery_benchmark_*. This program
//! never creates/drops databases, reads live catalog data, or resets a ledger.
//! Expected labels are evaluation-only and never enter runtime/provider inputs.

#[cfg(feature = "database")]
mod benchmark {
    use async_trait::async_trait;
    use chrono::Utc;
    use ferrex_core::{
        api::types::{
            intelligence::{
                IntelligenceModelStatus, IntelligenceProviderStatus,
            },
            lab::HardFilters,
            live_collections::CreateLiveCollectionFromProposalRequest,
            semantic_discovery::*,
        },
        application::intelligence_runtime::{
            IntelligenceRunManager, IntelligenceRunManagerConfig,
            semantic_discovery::pipeline::DiscoveryPipelineProvider,
        },
        database::{
            repositories::{
                content_access::PostgresContentAccessRepository,
                intelligence::PostgresIntelligenceRepository,
                live_collections::LiveCollectionRepository,
                query::PostgresQueryRepository,
                semantic_discovery::SemanticDiscoveryRepository,
            },
            repository_ports::{
                content_access::ContentAccessRepository,
                tmdb_metadata::TmdbMetadataRepository,
            },
        },
        domain::{content_access::AuthorizedCorpus, intelligence::*},
        infra::intelligence::{
            DiscoveryChatTurnRequest, DiscoveryChatTurnResponse,
            DiscoveryClassificationRequest, DiscoveryClassificationResponse,
            DiscoveryGenerationStage, DiscoveryReliabilityProvider,
            DiscoveryResearchRequest, DiscoveryResearchResponse, SUPER_MODEL,
        },
        types::{
            details::EnhancedMovieDetails,
            files::MediaFile,
            media::MovieReference,
            titles::MovieTitle,
            urls::{MovieURL, UrlLike},
        },
    };
    use ferrex_model::{LibraryId, MediaID, MovieID};
    use serde::{Deserialize, Serialize};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use sqlx::{
        PgPool,
        postgres::{PgConnectOptions, PgPoolOptions},
    };
    use std::{
        collections::{BTreeSet, HashSet},
        fs::{File, OpenOptions},
        io::Write,
        path::{Path, PathBuf},
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, Instant},
    };
    use uuid::Uuid;

    type Result<T> =
        std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
    // This bounds the complete multi-case comparison, including Continue.
    // Each production query retains its own unchanged dispatch/tool bounds.
    const MAX_CALLS: usize = 512;

    #[derive(Deserialize, Serialize)]
    #[serde(deny_unknown_fields)]
    struct Facts {
        version: u32,
        fixture_kind: String,
        frozen_at_epoch_seconds: i64,
        /// These are fixture construction facts, never benchmark answer labels.
        provenance: String,
        movies: Vec<Movie>,
        cases: Vec<Case>,
    }
    #[derive(Deserialize, Serialize)]
    #[serde(deny_unknown_fields)]
    struct Movie {
        tmdb_id: u64,
        title: String,
        release_date: String,
        overview: Option<String>,
        runtime: Option<u32>,
        genres: Vec<Value>,
        cast: Vec<Value>,
        crew: Vec<Value>,
        /// Completeness applies to the explicitly controlled fixture, not a
        /// claim that a curated list reproduces the complete live TMDB catalog.
        complete_fixture_fields: Vec<String>,
        sources: Vec<String>,
    }
    #[derive(Clone, Deserialize, Serialize)]
    #[serde(deny_unknown_fields)]
    struct Case {
        id: String,
        prompt: String,
        #[serde(default = "default_count")]
        target_count: usize,
        #[serde(default)]
        unavailable_tmdb_ids: Vec<u64>,
        #[serde(default)]
        require_deterministic: bool,
        #[serde(default)]
        save_exact_over_eight: bool,
        #[serde(default)]
        continue_count: u32,
    }
    fn default_count() -> usize {
        12
    }

    mod selector_checks {
        include!("support/discovery_runtime_benchmark_selector_checks.rs");
    }
    mod continue_checks {
        include!("support/discovery_runtime_benchmark_continue_checks.rs");
    }
    mod continue_selection_checks {
        include!(
            "support/discovery_runtime_benchmark_continue_selection_checks.rs"
        );
    }
    mod planner_progress_checks {
        include!(
            "support/discovery_runtime_benchmark_planner_progress_checks.rs"
        );
    }
    mod credit_scope_checks {
        include!("support/discovery_runtime_benchmark_credit_scope_checks.rs");
    }
    mod branch_binding_checks {
        include!(
            "support/discovery_runtime_benchmark_branch_binding_checks.rs"
        );
    }
    mod media_kind_clause_checks {
        include!(
            "support/discovery_runtime_benchmark_media_kind_clause_checks.rs"
        );
    }

    fn digest(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }
    fn stable_id(label: &str) -> Uuid {
        let hash = Sha256::digest(label.as_bytes());
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&hash[..16]);
        Uuid::from_bytes(bytes)
    }
    fn read_bounded(path: &Path) -> Result<Vec<u8>> {
        if !path.is_absolute() {
            return Err("benchmark input paths must be absolute".into());
        }
        let bytes = std::fs::read(path)?;
        if bytes.len() > 2 * 1024 * 1024 {
            return Err("benchmark input exceeds 2 MiB".into());
        }
        Ok(bytes)
    }
    fn details(
        movie: &Movie,
        at: i64,
        poster: Uuid,
    ) -> Result<EnhancedMovieDetails> {
        // Option fields deserialize as None; explicitly provide all mandatory
        // collections. No invented ratings, plot endings, keyword gold or URLs.
        Ok(serde_json::from_value(json!({
            "id":movie.tmdb_id, "title":movie.title, "release_date":movie.release_date,
            "overview":movie.overview, "runtime":movie.runtime, "original_language":"en",
            "metadata_coverage":movie.complete_fixture_fields.iter().map(|field| json!({"field":field,"scope":"movie","fetched_at":at})).collect::<Vec<_>>(),
            "genres":movie.genres, "cast":movie.cast, "crew":movie.crew,
            "images":{"posters":[],"backdrops":[],"logos":[],"stills":[]}, "external_ids":{}, "primary_poster_iid":poster,
            "content_ratings":[], "release_dates":[], "spoken_languages":[], "production_companies":[],
            "production_countries":[], "videos":[], "keywords":[], "alternative_titles":[], "translations":[],
            "recommendations":[], "similar":[], "collection":null
        }))?)
    }
    fn validate(facts: &Facts, gold: &Value) -> Result<()> {
        if facts.version != 1
            || facts.fixture_kind != "controlled_public_metadata"
            || facts.frozen_at_epoch_seconds <= 0
            || facts.frozen_at_epoch_seconds > Utc::now().timestamp() + 300
            || facts.provenance.is_empty()
            || facts.provenance.len() > 4000
            || !(10..=64).contains(&facts.movies.len())
            || !(1..=8).contains(&facts.cases.len())
            || gold.get("version") != Some(&json!(1))
            || gold.get("frozen_before_runtime_tuning") != Some(&json!(true))
        {
            return Err("bounded controlled facts and frozen pre-tuning labels are required".into());
        }
        let mut ids = BTreeSet::new();
        for movie in &facts.movies {
            if movie.tmdb_id == 0
                || !ids.insert(movie.tmdb_id)
                || movie.title.is_empty()
                || movie.title.len() > 256
                || chrono::NaiveDate::parse_from_str(
                    &movie.release_date,
                    "%Y-%m-%d",
                )
                .is_err()
                || movie.overview.as_ref().is_some_and(|v| v.len() > 4000)
                || movie.cast.len() > 256
                || movie.crew.len() > 512
                || movie.sources.is_empty()
                || movie.sources.len() > 8
                || movie.sources.iter().any(|source| {
                    url::Url::parse(source).map_or(true, |u| {
                        u.scheme() != "https"
                            || u.host_str().is_none()
                            || !u.username().is_empty()
                            || u.password().is_some()
                    })
                })
                || movie.complete_fixture_fields.iter().any(|field| {
                    !matches!(
                        field.as_str(),
                        "title"
                            | "release_date"
                            | "overview"
                            | "runtime"
                            | "genres"
                            | "cast"
                            | "crew"
                            | "original_language"
                    )
                })
            {
                return Err("invalid bounded public movie fixture".into());
            }
            details(movie, 1700000000, Uuid::nil())?;
        }
        let mut cases = BTreeSet::new();
        for case in &facts.cases {
            if case.id.is_empty()
                || case.id.len() > 64
                || !case
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || !cases.insert(&case.id)
                || case.prompt.is_empty()
                || case.prompt.len() > 2000
                || !(1..=64).contains(&case.target_count)
                || case.continue_count > 2
                || case.unavailable_tmdb_ids.iter().any(|id| !ids.contains(id))
                || (case.save_exact_over_eight
                    && (!case.require_deterministic || case.target_count <= 8))
            {
                return Err("invalid bounded benchmark case".into());
            }
        }
        Ok(())
    }

    struct Receipts(Mutex<File>);
    impl Receipts {
        fn create(path: &Path) -> Result<Arc<Self>> {
            if !path.is_absolute() {
                return Err("new receipt path must be absolute".into());
            }
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            Ok(Arc::new(Self(Mutex::new(options.open(path)?))))
        }
        fn write(&self, mut value: Value) -> Result<()> {
            value["at"] = json!(Utc::now().to_rfc3339());
            let mut file = self.0.lock().map_err(|_| "receipt lock failed")?;
            serde_json::to_writer(&mut *file, &value)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            Ok(())
        }
    }

    #[derive(Clone, Default, Serialize)]
    struct Counts {
        planning: usize,
        selection: usize,
        classification: usize,
        research: usize,
        cached_research: usize,
    }
    struct Recorder {
        real: DiscoveryReliabilityProvider,
        receipts: Arc<Receipts>,
        context: Mutex<String>,
        counts: Mutex<Counts>,
        calls: AtomicUsize,
        facts_hash: String,
    }
    impl Recorder {
        fn context(&self, case: &str) -> Result<()> {
            *self.context.lock().map_err(|_| "context lock failed")? =
                case.into();
            *self.counts.lock().map_err(|_| "count lock failed")? =
                Counts::default();
            Ok(())
        }
        fn begin<T: Serialize>(
            &self,
            kind: &str,
            request: &T,
        ) -> IntelligenceProviderResult<(usize, Instant, String)> {
            let seq = self.calls.fetch_add(1, Ordering::SeqCst);
            if seq >= MAX_CALLS {
                return Err(IntelligenceProviderError::InvalidRequest {
                    message: "benchmark invocation dispatch bound reached"
                        .into(),
                });
            }
            let request_hash = digest(
                &serde_json::to_vec(request)
                    .map_err(|_| self.record_error())?,
            );
            let mut request_projection = serde_json::to_value(request)
                .map_err(|_| self.record_error())?;
            if let Some(messages) = request_projection
                .get_mut("messages")
                .and_then(Value::as_array_mut)
            {
                for message in messages {
                    if let Some(fields) = message.as_object_mut() {
                        fields.retain(|key, _| {
                            matches!(
                                key.as_str(),
                                "role"
                                    | "content"
                                    | "tool_calls"
                                    | "tool_call_id"
                                    | "name"
                            )
                        });
                    }
                }
            }
            self.record(json!({"type":"provider_start","sequence":seq,"kind":kind,"request_sha256":request_hash,"request_projection":request_projection,"native_hidden_reasoning_recorded":false}))?;
            Ok((seq, Instant::now(), request_hash))
        }
        fn record_error(&self) -> IntelligenceProviderError {
            IntelligenceProviderError::Unavailable {
                message: "benchmark receipt could not be written".into(),
            }
        }
        fn record(&self, mut value: Value) -> IntelligenceProviderResult<()> {
            value["case"] =
                json!(*self.context.lock().map_err(|_| self.record_error())?);
            value["facts_sha256"] = json!(self.facts_hash);
            self.receipts.write(value).map_err(|_| self.record_error())
        }
        fn finish<T: Serialize>(
            &self,
            kind: &str,
            start: (usize, Instant, String),
            result: &IntelligenceProviderResult<T>,
            extra: Value,
        ) -> IntelligenceProviderResult<()> {
            self.record(json!({"type":"provider_end","kind":kind,"sequence":start.0,"latency_ms":start.1.elapsed().as_millis(),"request_sha256":start.2,"ok":result.is_ok(),
                "response":result.as_ref().ok(),"error_kind":result.as_ref().err().map(error_kind),"extra":extra,"ledger":self.real.budget_snapshot()?}))
        }
    }
    fn error_kind(error: &IntelligenceProviderError) -> &'static str {
        match error {
            IntelligenceProviderError::Unauthorized { .. } => "unauthorized",
            IntelligenceProviderError::RateLimited { .. } => "rate_limited",
            IntelligenceProviderError::Timeout { .. } => "timeout",
            IntelligenceProviderError::Cancelled { .. } => "cancelled",
            IntelligenceProviderError::ProviderStatus { .. } => {
                "provider_status"
            }
            IntelligenceProviderError::MalformedOutput { .. } => {
                "malformed_output"
            }
            IntelligenceProviderError::SchemaViolation { .. } => {
                "schema_violation"
            }
            IntelligenceProviderError::InvalidRequest { .. } => {
                "invalid_request"
            }
            _ => "other_provider_failure",
        }
    }
    #[async_trait]
    impl DiscoveryPipelineProvider for Recorder {
        fn hosted_only(&self) -> bool {
            self.real.hosted_only()
        }
        fn hosted_settings(
            &self,
            stage: DiscoveryGenerationStage,
        ) -> Option<ferrex_core::infra::intelligence::DiscoveryStageSettings>
        {
            Some(self.real.hosted_settings(stage))
        }
        fn paid_work_stopped(&self) -> bool {
            self.real
                .budget_snapshot()
                .map_or(true, |s| s.stopped_reason.is_some())
                || self.calls.load(Ordering::SeqCst) >= MAX_CALLS
        }
        async fn chat(
            &self,
            request: DiscoveryChatTurnRequest,
            options: IntelligenceProviderRequestOptions,
        ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
            let kind = if request.stage == DiscoveryGenerationStage::Planning {
                "planning"
            } else {
                "selection"
            };
            let start = self.begin(kind, &request)?;
            {
                let mut counts =
                    self.counts.lock().map_err(|_| self.record_error())?;
                if kind == "planning" {
                    counts.planning += 1;
                } else {
                    counts.selection += 1;
                }
            }
            let tools: Vec<_> = request
                .tools
                .iter()
                .map(|tool| &tool.name)
                .cloned()
                .collect();
            let result = self.real.complete_chat_turn(request, options).await;
            // Serialize only public answer/tool fields, not provider-specific
            // hidden reasoning or transport annotation fields in `message`.
            let answer = result.as_ref().ok().map(|r| json!({"content":r.content,"tool_calls":r.tool_calls,"model_snapshot":r.model_snapshot,"response_model":r.response_model,"provider":r.provider,"usage":r.usage}));
            self.finish(
                kind,
                start,
                &result.as_ref().map(|_| answer).map_err(Clone::clone),
                json!({"offered_tools":tools}),
            )?;
            result
        }
        async fn classify(
            &self,
            request: DiscoveryClassificationRequest,
            options: IntelligenceProviderRequestOptions,
        ) -> IntelligenceProviderResult<DiscoveryClassificationResponse>
        {
            let start = self.begin("classification", &request)?;
            self.counts
                .lock()
                .map_err(|_| self.record_error())?
                .classification += 1;
            let result = self.real.classify(request, options).await;
            self.finish("classification", start, &result, json!({}))?;
            result
        }
        async fn research(
            &self,
            request: DiscoveryResearchRequest,
            options: IntelligenceProviderRequestOptions,
        ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
            let start = self.begin("research", &request)?;
            self.counts
                .lock()
                .map_err(|_| self.record_error())?
                .research += 1;
            let result = self.real.research(request, options).await;
            if result.as_ref().is_ok_and(|r| r.cached) {
                self.counts
                    .lock()
                    .map_err(|_| self.record_error())?
                    .cached_research += 1;
            }
            self.finish("research", start, &result, json!({}))?;
            result
        }
    }

    // A v2 benchmark must never silently use an unrecorded incumbent provider.
    struct NoIncumbent;
    fn incumbent_error<T>() -> IntelligenceProviderResult<T> {
        Err(IntelligenceProviderError::InvalidRequest {
            message: "benchmark reached an unapproved incumbent provider path"
                .into(),
        })
    }
    #[async_trait]
    impl IntelligenceModelProvider for NoIncumbent {
        async fn discover_models(
            &self,
            _: IntelligenceProviderRequestOptions,
        ) -> IntelligenceProviderResult<Vec<IntelligenceModelStatus>> {
            incumbent_error()
        }
        async fn status(
            &self,
            _: IntelligenceProviderRequestOptions,
        ) -> IntelligenceProviderResult<IntelligenceProviderStatus> {
            incumbent_error()
        }
        async fn complete_chat(
            &self,
            _: IntelligenceChatCompletionRequest,
            _: IntelligenceProviderRequestOptions,
        ) -> IntelligenceProviderResult<IntelligenceChatCompletion> {
            incumbent_error()
        }
        async fn complete_action(
            &self,
            _: IntelligenceActionCompletionRequest,
            _: IntelligenceProviderRequestOptions,
        ) -> IntelligenceProviderResult<IntelligenceActionCompletion> {
            incumbent_error()
        }
    }

    fn scripted_expression_preview(
        expression: Value,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        let call = ferrex_core::infra::intelligence::DiscoveryToolCall {
            id: "scripted-expression-preview".into(),
            name: "expression_preview".into(),
            arguments: json!({"expression":expression}),
        };
        Ok(DiscoveryChatTurnResponse {
            message: json!({"role":"assistant","content":null,"tool_calls":[{"id":call.id,"type":"function","function":{"name":call.name,"arguments":serde_json::to_string(&call.arguments).unwrap()}}]}),
            content: None,
            tool_calls: vec![call],
            model_snapshot: "scripted-preview-no-model".into(),
            response_model: "scripted-preview-no-model".into(),
            provider: "scripted".into(),
            usage: json!({"cost":0,"scripted":true}),
        })
    }
    fn verify_scripted_preview(
        messages: &[Value],
        expression: &Value,
    ) -> IntelligenceProviderResult<()> {
        let result = messages
            .last()
            .filter(|message| {
                message["role"] == "tool"
                    && message["tool_call_id"] == "scripted-expression-preview"
            })
            .and_then(|message| message["content"].as_str())
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        if result
            .as_ref()
            .is_none_or(|result| result["expression"] != *expression)
        {
            return Err(IntelligenceProviderError::InvalidRequest {message:"Scripted planner did not receive the exact server-previewed complete expression".into()});
        }
        Ok(())
    }

    #[derive(Clone, Copy)]
    enum ScriptedPlanMode {
        Valid,
        OrphanThenMissingMappingThenValid,
        MissingMappingThenValid,
        EndpointRewriteThenCopy,
        UnsupportedV1ThenPreview,
        RepeatedOrphan,
        UnauthorizedTool,
    }
    impl ScriptedPlanMode {
        fn label(self) -> &'static str {
            match self {
                Self::Valid => "valid",
                Self::OrphanThenMissingMappingThenValid => {
                    "orphan_then_mapping_repair"
                }
                Self::MissingMappingThenValid => "mapping_repair",
                Self::EndpointRewriteThenCopy => {
                    "preview_range_endpoint_rewrite_repair"
                }
                Self::UnsupportedV1ThenPreview => {
                    "fresh_unsupported_v1_then_preview_v2_repair"
                }
                Self::RepeatedOrphan => "repair_exhausted",
                Self::UnauthorizedTool => "unauthorized_tool",
            }
        }
        fn planning_calls(self) -> usize {
            match self {
                Self::UnauthorizedTool => 1,
                Self::Valid => 2,
                Self::MissingMappingThenValid
                | Self::EndpointRewriteThenCopy
                | Self::UnsupportedV1ThenPreview => 3,
                Self::OrphanThenMissingMappingThenValid
                | Self::RepeatedOrphan => 4,
            }
        }
        fn expression(self) -> ferrex_core::query::expression::QueryExpression {
            ferrex_core::query::expression::compile_builder(
                if matches!(self, Self::EndpointRewriteThenCopy) {
                    "eq('media_kind','movie') and between('release_date', '1980-01-01', '1989-12-31')"
                } else {
                    "eq('media_kind','movie') and era(1980,1989)"
                },
            )
            .unwrap()
        }
        fn succeeds(self) -> bool {
            !matches!(self, Self::RepeatedOrphan | Self::UnauthorizedTool)
        }
    }

    struct ScriptedEraStage {
        mode: ScriptedPlanMode,
        planning: AtomicUsize,
        forbidden: AtomicUsize,
        packet_and_schema: Mutex<Option<(Value, Value)>>,
        feedback: Mutex<Vec<Value>>,
    }
    #[async_trait]
    impl DiscoveryPipelineProvider for ScriptedEraStage {
        async fn chat(
            &self,
            request: DiscoveryChatTurnRequest,
            _: IntelligenceProviderRequestOptions,
        ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
            if request.stage != DiscoveryGenerationStage::Planning {
                self.forbidden.fetch_add(1, Ordering::SeqCst);
                return incumbent_error();
            }
            let ordinal = self.planning.fetch_add(1, Ordering::SeqCst);
            if ordinal >= self.mode.planning_calls() {
                self.forbidden.fetch_add(1, Ordering::SeqCst);
                return incumbent_error();
            }
            let user = request
                .messages
                .iter()
                .find(|m| m["role"] == "user")
                .and_then(|m| m["content"].as_str())
                .ok_or_else(|| IntelligenceProviderError::InvalidRequest {
                    message: "stage check omitted public planning packet"
                        .into(),
                })?;
            let packet: Value = serde_json::from_str(user).map_err(|_| {
                IntelligenceProviderError::InvalidRequest {
                    message: "invalid stage check planning packet".into(),
                }
            })?;
            let schema = request.response_schema.ok_or_else(|| {
                IntelligenceProviderError::InvalidRequest {
                    message: "stage check requires production planner schema"
                        .into(),
                }
            })?;
            {
                let mut original = self.packet_and_schema.lock().unwrap();
                if let Some((initial_packet, initial_schema)) = &*original {
                    if initial_packet != &packet || initial_schema != &schema {
                        self.forbidden.fetch_add(1, Ordering::SeqCst);
                        return incumbent_error();
                    }
                } else {
                    *original = Some((packet.clone(), schema.clone()));
                }
            }
            let unsupported_v1 =
                matches!(self.mode, ScriptedPlanMode::UnsupportedV1ThenPreview);
            if (!unsupported_v1 && ordinal > 1)
                || (unsupported_v1 && ordinal == 1)
            {
                let repair_attempt =
                    if unsupported_v1 { 1 } else { ordinal - 1 };
                let feedback = request.messages.last()
                    .filter(|message| message["role"] == "user")
                    .and_then(|message| message["content"].as_str())
                    .filter(|text| text.starts_with("Repair the query plan using the validation report below."))
                    .and_then(|text| text.find('{').map(|start| &text[start..]))
                    .and_then(|text| serde_json::Deserializer::from_str(text).into_iter::<Value>().next())
                    .and_then(std::result::Result::ok)
                    .filter(|report| report["category"] == "query_plan_validation"
                        && report["attempt"].as_u64() == Some(repair_attempt as u64)
                        && report["error"].as_str().is_some_and(|error| !error.is_empty() && error.len() <= 256))
                    .ok_or_else(|| IntelligenceProviderError::InvalidRequest {
                        message: "scripted planner repair omitted bounded domain feedback".into(),
                    })?;
                self.feedback.lock().unwrap().push(feedback);
                if request
                    .messages
                    .iter()
                    .filter(|message| message["role"] == "assistant")
                    .count()
                    != ordinal
                {
                    self.forbidden.fetch_add(1, Ordering::SeqCst);
                    return incumbent_error();
                }
            }
            if matches!(self.mode, ScriptedPlanMode::UnauthorizedTool) {
                return Ok(DiscoveryChatTurnResponse {
                    message: json!({"role":"assistant","content":null,"tool_calls":[{"id":"unauthorized-call","type":"function","function":{"name":"arbitrary_tool","arguments":"{}"}}]}),
                    content: None,
                    tool_calls: vec![
                        ferrex_core::infra::intelligence::DiscoveryToolCall {
                            id: "unauthorized-call".into(),
                            name: "arbitrary_tool".into(),
                            arguments: json!({}),
                        },
                    ],
                    model_snapshot: "scripted-stage-check-no-model".into(),
                    response_model: "scripted-stage-check-no-model".into(),
                    provider: "scripted-stage-check".into(),
                    usage: json!({"cost":0,"scripted":true}),
                });
            }
            if unsupported_v1 && ordinal == 0 {
                let result = json!({"version":1,"explicit_filters":packet["immutable_explicit_filters"],"hard_filters":packet["immutable_explicit_filters"],"semantic_criteria":[],"assumptions":[],"recognized_clauses":packet["code_recognized_clauses"],"conflicts":[]});
                // Deliberately return a historical-shaped final answer. The
                // production manager must reject fresh v1 before publishing,
                // supply its bounded diagnostic, then allow an actual preview.
                let _: DiscoveryQueryPlan =
                    serde_json::from_value(result.clone()).unwrap();
                let content = serde_json::to_string(&result).unwrap();
                return Ok(DiscoveryChatTurnResponse {
                    message: json!({"role":"assistant","content":content}),
                    content: Some(content),
                    tool_calls: vec![],
                    model_snapshot: "scripted-stage-check-no-model".into(),
                    response_model: "scripted-stage-check-no-model".into(),
                    provider: "scripted".into(),
                    usage: json!({"cost":0,"scripted":true}),
                });
            }
            let expression = self.mode.expression();
            if (!unsupported_v1 && ordinal == 0)
                || (unsupported_v1 && ordinal == 1)
            {
                return scripted_expression_preview(
                    serde_json::to_value(&expression).unwrap(),
                );
            }
            if (!unsupported_v1 && ordinal == 1)
                || (unsupported_v1 && ordinal == 2)
            {
                verify_scripted_preview(
                    &request.messages,
                    &serde_json::to_value(&expression).unwrap(),
                )?;
            }
            let final_ordinal = ordinal - 1;
            let mut result = json!({"version":2,"explicit_filters":packet["immutable_explicit_filters"],"hard_filters":packet["immutable_explicit_filters"],"semantic_criteria":[],"assumptions":[],"recognized_clauses":packet["code_recognized_clauses"],"conflicts":[],
                "logic":{"result_limit":null,"classification_disposition":"deterministic","deterministic_filters":[{"id":"era","expression":expression}],"expression":{"op":"filter","id":"era"},"clause_mappings":[{"clause":packet["request"]["prompt"],"filter_ids":["era"],"criterion_ids":[]}]}});
            let orphan = matches!(self.mode, ScriptedPlanMode::RepeatedOrphan)
                || matches!(
                    self.mode,
                    ScriptedPlanMode::OrphanThenMissingMappingThenValid
                ) && final_ordinal == 0;
            let missing_mapping =
                matches!(self.mode, ScriptedPlanMode::MissingMappingThenValid)
                    && final_ordinal == 0
                    || matches!(
                        self.mode,
                        ScriptedPlanMode::OrphanThenMissingMappingThenValid
                    ) && final_ordinal == 1;
            if orphan {
                result["logic"]["deterministic_filters"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"id":"orphan","expression":expression}));
            }
            if missing_mapping {
                result["logic"]["clause_mappings"] = json!([]);
            }
            if matches!(self.mode, ScriptedPlanMode::EndpointRewriteThenCopy)
                && final_ordinal == 0
            {
                result["logic"]["deterministic_filters"][0]["expression"] = serde_json::to_value(ferrex_core::query::expression::compile_builder("eq('release_date', '1980-01-01') or eq('release_date', '1989-12-31')").unwrap()).unwrap();
            }
            IntelligenceJsonSchema::new("scripted_stage_check", schema)
                .validate(&result)?;
            let typed_plan: DiscoveryQueryPlan =
                serde_json::from_value(result.clone()).map_err(|_| {
                    IntelligenceProviderError::InvalidRequest {
                        message: "scripted plan DTO rejected".into(),
                    }
                })?;
            let typed_request: DiscoveryRequest =
                serde_json::from_value(packet["request"].clone()).map_err(
                    |_| IntelligenceProviderError::InvalidRequest {
                        message: "scripted request DTO rejected".into(),
                    },
                )?;
            if ferrex_core::application::discovery_constraints::validate_plan(
                typed_plan,
                &typed_request,
            )
            .is_err()
                != (orphan || missing_mapping)
            {
                self.forbidden.fetch_add(1, Ordering::SeqCst);
                return incumbent_error();
            }
            let content = serde_json::to_string(&result).map_err(|_| {
                IntelligenceProviderError::InvalidRequest {
                    message: "stage check serialization failed".into(),
                }
            })?;
            Ok(DiscoveryChatTurnResponse {
                message: json!({"role":"assistant","content":content}),
                content: Some(content),
                tool_calls: vec![],
                model_snapshot: "scripted-stage-check-no-model".into(),
                response_model: "scripted-stage-check-no-model".into(),
                provider: "scripted-stage-check".into(),
                usage: json!({"cost":0,"scripted":true}),
            })
        }
        async fn classify(
            &self,
            _: DiscoveryClassificationRequest,
            _: IntelligenceProviderRequestOptions,
        ) -> IntelligenceProviderResult<DiscoveryClassificationResponse>
        {
            self.forbidden.fetch_add(1, Ordering::SeqCst);
            incumbent_error()
        }
        async fn research(
            &self,
            _: DiscoveryResearchRequest,
            _: IntelligenceProviderRequestOptions,
        ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
            self.forbidden.fetch_add(1, Ordering::SeqCst);
            incumbent_error()
        }
    }

    async fn scripted_stage_check(
        pool: &PgPool,
        facts: &Facts,
        receipts: &Receipts,
        profile: DiscoveryPipelineProfile,
        facts_hash: &str,
        mode: ScriptedPlanMode,
    ) -> Result<()> {
        let mut case = facts.cases.iter().find(|case| case.id == "era_exact" && case.prompt == "movies released in 1980s").ok_or("stage check requires the unchanged era_exact public fixture case")?.clone();
        if !matches!(mode, ScriptedPlanMode::Valid) {
            case.id = format!("era_exact_{}", mode.label());
        }
        let (corpus, access, library) = seed(pool, facts, &case).await?;
        let stage = Arc::new(ScriptedEraStage {
            mode,
            planning: AtomicUsize::new(0),
            forbidden: AtomicUsize::new(0),
            packet_and_schema: Mutex::new(None),
            feedback: Mutex::new(Vec::new()),
        });
        let runtime = IntelligenceRunManager::from_repositories(
            IntelligenceRunManagerConfig {
                enabled: true,
                provider_name: "openrouter".into(),
                default_model: Some(SUPER_MODEL.into()),
                ..Default::default()
            },
            Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
            Arc::new(PostgresQueryRepository::new(pool.clone())),
            Arc::new(NoIncumbent),
        )
        .with_discovery_pipeline_provider(stage.clone());
        let repository =
            Arc::new(SemanticDiscoveryRepository::new(pool.clone()));
        let request = DiscoveryRequest {
            request_id: Uuid::new_v4(),
            pipeline: DiscoveryPipelineOptions {
                planner_profile: profile,
                selector_profile: profile,
                classifier_enabled: true,
                max_evaluated_candidates: 64,
            },
            prompt: case.prompt.clone(),
            library_ids: vec![library],
            filters: HardFilters::default(),
            reference_media_ids: vec![],
            pinned_media_ids: vec![],
            target_count: 8,
            use_watch_history: false,
            language: None,
        };
        let run = runtime
            .prepare_discovery(
                corpus.clone(),
                request,
                repository.clone(),
                access,
                None,
                false,
            )
            .await?;
        let proposal_id = run.proposal_id;
        let result = runtime.execute_discovery(run).await;
        let planning_calls = stage.planning.load(Ordering::SeqCst);
        let feedback = stage.feedback.lock().unwrap().clone();
        if planning_calls != mode.planning_calls()
            || stage.forbidden.load(Ordering::SeqCst) != 0
            || feedback.len() != mode.planning_calls().saturating_sub(2)
            || result.is_ok() != mode.succeeds()
        {
            return Err("scripted planner repair violated its final-answer/feedback/stage bound".into());
        }
        if !mode.succeeds() {
            let operation = repository
                .operation_for_proposal(&corpus, proposal_id)
                .await?;
            if operation.record.status
                != ferrex_core::api::types::lab::ProposalStatus::Failed
                || operation.record.proposal.is_some()
            {
                return Err(
                    "invalid planner output published a proposal".into()
                );
            }
            receipts.write(json!({"type":"scripted_planner_repair_check","scenario":mode.label(),"facts_sha256":facts_hash,"scripted":true,"paid_dispatch":false,"quality_measured":false,"planning_calls":planning_calls,"expression_preview_calls":usize::from(!matches!(mode,ScriptedPlanMode::UnauthorizedTool)),"final_answer_calls":if matches!(mode,ScriptedPlanMode::UnauthorizedTool) {0} else {planning_calls-1},"expression_rewrite_rejected":matches!(mode,ScriptedPlanMode::EndpointRewriteThenCopy),"fresh_v1_rejected":matches!(mode,ScriptedPlanMode::UnsupportedV1ThenPreview),"classification_calls":0,"research_calls":0,"selection_calls":0,"validation_feedback":feedback,"published_proposal":false,"operation":operation}))?;
            return Ok(());
        }
        let proposal = result?;
        if proposal
            .query_plan
            .as_ref()
            .is_none_or(|plan| plan.version != 2)
        {
            return Err(
                "Fresh scripted planner published a historical unbound plan"
                    .into(),
            );
        }
        let chosen: Vec<_> = proposal
            .choices
            .iter()
            .map(|choice| choice.media_id)
            .collect();
        let expected: HashSet<_> = facts
            .movies
            .iter()
            .filter(|movie| {
                ("1980"..="1989").contains(&&movie.release_date[..4])
            })
            .map(|movie| {
                MediaID::Movie(MovieID(stable_id(&format!(
                    "benchmark-{}-movie-{}",
                    case.id, movie.tmdb_id
                ))))
            })
            .collect();
        if chosen.len() <= 8
            || chosen.iter().copied().collect::<HashSet<_>>() != expected
            || chosen.len() != expected.len()
            || stage.forbidden.load(Ordering::SeqCst) != 0
            || planning_calls != mode.planning_calls()
        {
            return Err("scripted deterministic stage did not bypass classification/research/selection or preserve every exact era match".into());
        }
        let op = repository
            .operation_for_proposal(&corpus, proposal.id)
            .await?;
        let receipt = LiveCollectionRepository::new(pool.clone())
            .create_from_proposal(
                &corpus,
                CreateLiveCollectionFromProposalRequest {
                    request_id: Uuid::new_v4(),
                    authority: op.authority,
                    proposal_id: proposal.id,
                    proposal_revision: op
                        .proposal_revision
                        .ok_or("missing stage proposal revision")?,
                    evidence_revision: proposal
                        .evaluation
                        .as_ref()
                        .map(|snapshot| snapshot.revision.clone()),
                    reviewed_media_ids: chosen.clone(),
                    rule: op.rule,
                    title: "Scripted deterministic stage exact Save".into(),
                    refresh_interval_minutes: 60,
                    automatic: false,
                    pinned_media_ids: vec![],
                    excluded_media_ids: vec![],
                },
            )
            .await?;
        if receipt.members != chosen {
            return Err(
                "scripted deterministic stage Save changed reviewed identities"
                    .into(),
            );
        }
        receipts.write(json!({"type":if matches!(mode,ScriptedPlanMode::Valid) {"scripted_stage_check"} else {"scripted_planner_repair_check"},"scenario":mode.label(),"facts_sha256":facts_hash,"scripted":true,"paid_dispatch":false,"quality_measured":false,"planning_calls":planning_calls,"expression_preview_calls":usize::from(!matches!(mode,ScriptedPlanMode::UnauthorizedTool)),"final_answer_calls":if matches!(mode,ScriptedPlanMode::UnauthorizedTool) {0} else {planning_calls-1},"expression_rewrite_rejected":matches!(mode,ScriptedPlanMode::EndpointRewriteThenCopy),"fresh_v1_rejected":matches!(mode,ScriptedPlanMode::UnsupportedV1ThenPreview),"classification_calls":0,"research_calls":0,"selection_calls":0,"validation_feedback":feedback,"default_requested_count":8,"matched_count":chosen.len(),"expected_exact_media_ids":expected,"proposal":proposal,"save_receipt":receipt}))?;
        Ok(())
    }

    fn database_options(raw: &str) -> Result<PgConnectOptions> {
        let url = url::Url::parse(raw)
            .map_err(|_| "invalid benchmark database URL")?;
        let query: Vec<_> = url.query_pairs().collect();
        let mut keys = BTreeSet::new();
        for (key, _) in &query {
            if !keys.insert(key.as_ref())
                || !matches!(
                    key.as_ref(),
                    "sslmode"
                        | "application_name"
                        | "host"
                        | "port"
                        | "user"
                        | "dbname"
                )
            {
                return Err(
                    "invalid or repeated benchmark database option".into()
                );
            }
        }
        let name_in_path = url.path().trim_start_matches('/');
        let name_in_query = query
            .iter()
            .find(|(key, _)| key == "dbname")
            .map(|(_, value)| value.as_ref());
        if !name_in_path.is_empty() && name_in_query.is_some() {
            return Err(
                "benchmark database name must have one authority".into()
            );
        }
        let name = name_in_query.unwrap_or(name_in_path);
        let hosts: Vec<_> = url
            .query_pairs()
            .filter(|(key, _)| key == "host")
            .map(|(_, value)| value.into_owned())
            .collect();
        let socket = hosts.len() == 1 && {
            let path = Path::new(&hosts[0]);
            let parts: Vec<_> = path.components().collect();
            let base = parts.get(2).and_then(|part| part.as_os_str().to_str());
            path.is_absolute()
                && parts.first() == Some(&std::path::Component::RootDir)
                && parts.get(1).is_some_and(|part| part.as_os_str() == "tmp")
                && base.is_some_and(|name| {
                    name.starts_with("ferrex-discovery-benchmark-")
                        && name.len() > "ferrex-discovery-benchmark-".len()
                })
                && (parts.len() == 3
                    || (parts.len() == 5
                        && parts[3].as_os_str() == "run"
                        && parts[4].as_os_str() == "socket"))
        };
        let local = (hosts.is_empty()
            && matches!(
                url.host_str(),
                Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
            ))
            || (socket && matches!(url.host_str(), None | Some("localhost")));
        if !matches!(url.scheme(), "postgres" | "postgresql")
            || !local
            || !name.starts_with("ferrex_discovery_benchmark_")
            || name.len() > 63
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || url.fragment().is_some()
            || query.iter().any(|(key, value)| {
                (key == "port"
                    && value.parse::<u16>().map_or(true, |port| port == 0))
                    || (key == "user"
                        && (value.is_empty()
                            || !value.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || b == b'_'
                            })))
            })
        {
            return Err("dispatch requires a local disposable ferrex_discovery_benchmark_* database URL".into());
        }
        raw.parse::<PgConnectOptions>()
            .map(|options| options.options([("search_path", "ferrex,public")]))
            .map_err(|_| "invalid benchmark database options".into())
    }
    fn ledger_fence(output: &Path) -> Result<PathBuf> {
        let path = PathBuf::from(
            std::env::var("FERREX_DISCOVERY_RELIABILITY_BUDGET_LEDGER")
                .map_err(|_| "shared external ledger path required")?,
        );
        if !path.is_absolute() || !path.is_file() {
            return Err("existing shared ledger required; a fresh benchmark ledger is forbidden".into());
        }
        let actual = std::fs::canonicalize(path)?;
        let output_parent = std::fs::canonicalize(
            output.parent().ok_or("receipt parent required")?,
        )?;
        if actual.starts_with(&output_parent)
            || actual.starts_with(std::env::temp_dir())
        {
            return Err("ledger must remain outside benchmark artifacts/disposable state".into());
        }
        Ok(actual)
    }
    fn route_fence(profile: DiscoveryPipelineProfile) -> Result<()> {
        let (model, provider) = match profile {
            DiscoveryPipelineProfile::Hosted => {
                let route =
                    DiscoveryReliabilityProvider::configured_stage("PLANNING")?;
                (route.model, route.provider)
            }
            DiscoveryPipelineProfile::Super => {
                (SUPER_MODEL.to_owned(), "nvidia".to_owned())
            }
            DiscoveryPipelineProfile::Astra => {
                return Err("Astra is forbidden".into());
            }
        };
        for stage in ["PLANNING", "SELECTION", "RESEARCH"] {
            let route = DiscoveryReliabilityProvider::configured_stage(stage)?;
            let configured_model = route.model;
            let configured_provider = route.provider;
            if configured_model != model
                || !configured_provider.eq_ignore_ascii_case(&provider)
            {
                return Err("all benchmark stage routes must match the selected pinned profile".into());
            }
        }
        Ok(())
    }

    async fn seed(
        pool: &PgPool,
        facts: &Facts,
        case: &Case,
    ) -> Result<(
        AuthorizedCorpus,
        Arc<PostgresContentAccessRepository>,
        LibraryId,
    )> {
        let owner = stable_id(&format!("benchmark-owner-{}", case.id));
        let library =
            LibraryId(stable_id(&format!("benchmark-library-{}", case.id)));
        sqlx::query!("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Public fixture benchmark')", owner, format!("benchmark-{}", case.id)).execute(pool).await?;
        sqlx::query!("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY['/benchmark-fixture'])", library.to_uuid(), format!("Public benchmark {}", case.id)).execute(pool).await?;
        sqlx::query!("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1", owner).execute(pool).await?;
        sqlx::query!("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)", owner, library.to_uuid()).execute(pool).await?;
        let metadata = TmdbMetadataRepository::new(pool);
        for movie in &facts.movies {
            let id = MovieID(stable_id(&format!(
                "benchmark-{}-movie-{}",
                case.id, movie.tmdb_id
            )));
            let poster = stable_id(&format!(
                "benchmark-{}-poster-{}",
                case.id, movie.tmdb_id
            ));
            sqlx::query!("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster',$3,$2,'movie',600,900,0,0)", poster, id.to_uuid(), format!("/{poster}.jpg")).execute(pool).await?;
            let now = Utc::now();
            let movie = MovieReference {
                id,
                library_id: library,
                batch_id: None,
                tmdb_id: movie.tmdb_id,
                title: MovieTitle::new(movie.title.clone())?,
                details: details(movie, facts.frozen_at_epoch_seconds, poster)?,
                endpoint: MovieURL::from_string(format!(
                    "/stream/{}",
                    id.to_uuid()
                )),
                theme_color: None,
                file: MediaFile {
                    id: stable_id(&format!(
                        "benchmark-{}-file-{}",
                        case.id, movie.tmdb_id
                    )),
                    media_id: MediaID::Movie(id),
                    path: PathBuf::from(format!(
                        "/benchmark-fixture/{}.mkv",
                        id.to_uuid()
                    )),
                    filename: format!("{}.mkv", id.to_uuid()),
                    size: 100,
                    discovered_at: now,
                    created_at: now,
                    media_file_metadata: None,
                    library_id: library,
                },
            };
            let canonical = metadata.store_movie_reference(&movie).await?;
            if canonical != id {
                return Err("unexpected benchmark canonical identity".into());
            }
            sqlx::query!(
                "UPDATE media_files SET is_available=$2 WHERE media_id=$1",
                id.to_uuid(),
                !case.unavailable_tmdb_ids.contains(&movie.tmdb_id)
            )
            .execute(pool)
            .await?;
        }
        let access =
            Arc::new(PostgresContentAccessRepository::new(pool.clone()));
        let corpus = access.resolve_corpus(owner).await?;
        Ok((corpus, access, library))
    }

    async fn record_proposal(
        pool: &PgPool,
        repository: &SemanticDiscoveryRepository,
        corpus: &AuthorizedCorpus,
        proposal: &DiscoveryProposal,
        receipts: &Receipts,
        case: &str,
        counts: Counts,
    ) -> Result<()> {
        let operation = repository
            .operation_for_proposal(corpus, proposal.id)
            .await?;
        let mut request = DiscoveryConsideredPageRequest::default();
        request.page_size = 96;
        let mut pages = Vec::new();
        loop {
            let page = repository
                .considered_page(corpus, proposal.id, request.clone())
                .await?;
            request.cursor = page.next_cursor.clone();
            pages.push(page);
            if request.cursor.is_none() {
                break;
            }
            if pages.len() >= 4 {
                return Err(
                    "benchmark considered snapshot exceeded fixture bound"
                        .into(),
                );
            }
        }
        let events: Vec<Value> = sqlx::query_scalar!(r#"SELECT jsonb_build_object('sequence',sequence,'kind',event_kind,'payload',payload,'status',status) AS "event!: Value" FROM intelligence_run_events WHERE run_id=$1 ORDER BY sequence LIMIT 512"#, proposal.run_id).fetch_all(pool).await?;
        receipts.write(json!({"type":"proposal","case":case,"counts":counts,"proposal":proposal,"operation":operation,"considered_pages":pages,"runtime_events":events}))?;
        Ok(())
    }
    fn evaluate(
        facts: &Facts,
        case: &Case,
        proposal: &DiscoveryProposal,
        gold: &Value,
    ) -> Value {
        // This evaluation function is never called from request construction or
        // from the recorder/provider wrapper. Unknown taste stays unmeasured.
        let selected: BTreeSet<_> = proposal
            .choices
            .iter()
            .map(|choice| {
                let year = proposal
                    .candidates
                    .iter()
                    .find(|c| c.metadata.media_id == choice.media_id)
                    .and_then(|c| c.metadata.year);
                year.map_or_else(
                    || choice.title.clone(),
                    |year| format!("{} ({year})", choice.title),
                )
            })
            .collect();
        if case.prompt.to_lowercase()
            != gold["query"].as_str().unwrap_or("").to_lowercase()
        {
            return json!({"semantic_quality_measured":false,"reason":"no per-title labels for this generalization query"});
        }
        let required: Vec<_> = gold["required_available_positives"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let mut unavailable = Vec::new();
        let mut missing = Vec::new();
        for title in &required {
            let absent = facts.movies.iter().any(|movie| {
                case.unavailable_tmdb_ids.contains(&movie.tmdb_id)
                    && format!("{} ({})", movie.title, &movie.release_date[..4])
                        == *title
            });
            if absent {
                unavailable.push(*title);
            } else if !selected.contains(*title) {
                missing.push(*title);
            }
        }
        let negative_picks: Vec<_> = gold["ordinary_comedy_negatives"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|title| selected.contains(*title))
            .collect();
        json!({"semantic_quality_measured":true,"scope":"pre-frozen controlled query labels; no human taste or independent held-out claim","required_available_missing":missing,"required_unavailable":unavailable,"ordinary_comedy_negative_picks":negative_picks,"required_available_recovered":missing.is_empty(),"selected_title_years":selected})
    }

    pub async fn run() -> Result<()> {
        let args: Vec<_> = std::env::args().skip(1).collect();
        if args.len() != 5
            || !matches!(
                args[4].as_str(),
                "--validate-only"
                    | "--seed-only"
                    | "--stage-check"
                    | "--planner-repair-check"
                    | "--selector-argument-check"
                    | "--continue-research-check"
                    | "--planner-progress-check"
                    | "--credit-scope-check"
                    | "--branch-binding-check"
                    | "--continue-selection-check"
                    | "--media-kind-clause-check"
                    | "--dispatch"
            )
        {
            return Err("usage: FACTS LABELS NEW_RECEIPTS hosted|super --validate-only|--seed-only|--stage-check|--planner-repair-check|--selector-argument-check|--continue-research-check|--planner-progress-check|--credit-scope-check|--branch-binding-check|--continue-selection-check|--media-kind-clause-check|--dispatch".into());
        }
        let facts_bytes = read_bounded(Path::new(&args[0]))?;
        let gold_bytes = read_bounded(Path::new(&args[1]))?;
        let facts: Facts = serde_json::from_slice(&facts_bytes)?;
        let gold: Value = serde_json::from_slice(&gold_bytes)?;
        validate(&facts, &gold)?;
        let profile = match args[3].as_str() {
            "hosted" | "luna" => DiscoveryPipelineProfile::Hosted,
            "super" => DiscoveryPipelineProfile::Super,
            _ => {
                return Err(
                    "only hosted and Super are approved benchmark profiles"
                        .into(),
                );
            }
        };
        let output = Path::new(&args[2]);
        if args[4] == "--validate-only" {
            let receipts = Receipts::create(output)?;
            receipts.write(json!({"type":"offline_validation","facts_sha256":digest(&facts_bytes),"labels_sha256":digest(&gold_bytes),"movies":facts.movies.len(),"cases":facts.cases.len(),"dispatch":false,"quality_measured":false}))?;
            return Ok(());
        }
        let dispatch = args[4] == "--dispatch";
        let ledger = if dispatch {
            if std::env::var("FERREX_DISCOVERY_BENCHMARK_DISPATCH").as_deref()
                != Ok("1")
            {
                return Err(
                    "explicit coordinator benchmark dispatch enable required"
                        .into(),
                );
            }
            route_fence(profile)?;
            Some(ledger_fence(output)?)
        } else {
            None
        };
        let options = database_options(
            &std::env::var("DATABASE_URL")
                .map_err(|_| "disposable DATABASE_URL required")?,
        )?;
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(10))
            .connect_with(options)
            .await
            .map_err(|_| "benchmark database connection failed")?;
        // A benchmark cannot borrow/reset an existing Ferrex schema. An empty
        // new database is required even if it has the correct name prefix.
        let tables: i64 = sqlx::query_scalar!(
            r#"SELECT count(*) AS "count!" FROM pg_tables WHERE schemaname NOT IN ('pg_catalog','information_schema') AND schemaname NOT LIKE 'pg_toast%'"#,
        )
        .fetch_one(&pool)
        .await?;
        if tables != 0 {
            return Err("benchmark requires a fresh empty database; existing state is never reset".into());
        }
        ferrex_core::MIGRATOR.run(&pool).await?;
        let receipts = Receipts::create(output)?;
        if args[4] == "--media-kind-clause-check" {
            media_kind_clause_checks::run(
                &pool,
                &facts,
                &receipts,
                profile,
                &digest(&facts_bytes),
            )
            .await?;
            pool.close().await;
            return Ok(());
        }
        if args[4] == "--continue-selection-check" {
            continue_selection_checks::run(
                &pool,
                &facts,
                &receipts,
                profile,
                &digest(&facts_bytes),
            )
            .await?;
            pool.close().await;
            return Ok(());
        }
        if args[4] == "--branch-binding-check" {
            branch_binding_checks::run(
                &pool,
                &facts,
                &receipts,
                profile,
                &digest(&facts_bytes),
            )
            .await?;
            pool.close().await;
            return Ok(());
        }
        if args[4] == "--credit-scope-check" {
            credit_scope_checks::run(
                &pool,
                &facts,
                &receipts,
                profile,
                &digest(&facts_bytes),
            )
            .await?;
            pool.close().await;
            return Ok(());
        }
        if args[4] == "--planner-progress-check" {
            planner_progress_checks::run(
                &pool,
                &facts,
                &receipts,
                profile,
                &digest(&facts_bytes),
            )
            .await?;
            pool.close().await;
            return Ok(());
        }
        if args[4] == "--continue-research-check" {
            continue_checks::run(
                &pool,
                &facts,
                &receipts,
                profile,
                &digest(&facts_bytes),
            )
            .await?;
            pool.close().await;
            return Ok(());
        }
        if args[4] == "--selector-argument-check" {
            selector_checks::run(
                &pool,
                &facts,
                &receipts,
                profile,
                &digest(&facts_bytes),
            )
            .await?;
            pool.close().await;
            return Ok(());
        }
        if matches!(
            args[4].as_str(),
            "--stage-check" | "--planner-repair-check"
        ) {
            let modes: &[ScriptedPlanMode] = if args[4] == "--stage-check" {
                &[ScriptedPlanMode::Valid]
            } else {
                &[
                    ScriptedPlanMode::OrphanThenMissingMappingThenValid,
                    ScriptedPlanMode::MissingMappingThenValid,
                    ScriptedPlanMode::EndpointRewriteThenCopy,
                    ScriptedPlanMode::UnsupportedV1ThenPreview,
                    ScriptedPlanMode::RepeatedOrphan,
                    ScriptedPlanMode::UnauthorizedTool,
                ]
            };
            for &mode in modes {
                scripted_stage_check(
                    &pool,
                    &facts,
                    &receipts,
                    profile,
                    &digest(&facts_bytes),
                    mode,
                )
                .await?;
            }
            pool.close().await;
            return Ok(());
        }
        if !dispatch {
            for case in &facts.cases {
                let (corpus, _, library) = seed(&pool, &facts, case).await?;
                let snapshots: Vec<Value> = sqlx::query_scalar!(r#"SELECT jsonb_build_object('media_id',s.media_id,'payload',s.payload) AS "snapshot!: Value" FROM media_metadata_snapshots s JOIN movie_references r ON r.id=s.media_id WHERE r.library_id=$1 AND s.media_kind='movie' ORDER BY r.tmdb_id"#, library.to_uuid()).fetch_all(&pool).await?;
                if snapshots.len() != facts.movies.len() {
                    return Err(
                        "rich fixture snapshot coverage is incomplete".into()
                    );
                }
                for snapshot in &snapshots {
                    ferrex_core::query::expression::metadata_from_snapshot(
                        "movie",
                        &snapshot["payload"],
                    )?;
                }
                receipts.write(json!({"type":"offline_seed","case":case.id,"facts_sha256":digest(&facts_bytes),"labels_sha256":digest(&gold_bytes),"authorized_owner":corpus.account_id(),"snapshots":snapshots,"dispatch":false}))?;
            }
            pool.close().await;
            return Ok(());
        }
        let real = DiscoveryReliabilityProvider::from_env()?.ok_or(
            "production discovery provider must be explicitly enabled",
        )?;
        let recorder = Arc::new(Recorder {
            real,
            receipts: receipts.clone(),
            context: Mutex::new(String::new()),
            counts: Mutex::new(Counts::default()),
            calls: AtomicUsize::new(0),
            facts_hash: digest(&facts_bytes),
        });
        receipts.write(json!({"type":"benchmark_start","provider_dispatch_limit":MAX_CALLS,"facts_sha256":digest(&facts_bytes),"labels_sha256":digest(&gold_bytes),"profile":profile,"fixture_kind":facts.fixture_kind,"provenance":facts.provenance,"ledger_path":ledger,"ledger":recorder.real.budget_snapshot()?,"no_live_catalog":true,"labels_enter_model_inputs":false}))?;
        let runtime = IntelligenceRunManager::from_repositories(
            IntelligenceRunManagerConfig {
                enabled: true,
                provider_name: "openrouter".into(),
                default_model: Some(
                    if profile == DiscoveryPipelineProfile::Hosted {
                        DiscoveryReliabilityProvider::configured_stage(
                            "PLANNING",
                        )?
                        .model
                    } else {
                        SUPER_MODEL.into()
                    },
                ),
                model_timeout: Duration::from_secs(90),
                total_timeout: Duration::from_secs(900),
                ..Default::default()
            },
            Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
            Arc::new(PostgresQueryRepository::new(pool.clone())),
            Arc::new(NoIncumbent),
        )
        .with_discovery_pipeline_provider(recorder.clone());
        let repository =
            Arc::new(SemanticDiscoveryRepository::new(pool.clone()));
        let mut failures = 0;
        let mut frozen_label_failures = 0;
        for case in &facts.cases {
            if recorder.paid_work_stopped() {
                receipts.write(json!({"type":"case_skipped","case":case.id,"reason":"shared provider stop or invocation bound"}))?;
                failures += 1;
                break;
            }
            recorder.context(&case.id)?;
            let (corpus, access, library) = seed(&pool, &facts, case).await?;
            let request = DiscoveryRequest {
                request_id: stable_id(&format!(
                    "benchmark-{}-request",
                    case.id
                )),
                pipeline: DiscoveryPipelineOptions {
                    planner_profile: profile,
                    selector_profile: profile,
                    classifier_enabled: true,
                    max_evaluated_candidates: 64,
                },
                prompt: case.prompt.clone(),
                library_ids: vec![library],
                filters: HardFilters::default(),
                reference_media_ids: vec![],
                pinned_media_ids: vec![],
                target_count: case.target_count,
                use_watch_history: false,
                language: None,
            };
            let start = Instant::now();
            let prepared = runtime
                .prepare_discovery(
                    corpus.clone(),
                    request,
                    repository.clone(),
                    access.clone(),
                    None,
                    false,
                )
                .await?;
            let proposal_id = prepared.proposal_id;
            let result = runtime.execute_discovery(prepared).await;
            receipts.write(json!({"type":"case_end","case":case.id,"latency_ms":start.elapsed().as_millis(),"ok":result.is_ok(),"error":result.as_ref().err().map(ToString::to_string),"ledger":recorder.real.budget_snapshot()?}))?;
            let mut proposal = match result {
                Ok(p) => p,
                Err(_) => {
                    failures += 1;
                    let op = repository
                        .operation_for_proposal(&corpus, proposal_id)
                        .await?;
                    receipts.write(json!({"type":"failed_operation","case":case.id,"operation":op}))?;
                    continue;
                }
            };
            let counts = recorder
                .counts
                .lock()
                .map_err(|_| "count lock failed")?
                .clone();
            let v2 = proposal
                .query_plan
                .as_ref()
                .is_some_and(|plan| plan.version == 2 && plan.logic.is_some());
            let deterministic_ok = !case.require_deterministic
                || (counts.classification == 0
                    && counts.selection == 0
                    && counts.research == 0);
            record_proposal(
                &pool,
                &repository,
                &corpus,
                &proposal,
                &receipts,
                &case.id,
                counts,
            )
            .await?;
            let mut chosen = HashSet::new();
            let identity_and_filters_ok = proposal.choices.iter().all(|choice| chosen.insert(choice.media_id) && proposal.candidates.iter().any(|candidate| candidate.metadata.media_id == choice.media_id && candidate.metadata.title == choice.title && ferrex_core::application::intelligence_runtime::semantic_discovery::matches_hard_filters(proposal.eligibility.as_ref().map_or(&proposal.request.filters, |e| &e.filters), &candidate.metadata)));
            let labels = evaluate(&facts, case, &proposal, &gold);
            if labels["semantic_quality_measured"] == true
                && (labels["required_available_recovered"] != true
                    || labels["ordinary_comedy_negative_picks"]
                        .as_array()
                        .is_none_or(|picks| !picks.is_empty()))
            {
                frozen_label_failures += 1;
            }
            let authored_rationales = proposal
                .choices
                .iter()
                .filter(|choice| {
                    choice.selection_rationale.as_ref().is_some_and(
                        |rationale| !rationale.text.trim().is_empty(),
                    )
                })
                .count();
            receipts.write(json!({"type":"case_checks","case":case.id,"plan_v2":v2,"deterministic_bypass_ok":deterministic_ok,"identity_and_hard_filters_ok":identity_and_filters_ok,"authored_rationale_count":authored_rationales,"rationale_quality_measured":false,"labels":labels}))?;
            if !identity_and_filters_ok {
                failures += 1;
            }
            if !v2 || !deterministic_ok {
                failures += 1;
            }
            if case.save_exact_over_eight {
                let op = repository
                    .operation_for_proposal(&corpus, proposal.id)
                    .await?;
                let ids: Vec<_> = proposal
                    .choices
                    .iter()
                    .map(|choice| choice.media_id)
                    .collect();
                if ids.len() <= 8 {
                    failures += 1;
                    receipts.write(json!({"type":"save_check","case":case.id,"ok":false,"reason":"fewer than nine deterministic choices"}))?;
                } else {
                    let receipt = LiveCollectionRepository::new(pool.clone())
                        .create_from_proposal(
                            &corpus,
                            CreateLiveCollectionFromProposalRequest {
                                request_id: Uuid::new_v4(),
                                authority: op.authority,
                                proposal_id: proposal.id,
                                proposal_revision: op
                                    .proposal_revision
                                    .ok_or("missing proposal revision")?,
                                evidence_revision: proposal
                                    .evaluation
                                    .as_ref()
                                    .map(|snapshot| snapshot.revision.clone()),
                                reviewed_media_ids: ids.clone(),
                                rule: op.rule,
                                title: format!(
                                    "Benchmark exact Save {}",
                                    case.id
                                ),
                                refresh_interval_minutes: 60,
                                automatic: false,
                                pinned_media_ids: vec![],
                                excluded_media_ids: vec![],
                            },
                        )
                        .await?;
                    let ok = receipt.members == ids;
                    if !ok {
                        failures += 1;
                    }
                    receipts.write(json!({"type":"save_check","case":case.id,"ok":ok,"reviewed_media_ids":ids,"receipt":receipt}))?;
                }
            }
            for index in 0..case.continue_count {
                let op = repository
                    .operation_for_proposal(&corpus, proposal.id)
                    .await?;
                let before = recorder
                    .counts
                    .lock()
                    .map_err(|_| "count lock failed")?
                    .clone();
                let refinement = DiscoveryRefinementRequest { request_id:Uuid::new_v4(),base_proposal_id:proposal.id,base_revision:op.proposal_revision.ok_or("missing base revision")?,reviewed_media_ids:None,continue_evaluation:true,scope:DiscoveryRefinementScope::Remaining,steering:DiscoverySteering {target:DiscoveryRefinementTarget::Results,instruction:"Continue the same accepted query and evidence evaluation.".into()},keep_media_ids:vec![],exclude_media_ids:vec![] };
                let (request, context) = repository
                    .prepare_refinement_request(&corpus, refinement)
                    .await?;
                let prepared = runtime
                    .prepare_discovery_with_refinement(
                        corpus.clone(),
                        request,
                        repository.clone(),
                        access.clone(),
                        None,
                        false,
                        Some(context),
                    )
                    .await?;
                proposal = runtime.execute_discovery(prepared).await?;
                let after = recorder
                    .counts
                    .lock()
                    .map_err(|_| "count lock failed")?
                    .clone();
                receipts.write(json!({"type":"continue_check","case":case.id,"index":index,"counts_before":before,"counts_after":after,"plan":proposal.query_plan,"evaluation":proposal.evaluation}))?;
                record_proposal(
                    &pool,
                    &repository,
                    &corpus,
                    &proposal,
                    &receipts,
                    &case.id,
                    after,
                )
                .await?;
            }
        }
        receipts.write(json!({"type":"benchmark_end","provider_dispatch_limit":MAX_CALLS,"structural_failures":failures,"frozen_label_failures":frozen_label_failures,"calls":recorder.calls.load(Ordering::SeqCst),"ledger":recorder.real.budget_snapshot()?,"activation":false,"live_db_modified":false}))?;
        pool.close().await;
        if failures > 0 || frozen_label_failures > 0 {
            return Err("benchmark completed with recorded failures".into());
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn database_fence_rejects_live_remote_and_host_override_targets() {
            for raw in [
                "postgres://postgres@localhost/ferrex_discovery_benchmark_1",
                "postgresql://postgres@localhost/ferrex_discovery_benchmark_1?host=%2Ftmp%2Fferrex-discovery-benchmark-123",
                "postgresql:///ferrex_discovery_benchmark_1?host=%2Ftmp%2Fferrex-discovery-benchmark-123%2Frun%2Fsocket",
                "postgresql:///?host=%2Ftmp%2Fferrex-discovery-benchmark-123%2Frun%2Fsocket&port=5432&user=ferrex_app&dbname=ferrex_discovery_benchmark_seed&sslmode=disable",
            ] {
                assert!(database_options(raw).is_ok(), "{raw}");
            }
            for raw in [
                "postgres://postgres@localhost/ferrex",
                "postgres://postgres@example.com/ferrex_discovery_benchmark_1",
                "postgres://postgres@localhost/ferrex_discovery_benchmark_1?host=example.com",
                "postgres://postgres@localhost/ferrex_discovery_benchmark_1?host=%2Ftmp",
                "postgres://postgres@localhost/ferrex_discovery_benchmark_1?host=%2Ftmp%2Fferrex-discovery-benchmark-x%2F..%2Flive",
                "postgres://postgres@localhost/ferrex_discovery_benchmark_1?host=%2Ftmp%2Fferrex-discovery-benchmark-a&host=%2Ftmp%2Fferrex-discovery-benchmark-b",
                "postgres://postgres@localhost/ferrex_discovery_benchmark_1?options=-csearch_path%3Dlive",
                "postgresql:///?host=%2Ftmp%2Fferrex-discovery-benchmark-123&dbname=ferrex",
                "postgresql:///ferrex_discovery_benchmark_1?host=%2Ftmp%2Fferrex-discovery-benchmark-123&dbname=ferrex",
                "postgresql:///?host=%2Ftmp%2Fferrex-discovery-benchmark-123&dbname=ferrex_discovery_benchmark_seed&dbname=ferrex",
            ] {
                assert!(database_options(raw).is_err(), "{raw}");
            }
        }
    }
}

#[cfg(feature = "database")]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    benchmark::run().await
}

#[cfg(not(feature = "database"))]
fn main() {
    eprintln!("discovery_runtime_benchmark requires --features database");
    std::process::exit(2);
}
