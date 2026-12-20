//! Workstation inference via a private Unix socket. No router client or credentials.
use super::*;
use crate::{
    api::types::semantic_discovery::DiscoveryEvaluationPolicy,
    application::intelligence_runtime::semantic_discovery::pipeline::DiscoveryPipelineProvider,
    domain::intelligence::IntelligenceProviderRequestOptions,
};
use async_trait::async_trait;
use serde_json::json;
use tokio::sync::Semaphore;

mod advice;

const MODEL: &str = "qwen4-35b-a3b-q6";
const MAX_TOKENS: u32 = 8192;

pub struct QwenDiscovery {
    client: reqwest::Client,
    slot: Semaphore,
    policy: DiscoveryEvaluationPolicy,
}

impl QwenDiscovery {
    /// A socket-activated workstation may have to load the model before it
    /// can answer. This includes queueing and is capped by the run deadline.
    pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(180);

    pub fn configured() -> bool {
        env::var_os("FERREX_DISCOVERY_QWEN4_SOCKET").is_some()
    }

    pub fn settings() -> DiscoveryStageSettings {
        DiscoveryStageSettings {
            model: MODEL.into(),
            provider: "local".into(),
        }
    }

    pub fn socket_path() -> IntelligenceProviderResult<PathBuf> {
        env::var_os("FERREX_DISCOVERY_QWEN4_SOCKET")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| invalid("Expected absolute Qwen socket path"))
    }

    pub fn from_env() -> IntelligenceProviderResult<Self> {
        if !env_bool("FERREX_DISCOVERY_RELIABILITY_ENABLED", false)? {
            return Err(not_configured("Discovery pipeline disabled"));
        }
        let socket = Self::socket_path()?;
        let policy = DiscoveryEvaluationPolicy {
            version: 1,
            candidate_window: env_number(
                "FERREX_DISCOVERY_CANDIDATE_WINDOW",
                96,
            )?,
            research_requests_per_operation: if parallel::enabled() {
                env_number(
                    "FERREX_DISCOVERY_RESEARCH_REQUESTS_PER_OPERATION",
                    8,
                )?
            } else {
                0
            },
        };
        if !policy.valid() {
            return Err(invalid("Invalid discovery evaluation policy"));
        }
        Self::new(socket, policy)
    }

    #[cfg(not(unix))]
    fn new(
        _: PathBuf,
        _: DiscoveryEvaluationPolicy,
    ) -> IntelligenceProviderResult<Self> {
        Err(not_configured("Qwen discovery needs a Unix socket"))
    }

    #[cfg(unix)]
    fn new(
        socket: PathBuf,
        policy: DiscoveryEvaluationPolicy,
    ) -> IntelligenceProviderResult<Self> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .unix_socket(socket)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map_err(|_| invalid("Could not initialize Qwen transport"))?;
        Ok(Self {
            client,
            slot: Semaphore::new(1),
            policy,
        })
    }

    async fn complete(
        &self,
        mut body: Value,
        options: IntelligenceProviderRequestOptions,
        max_tokens: u32,
    ) -> IntelligenceProviderResult<Value> {
        body["model"] = json!(MODEL);
        body["max_tokens"] = json!(max_tokens);
        body["reasoning_effort"] = json!("none");
        body["temperature"] = json!(0.0);
        let token = options.cancellation_token.unwrap_or_default();
        let timeout = options
            .timeout
            .unwrap_or(Self::REQUEST_TIMEOUT)
            .min(Self::REQUEST_TIMEOUT);
        let send = async {
            let _permit = self
                .slot
                .acquire()
                .await
                .map_err(|_| not_configured("Qwen unavailable"))?;
            let post = || {
                self.client
                    .post("http://localhost/v1/chat/completions")
                    .json(&body)
                    .send()
            };
            // The socket-activated local engine may need time to recover.
            // Retry only explicit gateway failures for side-effect-free
            // generation, inside the original timeout, cancellation and slot.
            // Transport loss, paid searches and model output are not retried.
            let mut backoff = [1, 3, 9]
                .into_iter()
                .take(options.max_retries.unwrap_or(3) as usize);
            let response = loop {
                let response = post().await.map_err(router::http_error)?;
                let status = response.status().as_u16();
                let Some(delay) =
                    backoff.next().filter(|_| matches!(status, 502 | 503))
                else {
                    break response;
                };
                tracing::warn!(
                    status,
                    delay_seconds = delay,
                    "Waiting for the local generation gateway to recover"
                );
                drop(response);
                tokio::time::sleep(Duration::from_secs(delay)).await;
            };
            if !response.status().is_success() {
                return Err(IntelligenceProviderError::Unavailable {
                    message: format!(
                        "Qwen returned HTTP {}",
                        response.status()
                    ),
                });
            }
            let raw = router::read_response(response, false).await?;
            let value: Value = serde_json::from_slice(&raw.body)
                .map_err(|_| malformed("Invalid Qwen response"))?;
            if !matches!(
                value["model"].as_str(),
                Some(MODEL | "qwen4-35b-a3b-ud-q3-k-xl")
            ) {
                return Err(malformed("Unexpected Qwen model"));
            }
            Ok(value)
        };
        tokio::select! {
            biased;
            _ = token.cancelled() => Err(router::cancelled()),
            _ = tokio::time::sleep(timeout) => Err(IntelligenceProviderError::Timeout {message:"Qwen deadline elapsed".into()}),
            result = send => result,
        }
    }
}

