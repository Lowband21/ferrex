//! Controlled replay of the captured Remaining plan topology; no hosted calls.
use super::*;
use ferrex_core::{
    application::intelligence_runtime::semantic_discovery::{
        matches_hard_filters, pipeline::DiscoveryPipelineProvider,
    },
    error::MediaError,
    infra::intelligence::{
        DiscoveryChatTurnRequest, DiscoveryChatTurnResponse,
        DiscoveryClassificationRequest, DiscoveryClassificationResponse,
        DiscoveryGenerationStage, DiscoveryResearchRequest,
        DiscoveryResearchResponse, DiscoveryToolCall,
    },
    query::expression::{QueryExpression, TruthValue, compile_builder},
};
use std::sync::atomic::AtomicUsize;

fn adventure_filter() -> QueryExpression {
    compile_builder("eq('media_kind','movie') and eq('genre','Adventure')")
        .unwrap()
}

fn movies_filter() -> QueryExpression {
    compile_builder("eq('media_kind','movie')").unwrap()
}

// The validated capture combined this catalog filter with three semantic
// criteria. Its global hard_filters remained the original explicit filters.
// Only that public plan shape is reproduced here, using synthetic catalog data.
fn refinement_plan(request: &DiscoveryChatTurnRequest) -> Value {
    let packet: Value =
        serde_json::from_str(request.messages[1]["content"].as_str().unwrap())
            .unwrap();
    let original: DiscoveryRequest =
        serde_json::from_value(packet["request"].clone()).unwrap();
    let mut filters = serde_json::to_value(&original.filters).unwrap();
    filters["genres_all"] = json!(original.filters.genres_all);
    let criteria: Vec<_> = ["lighthearted", "clever", "teamwork"]
        .into_iter()
        .map(|id| json!({
            "id":id,"question":format!("Does this work support {id}?"),
            "scope":"this exact work","positive_criteria":[id],
            "negative_criteria":[],"required_fields":["description"],
            "research_recipe":{"version":2,"kind":"interpretive",
                "question":format!("Does exact work evidence establish {id}?"),
                "required_evidence":["Evidence of the requested quality in this work"],
                "scope":"this exact work","requires_external_evidence":false,
                "shared_targets":[],"obvious_gap_fields":[]}
        }))
        .collect();
    let mut plan = json!({
        "version":4,"explicit_filters":filters,"hard_filters":filters,
        "semantic_criteria":criteria,"assumptions":[],
        "recognized_clauses":[],"conflicts":[],
        "logic":{"result_limit":original.target_count,
            "deterministic_filters":[{"id":"adv_movies","expression":adventure_filter()}],
            "expression":{"op":"all","expressions":[
                {"op":"filter","id":"adv_movies"},
                {"op":"all","expressions":[
                    {"op":"criterion","id":"lighthearted"},
                    {"op":"criterion","id":"clever"},
                    {"op":"criterion","id":"teamwork"}]}]},
            "clause_mappings":[{"clause":original.prompt,
                "filter_ids":["adv_movies"],
                "criterion_ids":["lighthearted","clever","teamwork"]}],
            "classification_disposition":"mixed"}
    });
    typed_scripted_provider::bind_intent_sources(&mut plan, &packet);
    plan
}

struct RefinementProvider {
    planning: AtomicUsize,
    selection: Arc<ScriptedProvider>,
    coverage_mode: CoverageMode,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CoverageMode {
    Covered,
    RepairOmission,
    NeverCover,
}

fn movie_only_plan(request: &DiscoveryChatTurnRequest) -> Value {
    let mut plan = refinement_plan(request);
    plan["semantic_criteria"] = json!([]);
    plan["logic"] = json!({"result_limit":null,
        "deterministic_filters":[{"id":"movies","expression":movies_filter()}],
        "expression":{"op":"filter","id":"movies"},
        "clause_mappings":[{"clause":"films","filter_ids":["movies"],"criterion_ids":[]}],
        "classification_disposition":"deterministic"});
    plan
}

fn last_draft_report(request: &DiscoveryChatTurnRequest) -> Value {
    request
        .messages
        .iter()
        .rev()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| {
            serde_json::from_str::<Value>(message["content"].as_str()?).ok()
        })
        .find(|report| report["revision"].is_number())
        .expect("A draft tool returned its revision")
}

