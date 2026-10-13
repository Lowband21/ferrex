//! Production runtime/replay/readback with scripted providers and disposable DB.
use super::*;
use ferrex_core::{
    api::types::intelligence::IntelligenceRunEventsRequest,
    application::intelligence_runtime::semantic_discovery::pipeline::DiscoveryPipelineProvider,
    error::MediaError,
    infra::intelligence::{
        DiscoveryChatTurnRequest, DiscoveryChatTurnResponse,
        DiscoveryClassificationRequest, DiscoveryClassificationResponse,
        DiscoveryGenerationStage, DiscoveryResearchRequest,
        DiscoveryResearchResponse,
    },
};

struct RetryProvider {
    scripted: Arc<ScriptedProvider>,
    attempted: std::sync::atomic::AtomicBool,
}

/// Reject precisely the first progress append after the provider has produced
/// a result. Sequence increments survive the trigger's rollback, so subsequent
/// progress appends succeed and the test can prove injection actually happened.
struct ProgressAppendFailureProvider {
    scripted: Arc<ScriptedProvider>,
    pool: PgPool,
    injected: std::sync::atomic::AtomicBool,
    return_usage_error: bool,
}

#[async_trait]
impl DiscoveryPipelineProvider for ProgressAppendFailureProvider {
    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        let inject = !self.injected.swap(true, Ordering::SeqCst);
        let result = if inject && self.return_usage_error {
            Err(IntelligenceProviderError::IncompleteOutput {
                reason: IntelligenceOutputFinishReason::OutputLimit,
                max_output_tokens: 4096,
                usage: IntelligenceTokenUsage {
                    total_tokens: Some(17),
                    ..Default::default()
                },
            })
        } else {
            DiscoveryPipelineProvider::chat(
                self.scripted.as_ref(),
                request,
                options,
            )
            .await
        };
        if inject {
            sqlx::raw_sql(
                "CREATE SEQUENCE progress_append_attempts;
                 CREATE FUNCTION reject_first_return_progress() RETURNS trigger LANGUAGE plpgsql AS $$
                 BEGIN
                   IF NEW.payload ? 'discovery_progress_v1' AND nextval('progress_append_attempts') = 1 THEN
                     RAISE EXCEPTION 'fixture rejects only post-provider progress append';
                   END IF;
                   RETURN NEW;
                 END $$;
                 CREATE TRIGGER reject_first_return_progress BEFORE INSERT ON intelligence_run_events
                 FOR EACH ROW EXECUTE FUNCTION reject_first_return_progress();",
            )
            .execute(&self.pool)
            .await
            .unwrap();
        }
        result
    }

    async fn classify(
        &self,
        request: DiscoveryClassificationRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        DiscoveryPipelineProvider::classify(
            self.scripted.as_ref(),
            request,
            options,
        )
        .await
    }

    async fn research(
        &self,
        request: DiscoveryResearchRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        DiscoveryPipelineProvider::research(
            self.scripted.as_ref(),
            request,
            options,
        )
        .await
    }
}

#[async_trait]
impl DiscoveryPipelineProvider for RetryProvider {
    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        if request.stage == DiscoveryGenerationStage::Planning
            && !self.attempted.swap(true, Ordering::SeqCst)
        {
            return Err(IntelligenceProviderError::IncompleteOutput {
                reason: IntelligenceOutputFinishReason::OutputLimit,
                max_output_tokens: 4096,
                usage: IntelligenceTokenUsage::default(),
            });
        }
        DiscoveryPipelineProvider::chat(
            self.scripted.as_ref(),
            request,
            options,
        )
        .await
    }

    async fn classify(
        &self,
        request: DiscoveryClassificationRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        DiscoveryPipelineProvider::classify(
            self.scripted.as_ref(),
            request,
            options,
        )
        .await
    }

    async fn research(
        &self,
        request: DiscoveryResearchRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        DiscoveryPipelineProvider::research(
            self.scripted.as_ref(),
            request,
            options,
        )
        .await
    }
}