#[async_trait]
impl DiscoveryPipelineProvider for QwenDiscovery {
    fn local_inference(&self) -> bool {
        true
    }

    fn hosted_only(&self) -> bool {
        true
    }
    fn hosted_settings(
        &self,
        _: DiscoveryGenerationStage,
    ) -> Option<DiscoveryStageSettings> {
        Some(Self::settings())
    }
    fn evaluation_policy(&self) -> DiscoveryEvaluationPolicy {
        self.policy
    }

    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        if request.profile != DiscoveryModelProfile::Hosted {
            return Err(invalid(
                "Only the configured Qwen profile is available",
            ));
        }
        let mut request = request;
        // Local models sometimes explain a negative in the same list as
        // positive picks. Give them an explicit disposition, then project
        // only affirmative choices into the common identity validator.
        let decisions = request.stage == DiscoveryGenerationStage::Selection
            && request.validation_schema.as_ref().is_some_and(|s| {
                s.pointer("/properties/items/items").is_some()
            });
        if decisions {
            for schema in
                [&mut request.response_schema, &mut request.validation_schema]
                    .into_iter()
                    .flatten()
            {
                schema["properties"]["items"]["minItems"] = json!(1);
                let item = &mut schema["properties"]["items"]["items"];
                item["properties"]["decision"] = json!({"type":"string","enum":["recommend","near_miss","skip"]});
                item["required"]
                    .as_array_mut()
                    .ok_or_else(|| invalid("Invalid local picker contract"))?
                    .push(json!("decision"));
            }
        }
        let mut body = router::prepare_chat(&request, &Self::settings())?;
        if let Some(fields) = body.as_object_mut() {
            fields.remove("stream");
            fields.remove("reasoning");
            if request.tools.is_empty() {
                fields.remove("tools");
            }
        }
        let raw = self.complete(body, options, MAX_TOKENS).await?;
        let planning = request.stage == DiscoveryGenerationStage::Planning;
        let schema = if planning {
            None
        } else {
            request
                .validation_schema
                .as_ref()
                .or(request.response_schema.as_ref())
        };
        let snapshot = raw["model"].as_str().unwrap_or(MODEL).into();
        let mut result = router::parse_completion(
            raw,
            MAX_TOKENS,
            snapshot,
            "local".into(),
            &request.tools,
            schema,
            !planning,
        )?;
        if decisions
            && result.tool_calls.is_empty()
            && let Some(content) = result.content.as_mut()
        {
            let mut parsed: Value = serde_json::from_str(content)
                .map_err(|_| malformed("Invalid local selection"))?;
            let items = parsed["items"]
                .as_array_mut()
                .ok_or_else(|| malformed("Missing local selection"))?;
            items.retain_mut(|item| {
                item.as_object_mut()
                    .and_then(|item| item.remove("decision"))
                    .is_some_and(|d| d == "recommend")
            });
            *content = parsed.to_string();
        }
        router::restrict_replay(&mut result);
        Ok(result)
    }

    async fn classify(
        &self,
        request: DiscoveryClassificationRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        let prepared = prepare_classification(request)?;
        self.classify_prepared(prepared, options).await
    }

    async fn classify_prepared(
        &self,
        prepared: PreparedDiscoveryClassification,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        if prepared.request().criteria.is_empty() {
            return jev::parse_decisions(
                prepared.into_request(),
                json!({"answers":{},"model":"","classification_skipped":"no_semantic_criteria"}),
            );
        }
        advice::classify(self, vec![prepared], options)
            .await?
            .pop()
            .ok_or_else(|| malformed("Missing classification"))
    }

    fn classification_batch_size(&self) -> usize {
        // Two passes over a normal 96-title window. Full credit
        // projections are dispatched individually by the evaluator.
        48
    }

    async fn classify_batch(
        &self,
        batch: Vec<PreparedDiscoveryClassification>,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<Vec<DiscoveryClassificationResponse>> {
        advice::classify(self, batch, options).await
    }

    async fn research(
        &self,
        request: DiscoveryResearchRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        parallel::search(request, options).await
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // Exercise the lookup decision without dispatching a search or reading
    // any research configuration. The catalog examples are synthetic.
    #[tokio::test]
    #[ignore = "Requires a local Qwen chat socket"]
    async fn live_qwen_evidence_and_lookup_decisions() {
        let provider = QwenDiscovery::new(
            QwenDiscovery::socket_path().unwrap(),
            DiscoveryEvaluationPolicy::default(),
        )
        .unwrap();
        let rows = [
            (
                "River Unit",
                "The production notes confirm that the entire feature was shot with 35mm film cameras.",
            ),
            (
                "Pine Unit",
                "The production notes confirm an entirely digital shoot using a digital cinema camera.",
            ),
            (
                "Desert Unit",
                "A camera crew crosses a desert in 1998. The overview gives no details of the actual shoot.",
            ),
        ];
        let inputs=rows.iter().enumerate().map(|(index,(title,summary))|{
            let question="Was this movie actually photographed on 35mm film?";
            prepare_classification(DiscoveryClassificationRequest {
                identity:format!("movie:{index}"),query_plan_version:4,
                rubric_revision:"ferrex_semantic_advisory_v3".into(),evidence_hash:format!("{index:064}"),
                criteria:vec![DiscoveryCriterion{id:"camera".into(),question:question.into(),
                    scope:"the production of this exact movie".into(),positive_criteria:vec!["35mm capture".into()],
                    negative_criteria:vec!["digital capture".into()],..Default::default()}],
                state:json!({"identity":{"title":title,"media_kind":"movie","year":2015},"summary":summary,
                    "research_recipes":{"camera":{"kind":"factual","question":question,"required_evidence":["camera format"]}}}),
            }).unwrap()
        }).collect();
        let results = provider
            .classify_batch(inputs, Default::default())
            .await
            .unwrap();
        assert_eq!(results.len(), rows.len());
        for row in &results {
            println!(
                "{} fit {:?}, support {:?}, lookup {}",
                row.identity,
                row.match_probability,
                row.evidence_sufficiency_probability,
                row.raw["research_action"]
            );
        }
        assert!(
            results[0].match_probability.unwrap()
                > results[1].match_probability.unwrap()
        );
        for item in &results[..2] {
            assert_eq!(item.raw["research_action"]["priority"], "none");
            assert!(
                item.evidence_sufficiency_probability.unwrap()
                    > results[2].evidence_sufficiency_probability.unwrap()
            );
        }
        assert_eq!(results[2].raw["research_action"]["criterion_id"], "camera");
    }

    #[tokio::test]
    async fn socket_only_chat_and_advisory_classification() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inference.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let provider =
            QwenDiscovery::new(path, DiscoveryEvaluationPolicy::default())
                .unwrap();
        let server = tokio::spawn(async move {
            for content in [
                Value::Null,
                Value::Null,
                json!({"ok":true}),
                json!({"items":[
                    {"reference":"C1","identity":{"title":"Wrong setting","media_kind":"movie","year":2000},"decision":"near_miss"},
                    {"reference":"C2","identity":{"title":"Fits","media_kind":"movie","year":2002},"decision":"recommend"}
                ]}),
                json!({"A":{"scores":[90,60],"lookup":"no_search"}}),
                json!({"B":{"scores":[7,95],"lookup":"no_search","description":"unsolicited commentary"},"A":{"scores":[84,75],"lookup":"no_search"}}),
                json!({"A":{"scores":[84,75],"lookup":"no_search"}}),
                json!({"A":{"scores":[84,75],"lookup":"no_search"},"C":{"scores":[7,95],"lookup":"no_search"}}),
            ] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                while !bytes.ends_with(b"\r\n\r\n") {
                    bytes.push(stream.read_u8().await.unwrap());
                }
                let headers = String::from_utf8(bytes).unwrap().to_lowercase();
                assert!(headers.starts_with("post /v1/chat/completions "));
                assert!(!headers.contains("authorization"));
                let length = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                let mut bytes = vec![0; length];
                stream.read_exact(&mut bytes).await.unwrap();
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(body["model"], MODEL);
                for key in ["reasoning", "provider", "stream"] {
                    assert!(body.get(key).is_none());
                }
                if content.is_null() {
                    stream.write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                    continue;
                }
                let answer = json!({"model":MODEL,"usage":{"total_tokens":42},"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":content.to_string()}}]}).to_string();
                stream.write_all(format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",answer.len(),answer).as_bytes()).await.unwrap();
            }
        });
        let request = DiscoveryChatTurnRequest {
            stage: DiscoveryGenerationStage::Selection,
            profile: DiscoveryModelProfile::Hosted,
            output_recovery: false,
            messages: vec![json!({"role":"user","content":"Pick"})],
            tools: vec![],
            response_schema: Some(json!({"type":"object","required":["ok"]})),
            validation_schema: None,
        };
        assert_eq!(
            provider
                .chat(request.clone(), Default::default())
                .await
                .unwrap()
                .provider,
            "local"
        );
        let selection = crate::application::intelligence_runtime::semantic_discovery::pipeline::selection_chat_request(
            DiscoveryModelProfile::Hosted, request.messages.clone(), 2, None, false
        );
        let reply = provider.chat(selection, Default::default()).await.unwrap();
        let picks: Value =
            serde_json::from_str(reply.content.as_deref().unwrap()).unwrap();
        assert_eq!(picks["items"].as_array().unwrap().len(), 1);
        assert_eq!(picks["items"][0]["reference"], "C2");
        assert!(picks["items"][0].get("decision").is_none());
        let input = |i: u8| DiscoveryClassificationRequest {
            identity: format!("movie:{i}"),
            query_plan_version: 1,
            rubric_revision: "v1".into(),
            evidence_hash: format!("{i:064}"),
            criteria: vec![DiscoveryCriterion {
                id: "genre".into(),
                question: "Comedy?".into(),
                ..Default::default()
            }],
            state: json!({"title":format!("Example {i}")}),
        };
        let judgment = provider
            .classify(input(1), Default::default())
            .await
            .unwrap();
        assert_eq!(judgment.model_snapshot, MODEL);
        assert_eq!(judgment.criteria[0].match_probability, Some(0.9));
        assert!(!judgment.calibrated);
        let pair = || {
            vec![
                prepare_classification(input(1)).unwrap(),
                prepare_classification(input(2)).unwrap(),
            ]
        };
        let judgments = provider
            .classify_batch(pair(), Default::default())
            .await
            .unwrap();
        assert_eq!(judgments[0].identity, input(1).identity);
        assert_eq!(judgments[0].match_probability, Some(0.84));
        assert_eq!(judgments[1].evidence_hash, input(2).evidence_hash);
        assert_eq!(judgments[1].match_probability, Some(0.07));
        assert!(
            !judgments[1]
                .raw
                .to_string()
                .contains("unsolicited commentary")
        );
        assert_eq!(judgments[0].usage["total_tokens"], 42);
        assert!(judgments[1].usage.is_null());
        for _ in 0..2 {
            assert!(
                provider
                    .classify_batch(pair(), Default::default())
                    .await
                    .is_err()
            );
        }
        server.await.unwrap();
        assert!(provider.chat(request, Default::default()).await.is_err());
    }
}