impl RefinementProvider {
    fn response(
        content: Option<Value>,
        calls: Vec<DiscoveryToolCall>,
    ) -> DiscoveryChatTurnResponse {
        let content = content.map(|value| value.to_string());
        DiscoveryChatTurnResponse {
            message: if calls.is_empty() {
                json!({"role":"assistant","content":content})
            } else {
                json!({"role":"assistant","content":null,
                    "tool_calls":calls.iter().map(|call| json!({
                        "id":call.id,"type":"function",
                        "function":{"name":call.name,"arguments":call.arguments.to_string()}
                    })).collect::<Vec<_>>()})
            },
            content,
            tool_calls: calls,
            model_snapshot: "scripted-retained-refinement".into(),
            response_model: NEMOTRON_MODEL.into(),
            provider: NEMOTRON_PROVIDER.into(),
            usage: json!({"total_tokens":0}),
        }
    }
}

#[async_trait]
impl DiscoveryPipelineProvider for RefinementProvider {
    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        if request.stage != DiscoveryGenerationStage::Planning {
            return self.selection.chat(request, options).await;
        }
        let turn = self.planning.fetch_add(1, Ordering::SeqCst);
        if turn == 0 {
            let mut previews = vec![DiscoveryToolCall {
                id: "adventure-preview".into(),
                name: "expression_preview".into(),
                arguments: json!({"expression":adventure_filter()}),
            }];
            if self.coverage_mode != CoverageMode::Covered {
                previews.push(DiscoveryToolCall {
                    id: "movies-preview".into(),
                    name: "expression_preview".into(),
                    arguments: json!({"expression":movies_filter()}),
                });
            }
            return Ok(Self::response(None, previews));
        }
        assert!(
            request.messages.iter().any(|message| {
                message["role"] == "tool"
                    && serde_json::from_str::<Value>(
                        message["content"].as_str().unwrap(),
                    )
                    .is_ok_and(|report| report["matched"] == 2)
            }),
            "The exact catalog predicate must bind to the authorized preview"
        );
        if self.coverage_mode == CoverageMode::NeverCover
            || (self.coverage_mode == CoverageMode::RepairOmission && turn == 1)
        {
            return Ok(Self::response(Some(movie_only_plan(&request)), vec![]));
        }
        if self.coverage_mode == CoverageMode::RepairOmission {
            let (name, arguments) = match turn {
                2 => ("read_plan", json!({"paths":[],"include_schema":true})),
                3 => {
                    let report = last_draft_report(&request);
                    assert!(report["schema"]["properties"]["logic"]["properties"]["clause_mappings"]
                        ["items"]["properties"]["source_refs"].is_object());
                    let plan = refinement_plan(&request);
                    (
                        "edit_plan",
                        json!({"revision":report["revision"],"edits":[
                            {"path":"/semantic_criteria","json":plan["semantic_criteria"].to_string()},
                            {"path":"/logic","json":plan["logic"].to_string()}
                        ]}),
                    )
                }
                4 => (
                    "submit_plan",
                    json!({"revision":last_draft_report(&request)["revision"]}),
                ),
                _ => panic!("Unexpected coverage repair turn {turn}"),
            };
            return Ok(Self::response(
                None,
                vec![DiscoveryToolCall {
                    id: format!("coverage-{turn}"),
                    name: name.into(),
                    arguments,
                }],
            ));
        }
        Ok(Self::response(Some(refinement_plan(&request)), vec![]))
    }

    async fn classify(
        &self,
        request: DiscoveryClassificationRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        self.selection.classify(request, options).await
    }

    async fn research(
        &self,
        request: DiscoveryResearchRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        self.selection.research(request, options).await
    }
}

fn refinement_runtime(
    pool: &PgPool,
) -> (Arc<IntelligenceRunManager>, Arc<ScriptedProvider>) {
    refinement_runtime_with_coverage(pool, CoverageMode::Covered)
}

