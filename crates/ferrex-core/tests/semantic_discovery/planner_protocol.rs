//! Real manager/repository planning boundaries with scripted, unpaid transport.
#[path = "planner_draft_protocol.rs"]
mod planner_draft_protocol;

use super::*;
use ferrex_core::{
    application::intelligence_runtime::semantic_discovery::pipeline::DiscoveryPipelineProvider,
    error::MediaError,
    infra::intelligence::{
        DiscoveryChatTurnRequest, DiscoveryChatTurnResponse,
        DiscoveryClassificationRequest, DiscoveryClassificationResponse,
        DiscoveryGenerationStage, DiscoveryResearchRequest,
        DiscoveryResearchResponse, DiscoveryToolCall,
    },
    query::expression::{
        CreditKind, QueryExpression, QueryPredicate, TruthValue,
        compile_builder, metadata_from_snapshot,
    },
};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Copy)]
enum Mode {
    Repair,
    Exhausted,
    Unresolved,
    InvalidTool,
    Unsupported,
    NativeUnsupported,
    Cancelled,
    Semantic,
    Revoked,
}
struct ProtocolProvider {
    mode: Mode,
    truncate: bool,
    pool: PgPool,
    owner: Uuid,
    requests: Mutex<Vec<DiscoveryChatTurnRequest>>,
    planning: AtomicUsize,
    selection: Arc<ScriptedProvider>,
    dispatched: Notify,
}
impl ProtocolProvider {
    fn response(
        content: Option<Value>,
        calls: Vec<DiscoveryToolCall>,
    ) -> DiscoveryChatTurnResponse {
        let content = content.map(|v| v.to_string());
        DiscoveryChatTurnResponse {
            message: if calls.is_empty() {
                json!({"role":"assistant","content":content})
            } else {
                json!({"role":"assistant","content":null,"tool_calls":calls.iter().map(|c|json!({"id":c.id,"type":"function","function":{"name":c.name,"arguments":c.arguments.to_string()}})).collect::<Vec<_>>()})
            },
            content,
            tool_calls: calls,
            model_snapshot: "scripted-planner-protocol".into(),
            response_model: NEMOTRON_MODEL.into(),
            provider: NEMOTRON_PROVIDER.into(),
            usage: json!({"total_tokens":10}),
        }
    }
    fn draft(
        req: &DiscoveryChatTurnRequest,
        mapped: bool,
        semantic_only: bool,
    ) -> Value {
        let packet: Value =
            serde_json::from_str(req.messages[1]["content"].as_str().unwrap())
                .unwrap();
        let original: DiscoveryRequest =
            serde_json::from_value(packet["request"].clone()).unwrap();
        let mut filters = serde_json::to_value(&original.filters).unwrap();
        filters["genres_all"] = json!(original.filters.genres_all);
        let expression = actor_expression();
        json!({"version":4,"explicit_filters":filters,"hard_filters":filters,"semantic_criteria":[{
            "id":"appeal","question":"Does available evidence support a substantial serious acting performance?","scope":"the requested acting performance, including roles in comedies","positive_criteria":["substantial serious acting performance"],"negative_criteria":[],"research_recipe":{"version":2,"kind":"interpretive","question":"Does exact work evidence establish the requested criterion?","required_evidence":["Evidence of the requested quality in this work"],"scope":"this exact work","requires_external_evidence":false,"shared_targets":[],"obvious_gap_fields":[]},"required_fields":["description"]}],
            "assumptions":[],"recognized_clauses":[],"conflicts":[],"logic":{
            "result_limit":original.target_count,
            "deterministic_filters":if semantic_only {json!([])}else{json!([{"id":"private-predicate-marker","expression":expression}])},
            "expression":if semantic_only {json!({"op":"criterion","id":"appeal"})}else{json!({"op":"all","expressions":[{"op":"filter","id":"private-predicate-marker"},{"op":"criterion","id":"appeal"}]})},
            "clause_mappings":if mapped {json!([{"clause":original.prompt,"filter_ids":if semantic_only {json!([])}else{json!(["private-predicate-marker"])},"criterion_ids":["appeal"]}])}else{json!([])},
            "classification_disposition":if semantic_only {"semantic"}else{"mixed"}}})
    }
}
fn actor_expression() -> QueryExpression {
    compile_builder("credit(person=19292, kind='cast')").unwrap()
}
fn tool(id: &str, name: &str, arguments: Value) -> DiscoveryToolCall {
    DiscoveryToolCall {
        id: id.into(),
        name: name.into(),
        arguments,
    }
}
#[async_trait]
impl DiscoveryPipelineProvider for ProtocolProvider {
    async fn chat(
        &self,
        req: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        self.requests.lock().unwrap().push(req.clone());
        if req.stage != DiscoveryGenerationStage::Planning {
            return DiscoveryPipelineProvider::chat(
                self.selection.as_ref(),
                req,
                options,
            )
            .await;
        }
        assert_eq!(
            options.max_retries, None,
            "router configuration owns the bounded retry policy"
        );
        assert_eq!(req.response_schema.is_none(), !req.tools.is_empty());
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM semantic_discovery_evaluations e JOIN semantic_discovery_runs r ON r.id=e.proposal_id WHERE r.owner_id=$1"
            )
            .bind(self.owner)
            .fetch_one(&self.pool)
            .await
            .unwrap(),
            0,
            "No corpus evaluation may start before complete local plan validation"
        );
        assert_eq!(self.selection.classifications.load(Ordering::Relaxed), 0);
        assert_eq!(self.selection.researches.load(Ordering::Relaxed), 0);
        let dispatched = self.planning.fetch_add(1, Ordering::Relaxed);
        if self.truncate && dispatched == 0 {
            assert!(!req.output_recovery);
            return Err(IntelligenceProviderError::IncompleteOutput {
                reason: IntelligenceOutputFinishReason::OutputLimit,
                max_output_tokens: 235929,
                usage: IntelligenceTokenUsage {
                    prompt_tokens: Some(4114),
                    completion_tokens: Some(4096),
                    total_tokens: Some(8210),
                    cost_microusd: None,
                },
            });
        }
        let ordinal = dispatched - usize::from(self.truncate);
        if self.truncate && ordinal == 0 {
            assert!(req.output_recovery);
        }
        let answer = match self.mode {
            Mode::NativeUnsupported => {
                return Err(IntelligenceProviderError::ToolContractViolation {
                    usage: IntelligenceTokenUsage {
                        total_tokens: Some(10),
                        ..Default::default()
                    },
                });
            }
            Mode::Cancelled if ordinal == 0 => {
                Self::response(Some(Self::draft(&req, false, false)), vec![])
            }
            Mode::Cancelled => {
                self.dispatched.notify_one();
                return std::future::pending().await;
            }
            Mode::Semantic => {
                Self::response(Some(Self::draft(&req, true, true)), vec![])
            }
            Mode::Exhausted => {
                Self::response(Some(Self::draft(&req, false, false)), vec![])
            }
            Mode::Unresolved => {
                Self::response(Some(Self::draft(&req, true, false)), vec![])
            }
            Mode::Revoked => {
                sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(self.owner).execute(&self.pool).await.unwrap();
                Self::response(Some(Self::draft(&req, false, false)), vec![])
            }
            Mode::Unsupported => Self::response(
                None,
                vec![tool("unknown-1", "write_catalog", json!({}))],
            ),
            Mode::InvalidTool if ordinal == 0 => Self::response(
                None,
                vec![tool(
                    "invalid-1",
                    "compile_query",
                    json!({"builder":"__import__('os').system('never execute')"}),
                )],
            ),
            Mode::Repair if ordinal == 0 => {
                Self::response(Some(Self::draft(&req, false, false)), vec![])
            }
            Mode::Repair | Mode::InvalidTool if ordinal == 1 => Self::response(
                None,
                vec![
                    tool(
                        "lookup-1",
                        "entity_lookup",
                        json!({"kind":"person","name":"Adam Sandler"}),
                    ),
                    tool(
                        "compile-1",
                        "compile_query",
                        json!({"builder":"credit(person=19292, kind='cast')"}),
                    ),
                    tool(
                        "preview-1",
                        "expression_preview",
                        json!({"expression":actor_expression()}),
                    ),
                ],
            ),
            Mode::Repair | Mode::InvalidTool => {
                let reports: Vec<Value> = req
                    .messages
                    .iter()
                    .filter(|m| m["role"] == "tool")
                    .map(|m| {
                        serde_json::from_str(m["content"].as_str().unwrap())
                            .unwrap()
                    })
                    .collect();
                assert!(reports.iter().any(|r| {
                    r["entities"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|e| e["id"] == 19292))
                }));
                assert!(reports.iter().any(|r| r["expression"]
                    == serde_json::to_value(actor_expression()).unwrap()));
                assert!(
                    reports.iter().any(|r| r["matched"] == 6),
                    "Actual authorized preview must accompany exact expression binding"
                );
                Self::response(Some(Self::draft(&req, true, false)), vec![])
            }
        };
        Ok(answer)
    }
    async fn classify(
        &self,
        r: DiscoveryClassificationRequest,
        o: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        DiscoveryPipelineProvider::classify(self.selection.as_ref(), r, o).await
    }
    async fn research(
        &self,
        r: DiscoveryResearchRequest,
        o: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        DiscoveryPipelineProvider::research(self.selection.as_ref(), r, o).await
    }
}
async fn setup(
    pool: &PgPool,
    mode: Mode,
    truncate: bool,
) -> (Fixture, Arc<ProtocolProvider>, Arc<IntelligenceRunManager>) {
    let mut f = fixture(pool, 6).await;
    f.request.prompt = if matches!(mode, Mode::Semantic) {
        "Serious dramatic performances".into()
    } else {
        "Serious adam sandler roles".into()
    };
    f.request.target_count = 3;
    f.request.pinned_media_ids.clear();
    f.request.reference_media_ids.clear();
    f.request.filters.exclude_media_ids.clear();
    f.request.filters.media_kinds.clear();
    let expression = actor_expression();
    let QueryExpression::Predicate {
        predicate: QueryPredicate::Credit { credit },
    } = &expression
    else {
        panic!("Expected exact broad cast expression")
    };
    assert_eq!(credit.person_id, 19292);
    assert_eq!(credit.kind, CreditKind::Cast);
    assert!(credit.scopes.is_empty());
    assert!(credit.job.is_none() && credit.department.is_none());
    let fetched_at = chrono::Utc::now().timestamp();
    let cast:ferrex_model::details::CastMember=serde_json::from_value(json!({"id":19292,"name":"Adam Sandler","character":"Scripted serious role","order":0})).unwrap();
    // A separate typed Series projection confirms that the same repaired cast
    // expression remains broad; current movie-only corpus coverage is no gate.
    let series:ferrex_model::details::EnhancedSeriesDetails=serde_json::from_value(json!({
        "id":900001,"name":"Scripted series scope witness","images":ferrex_model::image::MediaImages::default(),
        "cast":[cast.clone()],"crew":[],"external_ids":ferrex_model::details::ExternalIds::default(),
        "metadata_coverage":[{"field":"cast","scope":"series_aggregate","fetched_at":fetched_at}]
    })).unwrap();
    assert_eq!(
        expression
            .evaluate(
                &metadata_from_snapshot(
                    "series",
                    &serde_json::to_value(series).unwrap()
                )
                .unwrap()
            )
            .truth,
        TruthValue::True
    );
    let rows: Vec<(Uuid, i64, String)> = sqlx::query_as(
        "SELECT id,tmdb_id,title FROM movie_references WHERE library_id=$1",
    )
    .bind(f.request.library_ids[0].0)
    .fetch_all(pool)
    .await
    .unwrap();
    for (id, tmdb, title) in rows {
        let snapshot:ferrex_model::details::EnhancedMovieDetails=serde_json::from_value(json!({
            "id":tmdb,"title":title,"release_date":"2024-01-01","overview":"Scripted serious performance evidence","runtime":90,
            "genres":[{"id":18,"name":"Drama"}],"images":ferrex_model::image::MediaImages::default(),
            "cast":[cast.clone()],"crew":[],"external_ids":ferrex_model::details::ExternalIds::default(),
            "metadata_coverage":[{"field":"cast","scope":"movie","fetched_at":fetched_at},
                {"field":"title","scope":"movie","fetched_at":fetched_at},{"field":"release_date","scope":"movie","fetched_at":fetched_at},
                {"field":"overview","scope":"movie","fetched_at":fetched_at},{"field":"genres","scope":"movie","fetched_at":fetched_at}]
        })).unwrap();
        assert_eq!(snapshot.id, u64::try_from(tmdb).unwrap());
        let payload = serde_json::to_value(snapshot).unwrap();
        assert_eq!(
            expression
                .evaluate(&metadata_from_snapshot("movie", &payload).unwrap())
                .truth,
            TruthValue::True
        );
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,$2,$3,now())").bind(id).bind(tmdb).bind(payload).execute(pool).await.unwrap();
    }
    let provider = Arc::new(ProtocolProvider {
        mode,
        truncate,
        pool: pool.clone(),
        owner: f.owner,
        requests: Mutex::new(vec![]),
        planning: AtomicUsize::new(0),
        selection: ScriptedProvider::new(vec![Step::PickAll]),
        dispatched: Notify::new(),
    });
    let runtime = Arc::new(
        IntelligenceRunManager::from_repositories(
            IntelligenceRunManagerConfig {
                enabled: true,
                provider_name: "openrouter".into(),
                default_model: Some(NEMOTRON_MODEL.into()),
                total_timeout: Duration::from_secs(180),
                model_timeout: Duration::from_secs(60),
                ..Default::default()
            },
            Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
            Arc::new(PostgresQueryRepository::new(pool.clone())),
            ScriptedProvider::new(vec![]),
        )
        .with_discovery_pipeline_provider(provider.clone()),
    );
    (f, provider, runtime)
}
async fn execute(
    f: &Fixture,
    runtime: &IntelligenceRunManager,
) -> (Uuid, Uuid, Result<DiscoveryProposal, MediaError>) {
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
    let id = run.proposal_id;
    let run_id = run.run_id;
    (id, run_id, runtime.execute_discovery(run).await)
}
async fn audit(
    runtime: &IntelligenceRunManager,
    run_id: Uuid,
    owner: Uuid,
) -> Vec<Value> {
    use ferrex_core::api::types::intelligence::IntelligenceRunEventsRequest;
    let mut after_sequence = None;
    let mut events = Vec::new();
    loop {
        let response = runtime
            .run_events(
                IntelligenceRunEventsRequest {
                    run_id,
                    after_sequence,
                    limit: 100,
                },
                Some(owner),
            )
            .await
            .unwrap();
        let last = response.events.last().map(|event| event.sequence);
        events.extend(response.events.into_iter().map(|e| e.payload));
        if !response.page.has_more {
            return events;
        }
        assert!(last > after_sequence, "replay cursor did not advance");
        after_sequence = last;
    }
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn native_limit_recovery_then_clause_and_identity_repair_precedes_evaluation(
    pool: PgPool,
) {
    let (f, p, runtime) = setup(&pool, Mode::Repair, true).await;
    let (id, run_id, result) = execute(&f, &runtime).await;
    let proposal = result.unwrap();
    assert_eq!(proposal.choices.len(), 3);
    assert!(proposal.evaluation.as_ref().unwrap().complete);
    assert_eq!(p.planning.load(Ordering::Relaxed), 4);
    assert_eq!(
        proposal
            .query_plan
            .as_ref()
            .unwrap()
            .logic
            .as_ref()
            .unwrap()
            .deterministic_filters[0]
            .expression,
        actor_expression()
    );
    let events = audit(&runtime, run_id, f.owner).await;
    let rejected = events
        .iter()
        .find(|e| e["reason"] == "clause_mappings")
        .unwrap();
    assert_eq!(rejected["details"]["missing_clause_mappings"], 2);
    assert_eq!(rejected["details"]["unresolved_entities"], 1);
    assert_eq!(rejected["details"]["unbound_filters"], 1);
    assert_eq!(events.iter().filter(|e| e["tool"].is_string()).count(), 3);
    assert!(
        events.iter().any(|e| e["repair_outcome"] == "accepted"
            && e["validation_repairs"] == 1)
    );
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("private-predicate-marker")
    );
    assert!(events.iter().any(|e| e["repair_outcome"] == "accepted"
        && e["last_rejection_reason"] == "clause_mappings"));
    assert!(events.iter().any(|e| e["tool"] == "entity_lookup"
        && e["outcome"]["returned_identities"] == 1));
    assert!(events.iter().any(|e| e["tool"] == "expression_preview"
        && e["outcome"]["matched"] == 6
        && e["outcome"]["unknown"] == 0
        && e["outcome"]["inspected"] == 6));
    let tokens: i64 = sqlx::query_scalar(
        "SELECT accounted_tokens FROM semantic_discovery_runs WHERE id=$1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        tokens,
        8210 + 40,
        "Rejected usage once, three valid planner responses and one selector; evidence stages explicitly report zero"
    );
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn truncated_planner_exhaustion_persists_specific_safe_reason_and_never_evaluates(
    pool: PgPool,
) {
    let (f, p, runtime) = setup(&pool, Mode::Exhausted, true).await;
    let (id, run_id, result) = execute(&f, &runtime).await;
    let MediaError::DiscoveryFailed(failure) = result.unwrap_err() else {
        panic!("Expected typed planning failure")
    };
    assert_eq!(failure.kind, DiscoveryFailureKind::ProviderOutput);
    assert_eq!(failure.stage, DiscoveryFailureStage::Planning);
    assert_eq!(failure.reason, Some(DiscoveryFailureReason::ClauseMappings));
    assert!(failure.retryable);
    assert_eq!(failure.details.validation_repairs, Some(2));
    assert_eq!(failure.details.model_dispatches, Some(4));
    let stored = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    assert_eq!(stored.record.failure, Some(failure.clone()));
    assert_eq!(
        stored.record.error.as_deref(),
        Some(failure.message.as_str())
    );
    assert!(stored.record.proposal.is_none());
    assert_eq!(p.planning.load(Ordering::Relaxed), 4);
    assert_eq!(p.selection.classifications.load(Ordering::Relaxed), 0);
    assert_eq!(p.selection.researches.load(Ordering::Relaxed), 0);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM semantic_discovery_evaluations"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );
    let events = audit(&runtime, run_id, f.owner).await;
    assert_eq!(
        events
            .iter()
            .filter(|e| e["reason"] == "clause_mappings")
            .count(),
        3
    );
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("private-predicate-marker")
    );
    let accounted:(i64,i32)=sqlx::query_as("SELECT accounted_tokens,charged_requests FROM semantic_discovery_runs WHERE id=$1").bind(id).fetch_one(&pool).await.unwrap();
    assert_eq!(accounted, (8240, 4));
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn unresolved_guessed_entity_is_bounded_by_two_repairs_not_twenty_four_dispatches(
    pool: PgPool,
) {
    let (f, p, runtime) = setup(&pool, Mode::Unresolved, false).await;
    let (_, _, result) = execute(&f, &runtime).await;
    let MediaError::DiscoveryFailed(failure) = result.unwrap_err() else {
        panic!("Expected typed planning failure")
    };
    // Whole-AST binding is independently required before entity authorization;
    // both unresolved and unbound evidence counts remain visible together.
    assert_eq!(
        failure.reason,
        Some(DiscoveryFailureReason::UnboundExpression)
    );
    assert_eq!(failure.details.unresolved_entities, Some(1));
    assert_eq!(failure.details.unbound_filters, Some(1));
    assert_eq!(failure.details.validation_repairs, Some(2));
    assert_eq!(p.planning.load(Ordering::Relaxed), 3);
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn invalid_approved_builder_repairs_but_unapproved_action_fails_closed(
    pool: PgPool,
) {
    for mode in [
        Mode::InvalidTool,
        Mode::Unsupported,
        Mode::NativeUnsupported,
    ] {
        let (f, p, runtime) = setup(&pool, mode, false).await;
        let (id, run_id, result) = execute(&f, &runtime).await;
        if matches!(mode, Mode::InvalidTool) {
            assert_eq!(result.unwrap().choices.len(), 3);
            assert_eq!(p.planning.load(Ordering::Relaxed), 3);
            let events = audit(&runtime, run_id, f.owner).await;
            assert!(events.iter().any(|e| e["tool"] == "compile_query"
                && e["validated"] == false
                && e["reason"] == "tool_expression"));
        } else {
            let MediaError::DiscoveryFailed(failure) = result.unwrap_err()
            else {
                panic!("Expected tool contract failure")
            };
            assert_eq!(
                failure.reason,
                Some(DiscoveryFailureReason::ToolContract)
            );
            assert_eq!(failure.details.validation_repairs, Some(0));
            assert_eq!(p.planning.load(Ordering::Relaxed), 1);
            assert_eq!(p.selection.classifications.load(Ordering::Relaxed), 0);
            assert_eq!(failure.details.model_dispatches, Some(1));
            if matches!(mode, Mode::NativeUnsupported) {
                let accounted:(i64,i32)=sqlx::query_as("SELECT accounted_tokens,charged_requests FROM semantic_discovery_runs WHERE id=$1").bind(id).fetch_one(&pool).await.unwrap();
                assert_eq!(
                    accounted,
                    (10, 1),
                    "Attributed rejected native call is accounted exactly once"
                );
            }
        }
    }
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn valid_semantic_only_first_draft_requires_no_arbitrary_tool_round(
    pool: PgPool,
) {
    let (f, p, runtime) = setup(&pool, Mode::Semantic, false).await;
    let (_, _, result) = execute(&f, &runtime).await;
    assert_eq!(result.unwrap().choices.len(), 3);
    assert_eq!(p.planning.load(Ordering::Relaxed), 1);
    let requests = p.requests.lock().unwrap();
    assert!(!requests[0].tools.is_empty());
    assert!(requests[0].response_schema.is_none());
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn access_change_after_rejected_draft_prevents_repair_redispatch(
    pool: PgPool,
) {
    let (f, p, runtime) = setup(&pool, Mode::Revoked, false).await;
    let (_, _, result) = execute(&f, &runtime).await;
    assert!(matches!(result, Err(MediaError::Conflict(_))));
    assert_eq!(p.planning.load(Ordering::Relaxed), 1);
    assert_eq!(p.selection.classifications.load(Ordering::Relaxed), 0);
    assert_eq!(p.selection.researches.load(Ordering::Relaxed), 0);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM semantic_discovery_evaluations"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn cancellation_during_planner_repair_keeps_evaluation_absent_and_usage_conservative(
    pool: PgPool,
) {
    let (f, p, runtime) = setup(&pool, Mode::Cancelled, false).await;
    let prepared = runtime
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
    let id = prepared.proposal_id;
    let run_id = prepared.run_id;
    let active = runtime.clone();
    let task =
        tokio::spawn(async move { active.execute_discovery(prepared).await });
    tokio::time::timeout(Duration::from_secs(10), p.dispatched.notified())
        .await
        .unwrap();
    runtime
        .cancel_run(
            run_id,
            Some(f.owner),
            IntelligenceRunCancelRequest::default(),
        )
        .await
        .unwrap();
    assert!(matches!(task.await.unwrap(), Err(MediaError::Cancelled(_))));
    assert_eq!(p.planning.load(Ordering::Relaxed), 2);
    assert_eq!(p.selection.classifications.load(Ordering::Relaxed), 0);
    assert_eq!(p.selection.researches.load(Ordering::Relaxed), 0);
    let operation = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    assert_eq!(
        operation.record.failure.as_ref().unwrap().kind,
        DiscoveryFailureKind::Cancelled
    );
    assert!(operation.record.proposal.is_none());
    let accounted:(i64,bool,i32)=sqlx::query_as("SELECT accounted_tokens,usage_known,charged_requests FROM semantic_discovery_runs WHERE id=$1").bind(id).fetch_one(&pool).await.unwrap();
    assert_eq!(accounted, (10, false, 2));
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM semantic_discovery_evaluations"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );
    let events = audit(&runtime, run_id, f.owner).await;
    assert_eq!(
        events
            .iter()
            .filter(|e| e["reason"] == "clause_mappings")
            .count(),
        1
    );
    assert!(!events.iter().any(|e| e["repair_outcome"] == "accepted"));
}
