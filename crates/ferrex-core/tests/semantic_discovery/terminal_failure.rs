//! Durable typed failures are atomic, preserve terminal attempts and respect authority.
use super::*;
use ferrex_core::error::MediaError;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn typed_failure_survives_readback_without_provider_text_and_preserves_first_terminal_attempt(
    pool: PgPool,
) {
    let f = fixture(&pool, 4).await;
    let provider = ScriptedProvider::new(vec![]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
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
    let mut failure = DiscoveryFailure::new(
        DiscoveryFailureKind::OutputLimit,
        DiscoveryFailureStage::Planning,
        true,
        DiscoveryFailureDetails {
            max_output_tokens: Some(4096),
            attempts: Some(2),
            prompt_tokens: Some(1500),
            completion_tokens: Some(5020),
            validation_repairs: Some(2),
            model_dispatches: Some(8),
            ..Default::default()
        },
    )
    .with_reason(DiscoveryFailureReason::ContextBound);
    failure.message =
        "https://secret-provider/path?key=private raw partial body".into();
    f.repository
        .finish_with_failure(run.proposal_id, None, Some(&failure), false)
        .await
        .unwrap();
    let fresh_repository = SemanticDiscoveryRepository::new(pool.clone());
    let record = fresh_repository
        .read(&f.corpus, run.proposal_id)
        .await
        .unwrap();
    let safe = record.failure.unwrap();
    assert_eq!(safe.kind, DiscoveryFailureKind::OutputLimit);
    assert_eq!(safe.stage, DiscoveryFailureStage::Planning);
    assert!(safe.retryable);
    assert_eq!(safe.details.completion_tokens, Some(5020));
    assert_eq!(safe.details.max_output_tokens, Some(4096));
    assert_eq!(safe.details.attempts, Some(2));
    assert_eq!(safe.reason, Some(DiscoveryFailureReason::ContextBound));
    assert_eq!(safe.details.validation_repairs, Some(2));
    assert_eq!(safe.details.model_dispatches, Some(8));
    assert_eq!(record.error.as_deref(), Some(safe.message.as_str()));
    let row: (String, String, Value) = sqlx::query_as("SELECT d.status,r.status,r.metadata FROM semantic_discovery_runs d JOIN intelligence_runs r ON r.id=d.run_id WHERE d.id=$1").bind(run.proposal_id).fetch_one(&pool).await.unwrap();
    assert_eq!(row.0, "failed");
    assert_eq!(row.1, "failed");
    assert!(!row.2.to_string().contains("private"));
    let before = row.2;
    fresh_repository
        .finish_with_failure(
            run.proposal_id,
            None,
            Some(&DiscoveryFailure::new(
                DiscoveryFailureKind::Internal,
                DiscoveryFailureStage::Execution,
                false,
                Default::default(),
            )),
            false,
        )
        .await
        .unwrap();
    let after: Value = sqlx::query_scalar(
        "SELECT metadata FROM intelligence_runs WHERE id=$1",
    )
    .bind(run.run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(before, after);
    let foreign = fixture(&pool, 2).await;
    assert!(matches!(
        fresh_repository
            .read(&foreign.corpus, run.proposal_id)
            .await,
        Err(MediaError::NotFound(_))
    ));
    let revoked = f
        .access
        .update_policy(
            f.owner,
            f.owner,
            ferrex_core::api::types::content_access::UpdateContentAccessRequest {
                expected_revision: f.corpus.policy_revision(),
                all_libraries: false,
                library_ids: vec![],
            },
        )
        .await
        .unwrap();
    assert_eq!(revoked.revision, f.corpus.policy_revision() + 1);
    assert!(revoked.library_ids.is_empty());
    let current = f.access.resolve_corpus(f.owner).await.unwrap();
    assert_eq!(current.policy_revision(), revoked.revision);
    assert!(current.library_ids().is_empty());
    assert!(matches!(
        fresh_repository.read(&current, run.proposal_id).await,
        Err(MediaError::Conflict(_))
    ));
    assert!(provider.calls.lock().unwrap().is_empty());
    assert!(provider.typed_calls.lock().unwrap().is_empty());
    let run_id = run.run_id;
    runtime.abandon_discovery(run).await.unwrap();
    let audit_status: String =
        sqlx::query_scalar("SELECT status FROM intelligence_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(audit_status, "failed");
    let final_metadata: Value = sqlx::query_scalar(
        "SELECT metadata FROM intelligence_runs WHERE id=$1",
    )
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(before, final_metadata);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn terminal_status_and_failure_metadata_roll_back_together_on_storage_failure(
    pool: PgPool,
) {
    let f = fixture(&pool, 4).await;
    let provider = ScriptedProvider::new(vec![]);
    let runtime = manager(&pool, provider, Duration::from_secs(120));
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
    sqlx::query("CREATE FUNCTION reject_failure_metadata() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture rejects terminal metadata'; END $$").execute(&pool).await.unwrap();
    sqlx::query("CREATE TRIGGER reject_failure_metadata BEFORE UPDATE OF metadata ON intelligence_runs FOR EACH ROW EXECUTE FUNCTION reject_failure_metadata()").execute(&pool).await.unwrap();
    let failure = DiscoveryFailure::new(
        DiscoveryFailureKind::OutputLimit,
        DiscoveryFailureStage::Selection,
        true,
        Default::default(),
    );
    assert!(
        f.repository
            .finish_with_failure(run.proposal_id, None, Some(&failure), false)
            .await
            .is_err()
    );
    let state: (String, Option<String>) = sqlx::query_as(
        "SELECT status,error FROM semantic_discovery_runs WHERE id=$1",
    )
    .bind(run.proposal_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state.0, "queued");
    assert!(state.1.is_none());
    let metadata: Value = sqlx::query_scalar(
        "SELECT metadata FROM intelligence_runs WHERE id=$1",
    )
    .bind(run.run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(metadata.get("discovery_failure").is_none());
    sqlx::query("DROP TRIGGER reject_failure_metadata ON intelligence_runs")
        .execute(&pool)
        .await
        .unwrap();
    f.repository
        .finish_with_failure(run.proposal_id, None, Some(&failure), false)
        .await
        .unwrap();
    assert_eq!(
        f.repository
            .read(&f.corpus, run.proposal_id)
            .await
            .unwrap()
            .failure
            .unwrap()
            .stage,
        DiscoveryFailureStage::Selection
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn manager_does_not_publish_terminal_audit_or_event_after_atomic_storage_failure(
    pool: PgPool,
) {
    let f = fixture(&pool, 4).await;
    let provider = ScriptedProvider::new(vec![]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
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
    let run_id = run.run_id;
    let proposal_id = run.proposal_id;
    runtime
        .cancel_run(
            run_id,
            Some(f.owner),
            IntelligenceRunCancelRequest { reason: None },
        )
        .await
        .unwrap();
    sqlx::query("CREATE FUNCTION reject_failure_metadata() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture rejects terminal metadata'; END $$").execute(&pool).await.unwrap();
    sqlx::query("CREATE TRIGGER reject_failure_metadata BEFORE UPDATE OF metadata ON intelligence_runs FOR EACH ROW EXECUTE FUNCTION reject_failure_metadata()").execute(&pool).await.unwrap();
    assert!(runtime.execute_discovery(run).await.is_err());
    let state: (String, String, Option<String>, Value) = sqlx::query_as("SELECT d.status,r.status,d.error,r.metadata FROM semantic_discovery_runs d JOIN intelligence_runs r ON r.id=d.run_id WHERE d.id=$1").bind(proposal_id).fetch_one(&pool).await.unwrap();
    assert_eq!(state.0, "queued");
    assert_eq!(state.1, "queued");
    assert!(state.2.is_none());
    assert!(state.3.get("discovery_failure").is_none());
    let terminal_events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM intelligence_run_events WHERE run_id=$1 AND event_kind IN ('completed','failed','cancelled')").bind(run_id).fetch_one(&pool).await.unwrap();
    assert_eq!(terminal_events, 0);
    assert!(provider.calls.lock().unwrap().is_empty());
    assert!(provider.typed_calls.lock().unwrap().is_empty());
}