fn refinement_runtime_with_coverage(
    pool: &PgPool,
    coverage_mode: CoverageMode,
) -> (Arc<IntelligenceRunManager>, Arc<ScriptedProvider>) {
    let selection = ScriptedProvider::new(vec![Step::PickAll]);
    let provider = Arc::new(RefinementProvider {
        planning: AtomicUsize::new(0),
        selection: selection.clone(),
        coverage_mode,
    });
    let runtime = Arc::new(
        IntelligenceRunManager::from_repositories(
            IntelligenceRunManagerConfig {
                enabled: true,
                provider_name: "openrouter".into(),
                default_model: Some(NEMOTRON_MODEL.into()),
                total_timeout: Duration::from_secs(120),
                model_timeout: Duration::from_secs(60),
                ..Default::default()
            },
            Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
            Arc::new(PostgresQueryRepository::new(pool.clone())),
            ScriptedProvider::new(vec![]),
        )
        .with_discovery_pipeline_provider(provider),
    );
    (runtime, selection)
}

async fn controlled_fixture(pool: &PgPool) -> Fixture {
    let mut f = fixture(pool, 8).await;
    f.request.pinned_media_ids.clear();
    f.request.target_count = 3;
    f.request.filters.min_year = Some(2000);
    f.request.filters.max_runtime_minutes = Some(120);
    f.request.filters.available_only = true;
    f.request.prompt = "Lighthearted adventure films with clever heroes".into();
    let rows: Vec<(Uuid, i64, String)> = sqlx::query_as(
        "SELECT id,tmdb_id,title FROM movie_references WHERE library_id=$1",
    )
    .bind(f.request.library_ids[0].0)
    .fetch_all(pool)
    .await
    .unwrap();
    for (id, tmdb_id, title) in rows {
        let genres = match title.as_str() {
            "Drama 2" => {
                vec![(35, "Comedy"), (10751, "Family"), (10749, "Romance")]
            }
            "Drama 4" | "Drama 5" => vec![(12, "Adventure")],
            _ => vec![(18, "Drama")],
        };
        sqlx::query("DELETE FROM movie_genres WHERE movie_id=$1")
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
        for (genre_id, name) in &genres {
            sqlx::query("INSERT INTO movie_genres(movie_id,library_id,batch_id,genre_id,name) VALUES($1,$2,1,$3,$4)")
                .bind(id).bind(f.request.library_ids[0].0).bind(genre_id).bind(name)
                .execute(pool).await.unwrap();
        }
        let metadata_coverage = ["title", "release_date", "overview", "genres"]
            .map(|field| json!({"field":field,"scope":"movie","fetched_at":chrono::Utc::now().timestamp()}));
        let payload = json!({
            "id":tmdb_id,"title":title,"release_date":"2024-01-01",
            "overview":"Synthetic lighthearted teamwork story.","runtime":90,
            "genres":genres.iter().map(|(id,name)|json!({"id":id,"name":name})).collect::<Vec<_>>(),
            "images":ferrex_model::image::MediaImages::default(),"cast":[],"crew":[],
            "external_ids":ferrex_model::details::ExternalIds::default(),
            "metadata_coverage":metadata_coverage
        });
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,$2,$3,now())")
            .bind(id).bind(tmdb_id).bind(payload).execute(pool).await.unwrap();
    }
    f
}

async fn reviewed_parent(pool: &PgPool) -> (Fixture, DiscoveryProposal) {
    let f = controlled_fixture(pool).await;
    let provider = ScriptedProvider::new(vec![
        Step::Plan,
        Step::PickTitles(vec![
            "Drama 1".into(),
            "Drama 2".into(),
            "Drama 3".into(),
        ]),
    ]);
    let runtime = manager(pool, provider, Duration::from_secs(120));
    let run = runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let parent = runtime.execute_discovery(run).await.unwrap();
    assert_eq!(parent.choices.len(), 3);
    assert_eq!(parent.choices[1].title, "Drama 2");
    (f, parent)
}

