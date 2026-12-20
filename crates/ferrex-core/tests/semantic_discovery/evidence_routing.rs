//! Versioned progressive execution and shared evidence recovery, no hosted calls.
use super::*;
use ferrex_core::database::repositories::semantic_discovery::DiscoveryProgress;

async fn continue_from(
    f: &Fixture,
    parent: &DiscoveryProposal,
    provider: Arc<ScriptedProvider>,
    pool: &PgPool,
) -> DiscoveryProposal {
    let operation = f
        .repository
        .operation_for_proposal(&f.corpus, parent.id)
        .await
        .unwrap();
    let (effective, context) = f
        .repository
        .prepare_refinement_request(
            &f.corpus,
            DiscoveryRefinementRequest {
                request_id: Uuid::new_v4(),
                continue_evaluation: true,
                base_proposal_id: parent.id,
                base_revision: operation.proposal_revision.unwrap(),
                scope: DiscoveryRefinementScope::Remaining,
                steering: DiscoverySteering {
                    target: DiscoveryRefinementTarget::Results,
                    instruction: String::new(),
                },
                keep_media_ids: vec![],
                exclude_media_ids: vec![],
                reviewed_media_ids: None,
            },
        )
        .await
        .unwrap();
    let runtime = manager(pool, provider, Duration::from_secs(120));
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
    runtime.execute_discovery(run).await.unwrap()
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn progressive_96_continue_and_fork_reuse_root_evidence_without_new_allowance(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 220).await;
    f.request.pinned_media_ids.clear();
    f.request.filters.exclude_media_ids.clear();
    f.request.reference_media_ids.clear();
    f.request.prompt = "Character-focused dramas".into();
    f.request.target_count = 8;
    f.request.pipeline.max_evaluated_candidates = 192;
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::PickAll]);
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
    let first = runtime.execute_discovery(run).await.unwrap();
    assert_eq!(first.query_plan.as_ref().unwrap().version, 4);
    assert_eq!(first.selection_contract_version, Some(5));
    assert_eq!(first.evaluation.as_ref().unwrap().version, 2);
    assert_eq!(first.coverage.scanned_works, 220);
    assert!(
        f.repository
            .read_progress(first.id)
            .await
            .unwrap()
            .retrieval_complete
    );
    assert_eq!(first.evaluation.as_ref().unwrap().classified_count, 96);
    assert_eq!(first.evaluation.as_ref().unwrap().evaluated_count, 96);
    assert!(!first.evaluation.as_ref().unwrap().complete);
    assert_eq!(
        provider
            .researches
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    let frozen = serde_json::to_vec(&first).unwrap();
    let next_provider = ScriptedProvider::new(vec![Step::PickAll]);
    let second = continue_from(&f, &first, next_provider.clone(), &pool).await;
    assert_eq!(
        second.coverage.scanned_works, 220,
        "Continue must not rescan a complete frozen corpus"
    );
    assert_eq!(second.evaluation.as_ref().unwrap().classified_count, 192);
    assert_eq!(
        next_provider
            .classifications
            .load(std::sync::atomic::Ordering::Relaxed),
        96
    );
    // A second Continue from the same reviewed parent sees sibling completed
    // evidence, but cannot reset this plan's explicit 192-candidate allowance.
    let fork_provider = ScriptedProvider::new(vec![Step::PickAll]);
    let fork = continue_from(&f, &first, fork_provider.clone(), &pool).await;
    assert_eq!(fork.evaluation.as_ref().unwrap().classified_count, 192);
    assert_eq!(
        fork_provider
            .classifications
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert_eq!(
        serde_json::to_vec(
            &f.repository
                .operation_for_proposal(&f.corpus, first.id)
                .await
                .unwrap()
                .record
                .proposal
                .unwrap()
        )
        .unwrap(),
        frozen
    );
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn durable_claims_preserve_unknown_and_empty_shared_results(
    pool: PgPool,
) {
    let f = fixture(&pool, 5).await;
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
    let id = f.request.pinned_media_ids[0];
    let frozen =
        DiscoveryProgress::freeze(vec![(id, "catalog".into(), 10)], "plan")
            .unwrap();
    f.repository
        .initialize_progress(run.proposal_id, None, "plan", &frozen)
        .await
        .unwrap();
    assert_eq!(
        f.repository
            .admit_progress(run.proposal_id, None, 32, &[], &[id])
            .await
            .unwrap(),
        vec![id]
    );
    f.repository
        .allocate_research(run.proposal_id, &[(id, "quality".into())], false)
        .await
        .unwrap();
    assert!(
        f.repository
            .claim_progress_stage(run.proposal_id, id, "initial", true)
            .await
            .unwrap()
    );
    assert!(
        !f.repository
            .claim_progress_stage(run.proposal_id, id, "initial", true)
            .await
            .unwrap()
    );
    assert!(
        f.repository
            .claim_progress_stage(run.proposal_id, id, "initial", false)
            .await
            .unwrap()
    );
    assert!(
        !f.repository
            .claim_progress_stage(run.proposal_id, id, "initial", false)
            .await
            .unwrap()
    );
    assert!(
        f.repository
            .claim_progress_stage(run.proposal_id, id, "new-source", false)
            .await
            .unwrap()
    );
    assert!(
        !f.repository
            .claim_progress_stage(run.proposal_id, id, "third-source", false)
            .await
            .unwrap()
    );
    assert!(
        f.repository
            .shared_sources(run.proposal_id, "shared", true)
            .await
            .unwrap()
            .0
    );
    assert!(
        !f.repository
            .shared_sources(run.proposal_id, "shared", true)
            .await
            .unwrap()
            .0
    );
    f.repository
        .finish_shared_sources(run.proposal_id, "shared", Some(&[]))
        .await
        .unwrap();
    let result = f
        .repository
        .shared_sources(run.proposal_id, "shared", true)
        .await
        .unwrap();
    assert!(!result.0);
    assert!(result.2);
    assert_eq!(result.1.unwrap().len(), 0);
    assert!(
        f.repository
            .shared_sources(run.proposal_id, "abandoned", true)
            .await
            .unwrap()
            .0
    );
    sqlx::query(
        "UPDATE semantic_discovery_runs SET status='cancelled' WHERE id=$1",
    )
    .bind(run.proposal_id)
    .execute(&pool)
    .await
    .unwrap();
    let result = f
        .repository
        .shared_sources(run.proposal_id, "abandoned", false)
        .await
        .unwrap();
    assert!(result.2);
    assert!(result.1.is_none()); // no wait for a dead owner, no redispatch
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn retrieval_cursor_recovery_reranks_pending_and_preserves_claimed_history(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 300).await;
    f.request.pinned_media_ids.clear();
    f.request.filters.exclude_media_ids.clear();
    f.request.reference_media_ids.clear();
    f.request.prompt = "Character-focused dramas".into();
    f.request.target_count = 8;
    f.request.pipeline.max_evaluated_candidates = 96;
    // Stop before publishing any choices. Otherwise Continue must retain
    // picks from the very window we simulate having never read.
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::PickNone]);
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
    let first = runtime.execute_discovery(run).await.unwrap();
    let full = f.repository.read_progress(first.id).await.unwrap();
    let window = f
        .repository
        .corpus_window(&f.corpus, &f.request.library_ids, None, false)
        .await
        .unwrap();
    assert_eq!(window.len(), 256);
    let ids: Vec<_> = window
        .iter()
        .map(|i| i.evidence.metadata.media_id)
        .collect();
    // Recreate a durable interruption immediately after the first committed
    // retrieval window. No test-only production knobs or wall-clock races.
    let mut interrupted = full.clone();
    interrupted.queue.retain(|e| ids.contains(&e.id));
    interrupted.retrieved_ids = ids;
    interrupted.retrieval_after = window.last().map(|i| i.key.clone());
    interrupted.retrieval_complete = false;
    interrupted.scanned_works = 256;
    interrupted.eligible_works = 256;
    let prefix: Vec<_> = interrupted
        .queue
        .iter()
        .filter(|e| e.operation.is_some())
        .map(|e| e.id)
        .collect();
    sqlx::query("UPDATE ferrex.semantic_discovery_progress SET state=$2 WHERE proposal_id=$1")
        .bind(first.id).bind(serde_json::to_value(&interrupted).unwrap()).execute(&pool).await.unwrap();
    let second = continue_from(
        &f,
        &first,
        ScriptedProvider::new(vec![Step::PickAll]),
        &pool,
    )
    .await;
    let recovered = f.repository.read_progress(second.id).await.unwrap();
    assert!(recovered.retrieval_complete);
    assert_eq!(recovered.scanned_works, 300);
    assert_eq!(recovered.queue.len(), 300);
    assert_eq!(
        recovered
            .queue
            .iter()
            .take(prefix.len())
            .map(|e| e.id)
            .collect::<Vec<_>>(),
        prefix
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn rolling_workers_replenish_before_first_candidate_finishes(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 8).await;
    f.request.pinned_media_ids.clear();
    f.request.filters.exclude_media_ids.clear();
    f.request.reference_media_ids.clear();
    f.request.prompt = "Character-focused dramas".into();
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::PickAll]);
    provider
        .rolling_probe
        .store(true, std::sync::atomic::Ordering::SeqCst);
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
    let proposal = runtime.execute_discovery(run).await.unwrap();
    assert_eq!(proposal.evaluation.unwrap().classified_count, 8);
    assert_eq!(
        provider
            .classifications
            .load(std::sync::atomic::Ordering::SeqCst),
        8
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn negative_needs_no_search_and_empty_unknown_is_not_retried_on_continue(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 8).await;
    f.request.pinned_media_ids.clear();
    f.request.filters.exclude_media_ids.clear();
    f.request.reference_media_ids.clear();
    f.request.prompt = "Character-focused dramas".into();
    f.request.pipeline.max_evaluated_candidates = 8;
    f.request.target_count = 8;
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::PickNone]);
    let ids = f
        .repository
        .corpus_window(&f.corpus, &f.request.library_ids, None, false)
        .await
        .unwrap();
    for (index, item) in ids.iter().enumerate() {
        if index >= 4 {
            provider
                .research_actions
                .lock()
                .unwrap()
                .insert(item.evidence.metadata.media_id, "high_value");
        }
        provider.classification_overrides.lock().unwrap().insert(
            item.evidence.metadata.media_id,
            typed_scripted_provider::ScriptedJudgment {
                aggregate_match: 0.1,
                aggregate_sufficient: index < 4,
                criterion_match: 0.1,
                criterion_sufficiency: if index < 4 { 0.9 } else { 0.1 },
            },
        );
    }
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
    let proposal = runtime.execute_discovery(run).await.unwrap();
    assert!(proposal.choices.is_empty());
    assert_eq!(
        provider
            .classifications
            .load(std::sync::atomic::Ordering::SeqCst),
        8,
        "empty search must not trigger reassessment"
    );
    assert_eq!(
        provider
            .researches
            .load(std::sync::atomic::Ordering::SeqCst),
        4,
        "only the four explicit model-requested lookups dispatch; sufficiency is not a server trigger"
    );
    let next = ScriptedProvider::new(vec![Step::PickNone]);
    let continued = continue_from(&f, &proposal, next.clone(), &pool).await;
    assert!(continued.choices.is_empty());
    assert_eq!(
        next.classifications
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    assert_eq!(
        next.researches.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "Continue cannot reset terminal empty/Unknown allowance"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn concurrent_provider_receipts_have_unique_contiguous_durable_sequences(
    pool: PgPool,
) {
    use ferrex_core::api::types::intelligence::IntelligenceRunEventKind;
    use ferrex_core::database::repository_ports::intelligence::{
        IntelligenceRepository, IntelligenceRunEventCreate,
    };
    let f = fixture(&pool, 2).await;
    let runtime = manager(
        &pool,
        ScriptedProvider::new(vec![]),
        Duration::from_secs(120),
    );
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
    let repository = PostgresIntelligenceRepository::new(pool.clone());
    let futures = (0..32).map(|index| {
        repository.append_run_event(IntelligenceRunEventCreate {
            event_id: None,
            run_id: run.run_id,
            sequence: None,
            event_kind: IntelligenceRunEventKind::StatusChanged,
            status: None,
            tool_call_id: None,
            artifact_id: None,
            message: Some("Concurrent fixture provider receipt".into()),
            payload: json!({"fixture_receipt":index}),
            error: None,
        })
    });
    let mut sequences: Vec<_> = futures::future::join_all(futures).await.into_iter().map(|r|r.expect("concurrent receipt must not lose a stage to a sequence collision").sequence).collect();
    sequences.sort();
    assert!(sequences.windows(2).all(|pair| pair[1] == pair[0] + 1));
    let stored:i64 = sqlx::query_scalar("SELECT COUNT(*) FROM intelligence_run_events WHERE run_id=$1 AND payload ? 'fixture_receipt'").bind(run.run_id).fetch_one(&pool).await.unwrap();
    assert_eq!(stored, 32);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn invalid_local_research_construction_never_claims_or_dispatches_broad_window(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 40).await;
    f.request.pinned_media_ids.clear();
    f.request.reference_media_ids.clear();
    f.request.filters.exclude_media_ids.clear();
    f.request.prompt = "Character-focused dramatic performances".into();
    f.request.target_count = 6;
    let provider = ScriptedProvider::new(vec![
        Step::OversizedResearchPlan,
        // The model elects not to select any of the complete broad window.
        Step::PickNone,
        Step::PickNone,
        Step::PickNone,
        Step::PickNone,
        Step::PickNone,
        Step::PickNone,
    ]);
    for row in f
        .repository
        .corpus_window(&f.corpus, &f.request.library_ids, None, false)
        .await
        .unwrap()
    {
        provider
            .research_actions
            .lock()
            .unwrap()
            .insert(row.evidence.metadata.media_id, "high_value");
    }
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
    let proposal = runtime.execute_discovery(run).await.unwrap();
    assert_eq!(proposal.evaluation.as_ref().unwrap().evaluated_count, 40);
    assert_eq!(
        provider
            .researches
            .load(std::sync::atomic::Ordering::Relaxed),
        0,
        "local invalid construction must never reach a provider"
    );
    let progress = f.repository.read_progress(proposal.id).await.unwrap();
    assert_eq!(
        progress
            .queue
            .iter()
            .filter(|e| e.operation.is_some())
            .count(),
        40
    );
    assert!(
        progress.queue.iter().all(|e| !e.search_attempted),
        "construction must precede every durable search claim"
    );
    assert!(
        proposal.choices.is_empty(),
        "the scripted model chose no results; invalid research does not invent support"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn provider_context_partial_preserves_supported_rows_and_never_retries_rejected_identity(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 2).await;
    f.request.pinned_media_ids.clear();
    f.request.reference_media_ids.clear();
    f.request.filters.exclude_media_ids.clear();
    f.request.target_count = 2;
    f.request.prompt = "Character-focused dramas".into();
    sqlx::query("UPDATE movie_metadata SET overview=repeat('Complete dramatic catalog context. ',4000)").execute(&pool).await.unwrap();
    let rows = f
        .repository
        .corpus_window(&f.corpus, &f.request.library_ids, None, false)
        .await
        .unwrap();
    let rejected = rows[0].evidence.metadata.media_id;
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::PickAll]);
    provider
        .classification_context_rejections
        .lock()
        .unwrap()
        .insert(rejected);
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
    let proposal = runtime.execute_discovery(run).await.unwrap();
    assert_eq!(
        proposal.choices.len(),
        2,
        "the selector can recommend despite missing classifier advice"
    );
    assert!(
        proposal
            .choices
            .iter()
            .any(|choice| choice.media_id != rejected),
        "valid work remains present alongside the partial failure"
    );
    assert_eq!(provider.classification_state_bytes.lock().unwrap().len(), 2);
    assert!(
        provider
            .classification_state_bytes
            .lock()
            .unwrap()
            .iter()
            .all(|size| *size > 20 * 1024),
        "runtime sends complete packets formerly skipped locally"
    );
    let evaluation = proposal.evaluation.as_ref().unwrap();
    assert!(!evaluation.complete);
    let reason = evaluation.partial_reason.as_deref().unwrap();
    assert!(
        reason.contains("Classifier Jev")
            && reason.contains("context_limit")
            && reason.contains("413")
    );
    assert!(!reason.contains("AUTH_SECRET"));
    let rejected_row = f
        .repository
        .evaluated_for_ids(proposal.id, &[rejected])
        .await
        .unwrap();
    assert!(rejected_row[0].uncertain && rejected_row[0].judgment.is_none());
    let progress = f.repository.read_progress(proposal.id).await.unwrap();
    assert_eq!(
        progress
            .queue
            .iter()
            .find(|entry| entry.id == rejected)
            .unwrap()
            .outcome
            .as_deref(),
        Some("provider_context_rejected")
    );
    let next = ScriptedProvider::new(vec![Step::PickAll]);
    let continued = continue_from(&f, &proposal, next.clone(), &pool).await;
    assert!(
        continued
            .choices
            .iter()
            .any(|choice| choice.media_id == proposal.choices[0].media_id)
    );
    assert!(next.classification_identities.lock().unwrap().is_empty());
    assert_eq!(
        provider
            .classification_identities
            .lock()
            .unwrap()
            .iter()
            .filter(|id| **id == rejected)
            .count(),
        1
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn historical_v1_supported_choice_survives_projection_upgrade_without_new_claim(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 3).await;
    f.request.pinned_media_ids.clear();
    f.request.reference_media_ids.clear();
    f.request.filters.exclude_media_ids.clear();
    f.request.target_count = 2;
    f.request.prompt = "Character-focused dramas".into();
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::PickAll]);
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
    let mut parent = runtime.execute_discovery(run).await.unwrap();
    // Construct a frozen pre-upgrade fixture: same evidence/criteria and durable
    // consumed claims, historical v1 judgments and matching evaluation digest.
    let ids = f
        .repository
        .read_progress(parent.id)
        .await
        .unwrap()
        .queue
        .into_iter()
        .map(|e| e.id)
        .collect::<Vec<_>>();
    sqlx::query("UPDATE semantic_discovery_evaluations SET finalized=false WHERE proposal_id=$1").bind(parent.id).execute(&pool).await.unwrap();
    for mut row in f
        .repository
        .evaluated_for_ids(parent.id, &ids)
        .await
        .unwrap()
    {
        row.judgment.as_mut().unwrap().rubric_revision =
            "ferrex_semantic_noul_v1".into();
        f.repository.store_evaluated(parent.id, &row).await.unwrap();
    }
    parent.evaluation = Some(
        f.repository
            .finalize_evaluation(
                parent.id,
                parent
                    .evaluation
                    .as_ref()
                    .unwrap()
                    .query_plan_revision
                    .clone(),
                true,
                None,
                &parent.choices,
            )
            .await
            .unwrap(),
    );
    sqlx::query("UPDATE semantic_discovery_runs SET proposal=$2 WHERE id=$1")
        .bind(parent.id)
        .bind(serde_json::to_value(&parent).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let original = serde_json::to_value(&parent).unwrap();
    let next = ScriptedProvider::new(vec![Step::PickNone]);
    let continued = continue_from(&f, &parent, next.clone(), &pool).await;
    assert_eq!(
        continued
            .choices
            .iter()
            .map(|c| c.media_id)
            .collect::<Vec<_>>(),
        parent
            .choices
            .iter()
            .map(|c| c.media_id)
            .collect::<Vec<_>>()
    );
    assert!(next.classification_identities.lock().unwrap().is_empty());
    let reread = f
        .repository
        .read(&f.corpus, parent.id)
        .await
        .unwrap()
        .proposal
        .unwrap();
    assert_eq!(
        serde_json::to_value(reread).unwrap(),
        original,
        "historical payload stays immutable"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn recall_policy_migration_preserves_legacy_bytes_and_admits_only_supported_progress(
    pool: PgPool,
) {
    let f = fixture(&pool, 2).await;
    let runtime = manager(
        &pool,
        ScriptedProvider::new(vec![]),
        Duration::from_secs(120),
    );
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
    // Recreate the previous constraint and a genuine v1 stored state, then apply
    // the actual forward migration. No provider or discovery execution occurs.
    sqlx::raw_sql("ALTER TABLE ferrex.semantic_discovery_progress DROP CONSTRAINT semantic_discovery_progress_state_check; ALTER TABLE ferrex.semantic_discovery_progress ADD CONSTRAINT semantic_discovery_progress_state_check CHECK(state->>'version'='1');").execute(&pool).await.unwrap();
    let current = DiscoveryProgress::freeze(vec![], "original-plan").unwrap();
    let mut legacy = serde_json::to_value(&current).unwrap();
    legacy["version"] = json!(1);
    legacy.as_object_mut().unwrap().remove("policy");
    legacy.as_object_mut().unwrap().remove("operation_policies");
    legacy
        .as_object_mut()
        .unwrap()
        .remove("research_allocations");
    sqlx::query("INSERT INTO ferrex.semantic_discovery_progress(proposal_id,root_id,plan_revision,state) VALUES($1,$1,'original-plan',$2)").bind(run.proposal_id).bind(&legacy).execute(&pool).await.unwrap();
    let before: String = sqlx::query_scalar("SELECT state::text FROM ferrex.semantic_discovery_progress WHERE proposal_id=$1").bind(run.proposal_id).fetch_one(&pool).await.unwrap();
    sqlx::raw_sql(include_str!(
        "../../migrations/031_discovery_recall_policy.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    let after: String = sqlx::query_scalar("SELECT state::text FROM ferrex.semantic_discovery_progress WHERE proposal_id=$1").bind(run.proposal_id).fetch_one(&pool).await.unwrap();
    assert_eq!(
        before, after,
        "migration must not rewrite historical JSONB bytes"
    );
    let state = serde_json::to_value(&current).unwrap();
    sqlx::query("UPDATE ferrex.semantic_discovery_progress SET state=$2 WHERE proposal_id=$1").bind(run.proposal_id).bind(&state).execute(&pool).await.unwrap();
    let loaded = f.repository.read_progress(run.proposal_id).await.unwrap();
    assert_eq!(loaded.version, 2);
    assert_eq!(loaded.policy, Some(DiscoveryEvaluationPolicy::default()));
    for invalid in [
        {
            let mut v = state.clone();
            v["version"] = json!(3);
            v
        },
        {
            let mut v = state.clone();
            v.as_object_mut().unwrap().remove("policy");
            v
        },
        {
            let mut v = state.clone();
            v["policy"]["version"] = json!(2);
            v
        },
        {
            let mut v = state.clone();
            v["policy"]["candidate_window"] = json!(0);
            v
        },
        {
            let mut v = state.clone();
            v["policy"]["research_requests_per_operation"] = json!(65);
            v
        },
        {
            let mut v = state.clone();
            v["research_allocations"] = Value::Null;
            v
        },
        {
            let mut v = state.clone();
            v.as_object_mut().unwrap().remove("operation_policies");
            v
        },
    ] {
        let error=sqlx::query("UPDATE ferrex.semantic_discovery_progress SET state=$2 WHERE proposal_id=$1").bind(run.proposal_id).bind(invalid).execute(&pool).await.unwrap_err();
        assert_eq!(
            error.as_database_error().and_then(|e| e.constraint()),
            Some("semantic_discovery_progress_state_check")
        );
    }
    let final_state: Value=sqlx::query_scalar("SELECT state FROM ferrex.semantic_discovery_progress WHERE proposal_id=$1").bind(run.proposal_id).fetch_one(&pool).await.unwrap();
    assert_eq!(final_state, state);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn model_research_priority_budget_and_changed_continue_policy_preserve_history(
    pool: PgPool,
) {
    use std::sync::atomic::Ordering::SeqCst;
    let mut f = fixture(&pool, 12).await;
    f.request.pinned_media_ids.clear();
    f.request.filters.exclude_media_ids.clear();
    f.request.reference_media_ids.clear();
    f.request.prompt = "Character-focused dramas".into();
    f.request.target_count = 8;
    f.request.pipeline.max_evaluated_candidates = 12;
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::PickNone]);
    let rows = f
        .repository
        .corpus_window(&f.corpus, &f.request.library_ids, None, false)
        .await
        .unwrap();
    let mut high = HashSet::new();
    for (index, row) in rows.iter().enumerate() {
        let id = row.evidence.metadata.media_id;
        let priority = if index % 3 == 2 {
            high.insert(id);
            "high_value"
        } else {
            "useful"
        };
        provider
            .research_actions
            .lock()
            .unwrap()
            .insert(id, priority);
    }
    assert_eq!(high.len(), 4);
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
    let first = runtime.execute_discovery(run).await.unwrap();
    assert_eq!(provider.classifications.load(SeqCst), 12);
    assert_eq!(provider.researches.load(SeqCst), 8);
    let first_state = f.repository.read_progress(first.id).await.unwrap();
    let expected: Vec<_> = [true, false]
        .into_iter()
        .flat_map(|priority| {
            let high = &high;
            first_state
                .queue
                .iter()
                .filter(move |entry| high.contains(&entry.id) == priority)
                .map(|entry| entry.id)
        })
        .take(8)
        .collect();
    let allocated: Vec<_> = first_state.research_allocations.as_ref().unwrap()
        [&first.id]
        .iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(
        allocated, expected,
        "high-value first, then stable queue order within each model priority"
    );
    assert_eq!(
        first_state
            .queue
            .iter()
            .filter(|entry| entry.search_attempted)
            .count(),
        8
    );
    assert_eq!(
        first_state
            .queue
            .iter()
            .filter(|entry| !entry.search_attempted)
            .count(),
        4
    );

    // A newly disabled server setting applies to the next operation, without
    // changing the original operation's policy or turning deferred work into attempts.
    let disabled = ScriptedProvider::new(vec![Step::PickNone]);
    disabled.research_limit.store(0, SeqCst);
    let second = continue_from(&f, &first, disabled.clone(), &pool).await;
    assert_eq!(disabled.researches.load(SeqCst), 0);
    assert_eq!(disabled.classifications.load(SeqCst), 0);
    let second_state = f.repository.read_progress(second.id).await.unwrap();
    assert_eq!(
        second_state
            .policy_for(first.id)
            .unwrap()
            .research_requests_per_operation,
        8
    );
    assert_eq!(
        second_state
            .policy_for(second.id)
            .unwrap()
            .research_requests_per_operation,
        0
    );
    assert_eq!(
        second_state
            .queue
            .iter()
            .filter(|entry| entry.search_attempted)
            .count(),
        8
    );
    assert_eq!(
        serde_json::to_value(
            &second_state.research_allocations.as_ref().unwrap()[&first.id]
        )
        .unwrap(),
        serde_json::to_value(
            &first_state.research_allocations.as_ref().unwrap()[&first.id]
        )
        .unwrap()
    );
    // Reinitializing the same operation cannot silently replace its snapshot.
    let mut changed = DiscoveryProgress::freeze(vec![], "ignored").unwrap();
    changed
        .policy
        .as_mut()
        .unwrap()
        .research_requests_per_operation = 64;
    let plan_hash = first
        .evaluation
        .as_ref()
        .unwrap()
        .query_plan_revision
        .clone();
    let resumed = f
        .repository
        .initialize_progress(second.id, Some(first.id), &plan_hash, &changed)
        .await
        .unwrap();
    assert_eq!(
        resumed
            .policy_for(second.id)
            .unwrap()
            .research_requests_per_operation,
        0
    );

    let enabled = ScriptedProvider::new(vec![Step::PickNone]);
    let third = continue_from(&f, &second, enabled.clone(), &pool).await;
    assert_eq!(
        enabled.researches.load(SeqCst),
        4,
        "only deferred identities get new searches; old empty receipts are reused"
    );
    assert_eq!(enabled.classifications.load(SeqCst), 0);
    let final_state = f.repository.read_progress(third.id).await.unwrap();
    assert_eq!(
        final_state
            .queue
            .iter()
            .filter(|entry| entry.search_attempted)
            .count(),
        12
    );
    let again = ScriptedProvider::new(vec![Step::PickNone]);
    continue_from(&f, &third, again.clone(), &pool).await;
    assert_eq!(again.researches.load(SeqCst), 0);
    assert_eq!(again.classifications.load(SeqCst), 0);
}