async fn prepare(f: &Fixture, runtime: &IntelligenceRunManager) -> ferrex_core::application::intelligence_runtime::semantic_discovery::PreparedDiscoveryRun{
    runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn post_provider_progress_failure_preserves_response_and_usage(
    pool: PgPool,
) {
    for return_usage_error in [false, true] {
        let f = fixture(&pool, 5).await;
        let provider = Arc::new(ProgressAppendFailureProvider {
            scripted: ScriptedProvider::new(vec![Step::Plan, Step::PickAll]),
            pool: pool.clone(),
            injected: std::sync::atomic::AtomicBool::new(false),
            return_usage_error,
        });
        let runtime = IntelligenceRunManager::from_repositories(
            IntelligenceRunManagerConfig {
                enabled: true,
                provider_name: "openrouter".into(),
                default_model: Some(NEMOTRON_MODEL.into()),
                model_timeout: Duration::from_secs(60),
                total_timeout: Duration::from_secs(120),
                ..Default::default()
            },
            Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
            Arc::new(PostgresQueryRepository::new(pool.clone())),
            provider.scripted.clone(),
        )
        .with_discovery_pipeline_provider(provider.clone());
        let run = prepare(&f, &runtime).await;
        let run_id = run.run_id;
        let proposal_id = run.proposal_id;
        let proposal = runtime.execute_discovery(run).await.unwrap();
        assert!(!proposal.choices.is_empty());
        assert_eq!(provider.scripted.typed_calls.lock().unwrap().len(), 2);
        let (tokens, requests): (i64, i32) = sqlx::query_as(
            "SELECT accounted_tokens, charged_requests FROM semantic_discovery_runs WHERE id=$1",
        )
        .bind(proposal_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(tokens, if return_usage_error { 37 } else { 20 });
        assert_eq!(
            requests,
            2 + i32::from(return_usage_error)
                + provider.scripted.classifications.load(Ordering::SeqCst)
                    as i32,
        );
        let attempts: i64 = sqlx::query_scalar(
            "SELECT last_value FROM progress_append_attempts",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let persisted: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM intelligence_run_events WHERE run_id=$1 AND payload ? 'discovery_progress_v1' AND sequence > (SELECT MIN(sequence) FROM intelligence_run_events WHERE run_id=$1 AND payload->'discovery_progress_v1'->'stages' @> '[{\"active\":[{\"activity\":\"provider_request\"}]}]'::jsonb)",
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(attempts, persisted + 1, "only the injected append failed");
        let events: Vec<Value> = sqlx::query_scalar(
            "SELECT payload->'discovery_progress_v1' FROM intelligence_run_events WHERE run_id=$1 AND payload ? 'discovery_progress_v1' ORDER BY sequence",
        )
        .bind(run_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        let snapshots: Vec<DiscoveryRuntimeProgress> = events
            .into_iter()
            .map(|value| serde_json::from_value(value).unwrap())
            .collect();
        assert!(
            snapshots.iter().any(|snapshot| {
                snapshot.state == DiscoveryProgressState::Running
                    && snapshot.stages.iter().any(|stage| {
                        stage.stage == DiscoveryProgressStage::Interpretation
                            && stage.active.is_empty()
                            && stage.finished_activities == 2
                            && stage.failed_activities
                                == u32::from(return_usage_error)
                            && stage.reported_retries
                                == u32::from(return_usage_error)
                    })
            }),
            "the next durable snapshot retains the measured provider closure"
        );
        assert_eq!(
            snapshots.last().unwrap().state,
            DiscoveryProgressState::Finished
        );
        sqlx::raw_sql(
            "DROP TRIGGER reject_first_return_progress ON intelligence_run_events;
             DROP FUNCTION reject_first_return_progress();
             DROP SEQUENCE progress_append_attempts;",
        )
        .execute(&pool)
        .await
        .unwrap();
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn actual_output_retry_preserves_failed_visit_and_elapsed_history(
    pool: PgPool,
) {
    let f = fixture(&pool, 5).await;
    let provider = Arc::new(RetryProvider {
        scripted: ScriptedProvider::new(vec![Step::Plan, Step::PickAll]),
        attempted: std::sync::atomic::AtomicBool::new(false),
    });
    let runtime = IntelligenceRunManager::from_repositories(
        IntelligenceRunManagerConfig {
            enabled: true,
            provider_name: "openrouter".into(),
            default_model: Some(NEMOTRON_MODEL.into()),
            model_timeout: Duration::from_secs(60),
            total_timeout: Duration::from_secs(120),
            ..Default::default()
        },
        Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
        Arc::new(PostgresQueryRepository::new(pool.clone())),
        provider.scripted.clone(),
    )
    .with_discovery_pipeline_provider(provider.clone());
    let run = prepare(&f, &runtime).await;
    let run_id = run.run_id;
    runtime.execute_discovery(run).await.unwrap();
    let snapshot = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap()
        .progress
        .unwrap()
        .snapshot;
    let interpretation = snapshot
        .stages
        .iter()
        .find(|s| s.stage == DiscoveryProgressStage::Interpretation)
        .unwrap();
    assert_eq!(interpretation.reported_retries, 1);
    assert_eq!(interpretation.failed_activities, 1);
    assert_eq!(
        interpretation.last_outcome,
        Some(DiscoveryProgressOutcome::Finished)
    );
    assert_eq!(snapshot.state, DiscoveryProgressState::Finished);
    let replay = runtime
        .run_events(
            IntelligenceRunEventsRequest {
                run_id,
                after_sequence: None,
                limit: 200,
            },
            Some(f.owner),
        )
        .await
        .unwrap();
    let snapshots: Vec<DiscoveryRuntimeProgress> = replay
        .events
        .iter()
        .filter_map(|event| event.payload.get("discovery_progress_v1"))
        .map(|snapshot| serde_json::from_value(snapshot.clone()).unwrap())
        .collect();
    assert!(
        snapshots
            .windows(2)
            .all(|pair| pair[0].elapsed_ms <= pair[1].elapsed_ms)
    );
    assert!(snapshots.iter().any(|s| s.stages.iter().any(|stage| {
        stage.active.iter().any(|activity| {
            activity.retry == Some(DiscoveryProgressRetry::OutputRecovery)
        })
    })));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn replay_reconnect_and_authority_preserve_exact_run_progress(
    pool: PgPool,
) {
    let f = fixture(&pool, 5).await;
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::PickAll]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let run = prepare(&f, &runtime).await;
    let run_id = run.run_id;
    let queued = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap()
        .progress
        .unwrap();
    assert_eq!(queued.snapshot.state, DiscoveryProgressState::Queued);
    assert!(queued.snapshot.stages.is_empty());
    runtime.execute_discovery(run).await.unwrap();
    let repository = SemanticDiscoveryRepository::new(pool.clone());
    let operation = repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    let terminal = operation.progress.as_ref().unwrap();
    assert_eq!(terminal.snapshot.run_id, run_id);
    assert_eq!(terminal.snapshot.request_id, f.request.request_id);
    assert_eq!(terminal.snapshot.state, DiscoveryProgressState::Finished);
    assert!(terminal.snapshot.timing_complete);
    assert_eq!(terminal.snapshot.stages.len(), 3);
    assert!(
        terminal
            .snapshot
            .stages
            .iter()
            .all(|stage| stage.active.is_empty())
    );
    let events = runtime
        .run_events(
            IntelligenceRunEventsRequest {
                run_id,
                after_sequence: Some(queued.sequence),
                limit: 200,
            },
            Some(f.owner),
        )
        .await
        .unwrap();
    assert!(
        events
            .events
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence)
    );
    assert!(events.events.iter().all(
        |event| event.sequence > queued.sequence && event.run_id == run_id
    ));
    let snapshots: Vec<_> = events
        .events
        .iter()
        .filter_map(|event| {
            event
                .payload
                .get("discovery_progress_v1")
                .map(|snapshot| (event.sequence, snapshot))
        })
        .collect();
    assert_eq!(snapshots.last().unwrap().0, terminal.sequence);
    assert_eq!(
        serde_json::from_value::<DiscoveryRuntimeProgress>(
            snapshots.last().unwrap().1.clone()
        )
        .unwrap(),
        terminal.snapshot
    );
    assert!(snapshots.iter().any(|(_, value)| {
        value["stages"].as_array().is_some_and(|stages| {
            stages.iter().any(|stage| {
                stage["active"].as_array().is_some_and(|activities| {
                    activities.iter().any(|a| a["waiting_for_provider"] == true)
                })
            })
        })
    }));
    for (_, snapshot) in &snapshots {
        assert!(!snapshot.to_string().contains(&f.request.prompt));
        assert!(!snapshot.to_string().contains("Known Reference"));
    }
    let calls = provider.typed_calls.lock().unwrap().len();
    let reconnected = repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap()
        .progress
        .unwrap();
    assert_eq!(reconnected.snapshot, terminal.snapshot);
    assert_eq!(reconnected.sequence, terminal.sequence);
    assert!(
        reconnected.server_observed_at_epoch_ms
            >= terminal.server_observed_at_epoch_ms
    );
    assert_eq!(
        provider.typed_calls.lock().unwrap().len(),
        calls,
        "reconnect cannot redispatch"
    );
    let foreign = fixture(&pool, 2).await;
    assert!(matches!(
        repository
            .operation(&foreign.corpus, f.request.request_id)
            .await,
        Err(MediaError::NotFound(_))
    ));
    assert!(
        runtime
            .run_events(
                IntelligenceRunEventsRequest {
                    run_id,
                    after_sequence: None,
                    limit: 20
                },
                Some(foreign.owner)
            )
            .await
            .unwrap()
            .events
            .is_empty()
    );

    let mut legacy = serde_json::to_value(&operation).unwrap();
    legacy.as_object_mut().unwrap().remove("progress");
    assert!(
        serde_json::from_value::<DiscoveryOperation>(legacy.clone())
            .unwrap()
            .progress
            .is_none()
    );
    legacy["progress"] = json!({"sequence":0,"snapshot":{"schema_version":2,"future_stage":"unknown"}});
    assert!(
        serde_json::from_value::<DiscoveryOperation>(legacy)
            .unwrap()
            .progress
            .is_none(),
        "unknown progress must not hide result readback"
    );
    sqlx::query("UPDATE intelligence_run_events SET payload=jsonb_set(payload,'{discovery_progress_v1,request_id}',to_jsonb($2::text)) WHERE run_id=$1 AND sequence=$3")
        .bind(run_id).bind(Uuid::new_v4().to_string()).bind(terminal.sequence).execute(&pool).await.unwrap();
    assert!(
        repository
            .operation(&f.corpus, f.request.request_id)
            .await
            .unwrap()
            .progress
            .is_none(),
        "a foreign request snapshot is unreported"
    );
    sqlx::query("UPDATE intelligence_run_events SET payload=payload-'discovery_progress_v1' WHERE run_id=$1").bind(run_id).execute(&pool).await.unwrap();
    assert!(
        repository
            .operation(&f.corpus, f.request.request_id)
            .await
            .unwrap()
            .progress
            .is_none(),
        "legacy events are never promoted from text"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn cancellation_failure_and_restart_stop_interpolation_without_fake_stages(
    pool: PgPool,
) {
    let f = fixture(&pool, 4).await;
    let provider = ScriptedProvider::new(vec![Step::Pending]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let run = prepare(&f, &runtime).await;
    let run_id = run.run_id;
    let executing = runtime.clone();
    let task =
        tokio::spawn(async move { executing.execute_discovery(run).await });
    provider.dispatched.notified().await;
    let running = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap()
        .progress
        .unwrap();
    assert_eq!(running.snapshot.state, DiscoveryProgressState::Running);
    assert_eq!(running.snapshot.stages.len(), 1);
    assert!(
        running.snapshot.stages[0]
            .active
            .iter()
            .any(|a| a.waiting_for_provider)
    );
    // Simulate reconnect to an old provider-start observation. Readback carries
    // current server time without rewriting the stored measured duration.
    sqlx::query("UPDATE intelligence_run_events SET payload=jsonb_set(payload,'{discovery_progress_v1,observed_at_epoch_ms}',to_jsonb($2::bigint)) WHERE run_id=$1 AND sequence=$3")
        .bind(run_id).bind(running.snapshot.observed_at_epoch_ms - 120_000).bind(running.sequence).execute(&pool).await.unwrap();
    let old_observation = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap()
        .progress
        .unwrap();
    assert_eq!(old_observation.sequence, running.sequence);
    assert_eq!(
        old_observation.snapshot.elapsed_ms,
        running.snapshot.elapsed_ms
    );
    assert_eq!(
        old_observation.snapshot.state,
        DiscoveryProgressState::Running
    );
    assert!(
        old_observation.server_observed_at_epoch_ms.unwrap()
            - old_observation.snapshot.observed_at_epoch_ms
            >= 120_000
    );
    runtime
        .cancel_run(
            run_id,
            Some(f.owner),
            IntelligenceRunCancelRequest::default(),
        )
        .await
        .unwrap();
    assert!(task.await.unwrap().is_err());
    let cancelled = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap()
        .progress
        .unwrap();
    assert_eq!(cancelled.snapshot.state, DiscoveryProgressState::Cancelled);
    assert!(cancelled.snapshot.cancel_requested_at_epoch_ms.is_some());
    assert_eq!(cancelled.snapshot.stages.len(), 1);
    assert!(cancelled.snapshot.stages[0].active.is_empty());
    assert!(cancelled.snapshot.stages[0].cancelled_activities > 0);

    let mut f = f;
    f.request.request_id = Uuid::new_v4();
    let failed = manager(
        &pool,
        ScriptedProvider::new(vec![Step::Unavailable]),
        Duration::from_secs(120),
    );
    let run = prepare(&f, &failed).await;
    assert!(failed.execute_discovery(run).await.is_err());
    let progress = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap()
        .progress
        .unwrap();
    assert_eq!(progress.snapshot.state, DiscoveryProgressState::Failed);
    assert!(progress.snapshot.stages[0].failed_activities > 0);

    f.request.request_id = Uuid::new_v4();
    let idle_provider = ScriptedProvider::new(vec![]);
    let idle = manager(&pool, idle_provider.clone(), Duration::from_secs(120));
    let prepared = prepare(&f, &idle).await;
    let restarted =
        manager(&pool, idle_provider.clone(), Duration::from_secs(120));
    assert_eq!(
        restarted.recover_stale_runs().await.unwrap(),
        vec![prepared.run_id]
    );
    f.repository.recover_stale().await.unwrap();
    // The restart marker is on the run row, independently of its failed event.
    sqlx::query("DELETE FROM intelligence_run_events WHERE run_id=$1 AND event_kind='failed'").bind(prepared.run_id).execute(&pool).await.unwrap();
    let interrupted = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap()
        .progress
        .unwrap();
    assert_eq!(
        interrupted.snapshot.state,
        DiscoveryProgressState::Interrupted
    );
    assert!(!interrupted.snapshot.timing_complete);
    assert!(interrupted.snapshot.started_at_epoch_ms.is_none());
    assert!(interrupted.snapshot.stages.is_empty());
    assert!(idle_provider.typed_calls.lock().unwrap().is_empty());
    idle.abandon_discovery(prepared).await.unwrap();
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn exact_plan_and_continue_report_reuse_instead_of_planning(
    pool: PgPool,
) {
    let f = fixture(&pool, 5).await;
    let provider = ScriptedProvider::new(vec![
        Step::Plan,
        Step::PickAll,
        Step::PickAll,
        Step::PickAll,
    ]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let parent = runtime
        .execute_discovery(prepare(&f, &runtime).await)
        .await
        .unwrap();
    let operation = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    let plan = parent.query_plan.as_ref().unwrap();
    let preview_request = DiscoveryPlanEditPreviewRequest {
        schema_version: 1,
        base_proposal_id: parent.id,
        base_revision: operation.proposal_revision.clone().unwrap(),
        expected_authority: operation.authority.clone(),
        reviewed_media_ids: parent.choices.iter().map(|c| c.media_id).collect(),
        scope: DiscoveryRefinementScope::Remaining,
        keep_media_ids: vec![],
        exclude_media_ids: vec![],
        draft: DiscoveryPlanEditDraft {
            filters: operation.rule.filters.clone(),
            logic: plan.logic.clone().unwrap(),
            semantic_criteria: plan.semantic_criteria.clone(),
            assumptions: plan.assumptions.clone(),
        },
    };
    let preview = f
        .repository
        .preview_plan_edit(&f.corpus, &preview_request)
        .await
        .unwrap();
    let command = DiscoveryPlanEditCommitRequest {
        schema_version: 1,
        request_id: Uuid::new_v4(),
        preview_request,
        preview_revision: preview.preview_revision.unwrap(),
    };
    let accepted = f
        .repository
        .prepare_plan_edit_commit(&f.corpus, command.clone())
        .await
        .unwrap();
    let expected_plan = accepted.preview.canonical_plan.clone();
    let run = runtime
        .prepare_discovery_plan_edit(
            f.corpus.clone(),
            accepted,
            f.repository.clone(),
            f.access.clone(),
            None,
        )
        .await
        .unwrap();
    let child = runtime.execute_discovery(run).await.unwrap();
    assert_eq!(
        serde_json::to_value(&child.query_plan).unwrap(),
        serde_json::to_value(Some(&expected_plan)).unwrap()
    );
    let exact = f
        .repository
        .operation(&f.corpus, command.request_id)
        .await
        .unwrap();
    let snapshot = exact.progress.unwrap().snapshot;
    assert_eq!(snapshot.execution, DiscoveryProgressExecution::ExactPlan);
    let interpretation = snapshot
        .stages
        .iter()
        .find(|s| s.stage == DiscoveryProgressStage::Interpretation)
        .unwrap();
    assert_eq!(
        interpretation.visits, 1,
        "exact plan validation has no planner request"
    );
    let refinement = DiscoveryRefinementRequest {
        continue_evaluation: true,
        request_id: Uuid::new_v4(),
        base_proposal_id: child.id,
        base_revision: exact.proposal_revision.unwrap(),
        reviewed_media_ids: None,
        scope: DiscoveryRefinementScope::Remaining,
        steering: DiscoverySteering {
            target: DiscoveryRefinementTarget::Results,
            instruction: String::new(),
        },
        keep_media_ids: vec![],
        exclude_media_ids: vec![],
    };
    let (request, context) = f
        .repository
        .prepare_refinement_request(&f.corpus, refinement.clone())
        .await
        .unwrap();
    let run = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            request,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(context),
        )
        .await
        .unwrap();
    runtime.execute_discovery(run).await.unwrap();
    let continued = f
        .repository
        .operation(&f.corpus, refinement.request_id)
        .await
        .unwrap()
        .progress
        .unwrap()
        .snapshot;
    assert_eq!(continued.execution, DiscoveryProgressExecution::Continued);
    assert_eq!(
        continued
            .stages
            .iter()
            .find(|s| s.stage == DiscoveryProgressStage::Interpretation)
            .unwrap()
            .visits,
        1
    );
    let planning_calls = provider.typed_calls.lock().unwrap().iter().filter(|call| call.stage == ferrex_core::infra::intelligence::DiscoveryGenerationStage::Planning).count();
    assert_eq!(planning_calls, 1, "only the original Start planned");
    *provider.steps.lock().unwrap() =
        VecDeque::from([Step::Plan, Step::PickAll]);
    let refine = DiscoveryRefinementRequest {
        continue_evaluation: false,
        request_id: Uuid::new_v4(),
        steering: DiscoverySteering {
            target: DiscoveryRefinementTarget::Results,
            instruction: "Keep the same dramatic appeal".into(),
        },
        ..refinement
    };
    let (request, context) = f
        .repository
        .prepare_refinement_request(&f.corpus, refine.clone())
        .await
        .unwrap();
    let run = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            request,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(context),
        )
        .await
        .unwrap();
    runtime.execute_discovery(run).await.unwrap();
    let refined = f
        .repository
        .operation(&f.corpus, refine.request_id)
        .await
        .unwrap()
        .progress
        .unwrap()
        .snapshot;
    assert_eq!(refined.execution, DiscoveryProgressExecution::Planned);
    assert!(
        refined
            .stages
            .iter()
            .find(|s| s.stage == DiscoveryProgressStage::Interpretation)
            .unwrap()
            .visits
            > 1
    );
}