async fn remaining_request(
    f: &Fixture,
    parent: &DiscoveryProposal,
) -> (DiscoveryRequest, DiscoveryRefinementContext) {
    let operation = f
        .repository
        .operation_for_proposal(&f.corpus, parent.id)
        .await
        .unwrap();
    f.repository
        .prepare_refinement_request(
            &f.corpus,
            DiscoveryRefinementRequest {
                request_id: Uuid::new_v4(),
                continue_evaluation: false,
                base_proposal_id: parent.id,
                base_revision: operation.proposal_revision.unwrap(),
                scope: DiscoveryRefinementScope::Remaining,
                steering: DiscoverySteering {
                    target: DiscoveryRefinementTarget::Results,
                    instruction:
                        "More lighthearted stories with clever teamwork".into(),
                },
                keep_media_ids: vec![parent.choices[1].media_id],
                exclude_media_ids: vec![],
                reviewed_media_ids: Some(
                    parent.choices.iter().map(|c| c.media_id).collect(),
                ),
            },
        )
        .await
        .unwrap()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn semantic_refinement_repairs_omission_before_save_and_saved_rule_planning(
    pool: PgPool,
) {
    let (f, parent) = reviewed_parent(&pool).await;
    let kept = parent.choices[1].media_id;
    let (effective, context) = remaining_request(&f, &parent).await;
    let (runtime, selection) =
        refinement_runtime_with_coverage(&pool, CoverageMode::RepairOmission);
    let run = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            effective,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(context),
        )
        .await
        .unwrap();
    let run_id = run.run_id;
    let child = runtime.execute_discovery(run).await.unwrap();
    assert_eq!(child.choices[1].media_id, kept);
    assert_eq!(child.evaluation.as_ref().unwrap().classified_count, 2);
    assert!(
        child
            .choices
            .iter()
            .filter(|choice| choice.media_id != kept)
            .all(|choice| choice.selection_rationale.is_some())
    );
    assert_eq!(
        serde_json::to_value(&child.request.filters).unwrap(),
        serde_json::to_value(&f.request.filters).unwrap()
    );
    let plan = child.query_plan.as_ref().unwrap();
    assert!(!serde_json::to_string(plan).unwrap().contains("source_refs"));
    let events = runtime.run_events(ferrex_core::api::types::intelligence::IntelligenceRunEventsRequest {
        run_id, after_sequence: None, limit: 256,
    }, Some(f.owner)).await.unwrap().events;
    assert!(
        events
            .iter()
            .any(|event| event.payload["reason"] == "missing_semantics")
    );
    let accepted = events
        .iter()
        .find(|event| event.payload["intent_coverage_v1"].is_object())
        .unwrap();
    assert_eq!(accepted.payload["validation_repairs"], 1);
    assert_eq!(accepted.payload["model_dispatches"], 5);
    let receipt = &accepted.payload["intent_coverage_v1"];
    assert_eq!(
        receipt["query_plan_revision"],
        ferrex_core::application::lab_selection::canonical_hash(plan).unwrap()
    );
    assert_eq!(receipt["bindings"][1]["source_ref"], "steering:0");
    assert_eq!(
        receipt["bindings"][1]["criterion_indices"],
        json!([0, 1, 2])
    );
    assert!(
        !selection
            .classification_identities
            .lock()
            .unwrap()
            .contains(&kept)
    );
    assert_eq!(
        serde_json::to_value(
            f.repository
                .read(&f.corpus, parent.id)
                .await
                .unwrap()
                .proposal
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(&parent).unwrap()
    );
    let operation = f
        .repository
        .operation_for_proposal(&f.corpus, child.id)
        .await
        .unwrap();
    let saved = ferrex_core::database::repositories::live_collections::LiveCollectionRepository::new(pool.clone())
        .create_from_proposal(&f.corpus,
            ferrex_core::api::types::live_collections::CreateLiveCollectionFromProposalRequest {
                evidence_revision: Some(child.evaluation.as_ref().unwrap().revision.clone()),
                request_id: Uuid::new_v4(), authority: operation.authority.clone(), proposal_id: child.id,
                proposal_revision: operation.proposal_revision.clone().unwrap(), reviewed_media_ids: child.choices.iter().map(|choice| choice.media_id).collect(),
                rule: operation.rule.clone(), title: "Coverage repair retained review".into(), automatic: false,
                refresh_interval_minutes: 60, pinned_media_ids: vec![], excluded_media_ids: vec![],
            }).await.unwrap();
    assert!(saved.pinned.is_empty());
    assert_eq!(
        saved.members,
        child
            .choices
            .iter()
            .map(|choice| choice.media_id)
            .collect::<Vec<_>>()
    );

    // Read the persisted policy and cross the plain discovery entry point used
    // by fresh policy planning. No interactive refinement context is present.
    let collections = ferrex_core::database::repositories::live_collections::LiveCollectionRepository::new(pool.clone());
    let state = collections
        .state(f.owner, saved.collection_id)
        .await
        .unwrap();
    let mut fresh = match &state.policy {
        ferrex_core::api::types::live_collections::LiveCollectionPolicyState::Configured { policy } => policy.discovery.clone(),
        _ => panic!("Saved rule must remain readable as a configured policy"),
    };
    fresh.request_id = Uuid::new_v4();
    let intent: Value = serde_json::from_str(&fresh.prompt).unwrap();
    assert_eq!(intent["semantic_steering"].as_array().unwrap().len(), 1);
    let (fresh_runtime, fresh_selection) =
        refinement_runtime_with_coverage(&pool, CoverageMode::NeverCover);
    let run = fresh_runtime
        .prepare_discovery(
            f.corpus.clone(),
            fresh,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    assert!(matches!(
        fresh_runtime.execute_discovery(run).await,
        Err(MediaError::DiscoveryFailed(DiscoveryFailure {
            reason: Some(DiscoveryFailureReason::MissingSemantics),
            stage: DiscoveryFailureStage::Planning,
            ..
        }))
    ));
    assert!(fresh_selection.typed_calls.lock().unwrap().is_empty());
    assert_eq!(
        serde_json::to_value(
            collections
                .state(f.owner, saved.collection_id)
                .await
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(&state).unwrap()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn incomplete_semantic_refinement_exhausts_bounded_repair_without_touching_parent(
    pool: PgPool,
) {
    let (f, parent) = reviewed_parent(&pool).await;
    let parent_operation = f
        .repository
        .operation_for_proposal(&f.corpus, parent.id)
        .await
        .unwrap();
    let (effective, context) = remaining_request(&f, &parent).await;
    let (runtime, selection) =
        refinement_runtime_with_coverage(&pool, CoverageMode::NeverCover);
    let run = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            effective,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(context),
        )
        .await
        .unwrap();
    let id = run.proposal_id;
    let failure = match runtime.execute_discovery(run).await {
        Err(MediaError::DiscoveryFailed(failure)) => failure,
        other => panic!("Expected typed planning failure, received {other:?}"),
    };
    assert_eq!(failure.kind, DiscoveryFailureKind::ProviderOutput);
    assert_eq!(failure.stage, DiscoveryFailureStage::Planning);
    assert_eq!(
        failure.reason,
        Some(DiscoveryFailureReason::MissingSemantics)
    );
    assert_eq!(failure.details.validation_repairs, Some(2));
    assert_eq!(failure.details.model_dispatches, Some(4));
    assert!(
        f.repository
            .evaluated_window(id, 0, 1, DiscoveryConsideredSort::Title)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(selection.classifications.load(Ordering::SeqCst), 0);
    assert!(selection.typed_calls.lock().unwrap().is_empty());
    let unchanged = f
        .repository
        .operation_for_proposal(&f.corpus, parent.id)
        .await
        .unwrap();
    assert_eq!(
        unchanged.proposal_revision,
        parent_operation.proposal_revision
    );
    assert_eq!(
        serde_json::to_value(unchanged.record.proposal.unwrap()).unwrap(),
        serde_json::to_value(&parent).unwrap()
    );
    assert_eq!(
        f.repository
            .read(&f.corpus, id)
            .await
            .unwrap()
            .failure
            .unwrap()
            .reason,
        Some(DiscoveryFailureReason::MissingSemantics)
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn remaining_retains_keep_outside_new_expression_and_filters_replacements(
    pool: PgPool,
) {
    let (f, parent) = reviewed_parent(&pool).await;
    let kept = parent.choices[1].media_id;
    let (effective, context) = remaining_request(&f, &parent).await;
    assert_eq!(context.retained_media_ids, vec![kept]);
    assert_eq!(effective.pinned_media_ids, vec![kept]);
    assert_eq!(
        serde_json::to_value(&effective.filters).unwrap(),
        serde_json::to_value(&f.request.filters).unwrap()
    );
    let (runtime, selection) = refinement_runtime(&pool);
    let run = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            effective,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(context),
        )
        .await
        .unwrap();
    let child = runtime.execute_discovery(run).await.unwrap();
    let plan: &DiscoveryQueryPlan = child.query_plan.as_ref().unwrap();
    let evidence = child
        .candidates
        .iter()
        .find(|e| e.metadata.media_id == kept)
        .expect("The retained identity must have published evidence");
    let metadata = evidence
        .details
        .as_ref()
        .unwrap()
        .structured_metadata
        .as_ref()
        .unwrap();
    assert_eq!(
        adventure_filter().evaluate(metadata).truth,
        TruthValue::False,
        "Controlled retained genres reproduce the captured seed guard's deterministic false"
    );
    assert_eq!(
        plan.logic
            .as_ref()
            .unwrap()
            .evaluate(metadata, &std::collections::BTreeMap::new())
            .truth,
        TruthValue::False,
        "Unknown semantic criteria cannot rescue the false catalog conjunction"
    );
    assert!(
        !plan
            .logic
            .as_ref()
            .unwrap()
            .has_supported_deterministic_branch(metadata),
        "The final catalog-branch guard would reject this same retained choice"
    );
    assert!(matches_hard_filters(
        &child.request.filters,
        &evidence.metadata
    ));
    assert_eq!(child.choices.len(), 3);
    assert_eq!(child.choices[1].media_id, kept);
    let replacements: HashSet<_> = child
        .choices
        .iter()
        .filter(|c| c.media_id != kept)
        .map(|c| c.title.as_str())
        .collect();
    assert_eq!(replacements, HashSet::from(["Drama 4", "Drama 5"]));
    assert!(
        !selection
            .classification_identities
            .lock()
            .unwrap()
            .contains(&kept)
    );
    let selector_packets: Vec<Value> = selection
        .typed_calls
        .lock()
        .unwrap()
        .iter()
        .filter(|call| call.stage == DiscoveryGenerationStage::Selection)
        .flat_map(|call| &call.messages)
        .filter_map(|message| {
            serde_json::from_str(message["content"].as_str()?).ok()
        })
        .filter(|packet: &Value| packet["initial_candidates"].is_array())
        .collect();
    assert_eq!(selector_packets.len(), 1);
    let selectable: HashSet<_> = selector_packets[0]["initial_candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|candidate| {
            candidate["evidence"]["identity"]["title"].as_str().unwrap()
        })
        .collect();
    assert_eq!(selectable, HashSet::from(["Drama 4", "Drama 5"]));
    assert_eq!(
        serde_json::to_value(
            f.repository
                .read(&f.corpus, parent.id)
                .await
                .unwrap()
                .proposal
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(&parent).unwrap()
    );

    // Continue reuses the accepted plan and carries every reviewed choice,
    // including the non-Adventure Keep, through the same mandatory seed path.
    let operation = f
        .repository
        .operation_for_proposal(&f.corpus, child.id)
        .await
        .unwrap();
    let saved = ferrex_core::database::repositories::live_collections::LiveCollectionRepository::new(pool.clone())
        .create_from_proposal(&f.corpus,
            ferrex_core::api::types::live_collections::CreateLiveCollectionFromProposalRequest {
                evidence_revision: Some(child.evaluation.as_ref().unwrap().revision.clone()),
                request_id: Uuid::new_v4(), authority: operation.authority.clone(), proposal_id: child.id,
                proposal_revision: operation.proposal_revision.clone().unwrap(),
                reviewed_media_ids: child.choices.iter().map(|choice| choice.media_id).collect(),
                rule: operation.rule.clone(), title: "Retained refinement reviewed explicitly".into(),
                automatic: false, refresh_interval_minutes: 60,
                pinned_media_ids: vec![], excluded_media_ids: vec![],
            }).await.unwrap();
    assert!(
        saved.pinned.is_empty(),
        "A refinement Keep must not become a durable Pin"
    );
    assert_eq!(
        saved.members,
        child
            .choices
            .iter()
            .map(|choice| choice.media_id)
            .collect::<Vec<_>>()
    );
    let (effective, context) = f
        .repository
        .prepare_refinement_request(
            &f.corpus,
            DiscoveryRefinementRequest {
                request_id: Uuid::new_v4(),
                continue_evaluation: true,
                base_proposal_id: child.id,
                base_revision: operation.proposal_revision.unwrap(),
                scope: DiscoveryRefinementScope::Remaining,
                steering: DiscoverySteering {
                    target: DiscoveryRefinementTarget::Results,
                    instruction: String::new(),
                },
                keep_media_ids: vec![kept],
                exclude_media_ids: vec![],
                reviewed_media_ids: Some(
                    child.choices.iter().map(|c| c.media_id).collect(),
                ),
            },
        )
        .await
        .unwrap();
    let runtime = manager(
        &pool,
        ScriptedProvider::new(vec![]),
        Duration::from_secs(120),
    );
    let run = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            effective,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(context),
        )
        .await
        .unwrap();
    let continued = runtime.execute_discovery(run).await.unwrap();
    assert_eq!(
        continued
            .choices
            .iter()
            .map(|c| c.media_id)
            .collect::<Vec<_>>(),
        child.choices.iter().map(|c| c.media_id).collect::<Vec<_>>()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn retained_refinement_rejects_changed_hard_filters_availability_and_access(
    pool: PgPool,
) {
    for condition in ["hard_filter", "availability", "access"] {
        let (f, parent) = reviewed_parent(&pool).await;
        let kept = parent.choices[1].media_id;
        let (effective, context) = remaining_request(&f, &parent).await;
        let (runtime, _) = refinement_runtime(&pool);
        let run = runtime
            .prepare_discovery_with_refinement(
                f.corpus.clone(),
                effective.clone(),
                f.repository.clone(),
                f.access.clone(),
                None,
                false,
                Some(context),
            )
            .await
            .unwrap();
        match condition {
            "hard_filter" => {
                sqlx::query("UPDATE movie_metadata SET release_date='1990-01-01' WHERE movie_id=$1")
                    .bind(kept.as_uuid()).execute(&pool).await.unwrap();
                let current = f
                    .repository
                    .evidence_for_ids(
                        &f.corpus,
                        &effective.library_ids,
                        &[kept],
                        false,
                    )
                    .await
                    .unwrap();
                assert_eq!(current.len(), 1);
                assert!(!matches_hard_filters(
                    &effective.filters,
                    &current[0].evidence.metadata
                ));
            }
            "availability" => {
                sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
                    .bind(kept.as_uuid()).execute(&pool).await.unwrap();
                assert!(
                    f.repository
                        .evidence_for_ids(
                            &f.corpus,
                            &effective.library_ids,
                            &[kept],
                            false
                        )
                        .await
                        .unwrap()
                        .is_empty()
                );
            }
            "access" => {
                sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1")
                    .bind(f.owner).execute(&pool).await.unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            matches!(
                runtime.execute_discovery(run).await,
                Err(MediaError::Conflict(_))
            ),
            "{condition}"
        );
        let current_corpus = f.access.resolve_corpus(f.owner).await.unwrap();
        if condition == "access" {
            assert!(
                matches!(
                    f.repository.read(&current_corpus, parent.id).await,
                    Err(MediaError::Conflict(_))
                ),
                "The old proposal must remain fenced after the authority change"
            );
        }
        let stored: Value = sqlx::query_scalar("SELECT proposal FROM semantic_discovery_runs WHERE id=$1 AND owner_id=$2")
            .bind(parent.id).bind(f.owner).fetch_one(&pool).await.unwrap();
        assert_eq!(
            stored,
            serde_json::to_value(&parent).unwrap(),
            "{condition} must preserve the parent"
        );
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn fresh_request_pin_outside_expression_is_validation_failure(
    pool: PgPool,
) {
    let mut f = controlled_fixture(&pool).await;
    let kept: Uuid = sqlx::query_scalar("SELECT id FROM movie_references WHERE library_id=$1 AND title='Drama 2'")
        .bind(f.request.library_ids[0].0).fetch_one(&pool).await.unwrap();
    f.request.pinned_media_ids = vec![MediaID::Movie(MovieID(kept))];
    let (runtime, _) = refinement_runtime(&pool);
    let run = runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let proposal_id = run.proposal_id;
    assert!(matches!(
        runtime.execute_discovery(run).await,
        Err(MediaError::DiscoveryFailed(DiscoveryFailure {
            kind: DiscoveryFailureKind::Validation,
            ..
        }))
    ));
    let failure = f
        .repository
        .read(&f.corpus, proposal_id)
        .await
        .unwrap()
        .failure
        .unwrap();
    assert_eq!(failure.kind, DiscoveryFailureKind::Validation);
    assert_eq!(failure.stage, DiscoveryFailureStage::Execution);
}
