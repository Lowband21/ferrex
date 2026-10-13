//! Real repository/runtime checks at the new acceptance and retry boundaries.
use super::*;
use ferrex_core::{
    application::{
        discovery_plan_edit::DiscoveryStoredRefinementContext,
        lab_selection::canonical_hash,
    },
    query::{discovery_logic::*, expression::compile_builder},
};

async fn parent(
    pool: &PgPool,
) -> (Fixture, Arc<ScriptedProvider>, DiscoveryOperation) {
    let mut f = fixture(pool, 5).await;
    f.request.target_count = 3;
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::PickAll]);
    let runtime = manager(pool, provider.clone(), Duration::from_secs(120));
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
    runtime.execute_discovery(run).await.unwrap();
    let operation = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    assert_eq!(operation.record.proposal.as_ref().unwrap().choices.len(), 3);
    (f, provider, operation)
}
fn edit(operation: &DiscoveryOperation) -> DiscoveryPlanEditPreviewRequest {
    let proposal = operation.record.proposal.as_ref().unwrap();
    let plan = proposal.query_plan.as_ref().unwrap();
    DiscoveryPlanEditPreviewRequest {
        schema_version: 1,
        base_proposal_id: proposal.id,
        base_revision: operation.proposal_revision.clone().unwrap(),
        expected_authority: operation.authority.clone(),
        reviewed_media_ids: proposal
            .choices
            .iter()
            .map(|c| c.media_id)
            .collect(),
        scope: DiscoveryRefinementScope::Remaining,
        keep_media_ids: vec![],
        exclude_media_ids: vec![],
        draft: DiscoveryPlanEditDraft {
            filters: operation.rule.filters.clone(),
            logic: plan.logic.clone().unwrap(),
            semantic_criteria: plan.semantic_criteria.clone(),
            assumptions: vec![DiscoveryAssumption {
                id: "review".into(),
                interpretation: "Reviewed advisory interpretation".into(),
            }],
        },
    }
}
async fn accepted(
    f: &Fixture,
    preview_request: DiscoveryPlanEditPreviewRequest,
) -> DiscoveryPlanEditAccepted {
    let preview = f
        .repository
        .preview_plan_edit(&f.corpus, &preview_request)
        .await
        .unwrap();
    let request = DiscoveryPlanEditCommitRequest {
        schema_version: 1,
        request_id: Uuid::new_v4(),
        preview_revision: preview.preview_revision.clone().unwrap(),
        preview_request,
    };
    f.repository
        .prepare_plan_edit_commit(&f.corpus, request)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn preview_preserves_branches_and_commit_executes_exact_plan_without_replanning(
    pool: PgPool,
) {
    let (f, provider, operation) = parent(&pool).await;
    let parent_hash = canonical_hash(&operation.record.proposal).unwrap();
    let calls = provider.typed_calls.lock().unwrap().len();
    let classifications = provider.classifications.load(Ordering::SeqCst);
    let reserved: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM semantic_discovery_runs WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut request = edit(&operation);
    request.draft.filters.min_year = Some(2000);
    request.keep_media_ids = vec![request.reviewed_media_ids[0]];
    request.scope = DiscoveryRefinementScope::Selection {
        media_ids: vec![request.reviewed_media_ids[2]],
    };
    request.draft.logic = DiscoveryPlanLogic {
        result_limit: None,
        deterministic_filters: vec![
            DiscoveryDeterministicFilter {
                id: "movies".into(),
                expression: compile_builder("eq('media_kind','movie')")
                    .unwrap(),
            },
            DiscoveryDeterministicFilter {
                id: "series".into(),
                expression: compile_builder("eq('media_kind','series')")
                    .unwrap(),
            },
        ],
        expression: DiscoveryPlanExpression::All {
            expressions: vec![
                DiscoveryPlanExpression::Any {
                    expressions: vec![
                        DiscoveryPlanExpression::Filter {
                            id: "movies".into(),
                        },
                        DiscoveryPlanExpression::Criterion {
                            id: "appeal".into(),
                        },
                    ],
                },
                DiscoveryPlanExpression::Not {
                    expression: Box::new(DiscoveryPlanExpression::Filter {
                        id: "series".into(),
                    }),
                },
            ],
        },
        clause_mappings: vec![
            DiscoveryClauseMapping {
                clause: "movie branch".into(),
                filter_ids: vec!["movies".into()],
                criterion_ids: vec![],
            },
            DiscoveryClauseMapping {
                clause: "dramatic appeal".into(),
                filter_ids: vec![],
                criterion_ids: vec!["appeal".into()],
            },
            DiscoveryClauseMapping {
                clause: "exclude series".into(),
                filter_ids: vec!["series".into()],
                criterion_ids: vec![],
            },
        ],
        classification_disposition: DiscoveryClassificationDisposition::Mixed,
    };
    let accepted = accepted(&f, request.clone()).await;
    let preview = &accepted.preview;
    assert_eq!(preview.canonical_plan.hard_filters.min_year, Some(2000));
    assert_eq!(preview.effective_rule.filters.min_year, Some(2000));
    assert_eq!(preview.retained_media_ids, request.reviewed_media_ids[..2]);
    assert!(preview.evaluation_required && preview.conflicts.is_empty());
    assert!(
        preview
            .changed_sections
            .contains(&DiscoveryPlanEditSection::Filters)
    );
    assert!(
        preview
            .changed_sections
            .contains(&DiscoveryPlanEditSection::Logic)
    );
    let wire = serde_json::to_value(preview).unwrap();
    for absent in [
        "added_count",
        "removed_count",
        "matches",
        "cost",
        "fit_percent",
    ] {
        assert!(wire.get(absent).is_none());
    }
    assert_eq!(provider.typed_calls.lock().unwrap().len(), calls);
    assert_eq!(
        provider.classifications.load(Ordering::SeqCst),
        classifications
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM semantic_discovery_runs WHERE owner_id=$1"
        )
        .bind(f.owner)
        .fetch_one(&pool)
        .await
        .unwrap(),
        reserved
    );
    let expected = canonical_hash(&preview.canonical_plan).unwrap();
    let command = accepted.request.clone();
    provider.steps.lock().unwrap().push_back(Step::PickAll);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let run = runtime
        .prepare_discovery_plan_edit(
            f.corpus.clone(),
            accepted.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
        )
        .await
        .unwrap();
    let child = runtime.execute_discovery(run).await.unwrap();
    assert_eq!(
        canonical_hash(child.query_plan.as_ref().unwrap()).unwrap(),
        expected
    );
    assert!(child.can_continue_evaluation());
    let child_calls = provider.typed_calls.lock().unwrap();
    assert_eq!(child_calls.len(), calls + 1);
    assert!(child_calls[calls..].iter().all(|call|
        call.stage == ferrex_core::infra::intelligence::DiscoveryGenerationStage::Selection),
        "a mixed plan uses selection but never replans");
    drop(child_calls);
    assert_eq!(
        provider.classifications.load(Ordering::SeqCst),
        classifications
    );
    for (index, id) in request.reviewed_media_ids[..2].iter().enumerate() {
        assert_eq!(&child.choices[index].media_id, id);
    }
    let recovered = f
        .repository
        .operation(&f.corpus, command.request_id)
        .await
        .unwrap();
    assert!(recovered.refinement.is_none());
    assert_eq!(
        canonical_hash(&recovered.plan_edit.unwrap().request).unwrap(),
        canonical_hash(&command).unwrap()
    );
    assert_eq!(
        canonical_hash(
            &f.repository
                .operation(&f.corpus, f.request.request_id)
                .await
                .unwrap()
                .record
                .proposal
        )
        .unwrap(),
        parent_hash
    );
    let inherited: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM semantic_discovery_evaluated_candidates WHERE proposal_id=$1 AND judgment IS NOT NULL")
        .bind(child.id).fetch_one(&pool).await.unwrap();
    assert_eq!(
        inherited, 0,
        "a new plan must not copy prior classifier advice"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn preview_conflicts_staleness_and_legacy_bytes_fail_before_reservation(
    pool: PgPool,
) {
    let (f, provider, operation) = parent(&pool).await;
    let mut request = edit(&operation);
    request.keep_media_ids = vec![request.reviewed_media_ids[0]];
    request.draft.filters.max_year = Some(1999);
    let conflict = f
        .repository
        .preview_plan_edit(&f.corpus, &request)
        .await
        .unwrap();
    assert!(conflict.preview_revision.is_none());
    assert!(
        conflict
            .conflicts
            .iter()
            .any(|c| c.kind == DiscoveryPlanEditConflictKind::HardFilters)
    );
    let command = DiscoveryPlanEditCommitRequest {
        schema_version: 1,
        request_id: Uuid::new_v4(),
        preview_request: request.clone(),
        preview_revision: "not-a-receipt".into(),
    };
    assert_eq!(
        f.repository
            .prepare_plan_edit_commit(&f.corpus, command)
            .await
            .unwrap_err()
            .code,
        DiscoveryPlanEditErrorCode::RetentionConflict
    );
    request = edit(&operation);
    request.draft.logic.expression = DiscoveryPlanExpression::Criterion {
        id: "undefined".into(),
    };
    let error = f
        .repository
        .preview_plan_edit(&f.corpus, &request)
        .await
        .unwrap_err();
    assert_eq!(error.code, DiscoveryPlanEditErrorCode::InvalidPlan);
    assert!(error.reason.is_some());
    let accepted = accepted(&f, edit(&operation)).await;
    let mut changed = accepted.request.clone();
    changed.preview_request.draft.filters.min_year = Some(2000);
    assert_eq!(
        f.repository
            .prepare_plan_edit_commit(&f.corpus, changed)
            .await
            .unwrap_err()
            .code,
        DiscoveryPlanEditErrorCode::PreviewChanged
    );
    let mut stale = accepted.request.clone();
    stale.preview_request.base_revision = "changed".into();
    assert_eq!(
        f.repository
            .prepare_plan_edit_commit(&f.corpus, stale)
            .await
            .unwrap_err()
            .code,
        DiscoveryPlanEditErrorCode::BaseChanged
    );
    let proposal = operation.record.proposal.as_ref().unwrap();
    let legacy_request = DiscoveryRefinementRequest {
        request_id: Uuid::new_v4(),
        base_proposal_id: proposal.id,
        base_revision: operation.proposal_revision.clone().unwrap(),
        reviewed_media_ids: None,
        continue_evaluation: false,
        scope: DiscoveryRefinementScope::Remaining,
        steering: DiscoverySteering {
            target: DiscoveryRefinementTarget::Results,
            instruction: "Character stories".into(),
        },
        keep_media_ids: vec![],
        exclude_media_ids: vec![],
    };
    let (_, legacy) =
        ferrex_core::application::discovery_refinement::prepare_refinement(
            proposal,
            &operation.rule,
            legacy_request,
        )
        .unwrap();
    let bytes = serde_json::to_vec(&legacy).unwrap();
    let decoded: DiscoveryStoredRefinementContext =
        serde_json::from_slice(&bytes).unwrap();
    assert_eq!(serde_json::to_vec(&decoded).unwrap(), bytes);
    let mut bad = serde_json::to_value(
        DiscoveryStoredRefinementContext::PlanEdit(accepted.clone()),
    )
    .unwrap();
    bad["schema_version"] = json!(99);
    assert!(
        serde_json::from_value::<DiscoveryStoredRefinementContext>(bad)
            .is_err()
    );
    let ordinary = serde_json::to_value(&operation).unwrap();
    assert!(ordinary.get("plan_edit").is_none());
    let before = provider.typed_calls.lock().unwrap().len();
    sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(f.owner).execute(&pool).await.unwrap();
    assert_eq!(
        f.repository
            .preview_plan_edit(&f.corpus, &edit(&operation))
            .await
            .unwrap_err()
            .code,
        DiscoveryPlanEditErrorCode::AuthorityChanged
    );
    assert_eq!(provider.typed_calls.lock().unwrap().len(), before);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM semantic_discovery_runs WHERE owner_id=$1"
        )
        .bind(f.owner)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn competing_commits_cancel_and_original_retry_survive_authority_change(
    pool: PgPool,
) {
    let (f, _, operation) = parent(&pool).await;
    let accepted = accepted(&f, edit(&operation)).await;
    let command = accepted.request.clone();
    let provider = ScriptedProvider::new(vec![Step::Pending]);
    let a = manager(&pool, provider.clone(), Duration::from_secs(120));
    let b = manager(&pool, provider.clone(), Duration::from_secs(120));
    let (first, second) = tokio::join!(
        a.prepare_discovery_plan_edit(
            f.corpus.clone(),
            accepted.clone(),
            f.repository.clone(),
            f.access.clone(),
            None
        ),
        b.prepare_discovery_plan_edit(
            f.corpus.clone(),
            accepted.clone(),
            f.repository.clone(),
            f.access.clone(),
            None
        ),
    );
    let (runtime, run) = match (first, second) {
        (Ok(run), Err(_)) => (a, run),
        (Err(_), Ok(run)) => (b, run),
        _ => panic!("exactly one child reservation must win"),
    };
    let ids = f
        .repository
        .lookup_plan_edit(&f.corpus, &command)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ids.run_id, run.run_id);
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT COUNT(*) FROM semantic_discovery_runs WHERE owner_id=$1 AND request_id=$2").bind(f.owner).bind(command.request_id).fetch_one(&pool).await.unwrap(), 1);
    assert!(provider.typed_calls.lock().unwrap().is_empty());
    let active = runtime.clone();
    let task = tokio::spawn(async move { active.execute_discovery(run).await });
    tokio::time::timeout(
        Duration::from_secs(10),
        provider.dispatched.notified(),
    )
    .await
    .unwrap();
    runtime
        .cancel_run(
            ids.run_id,
            Some(f.owner),
            IntelligenceRunCancelRequest::default(),
        )
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap()
            .is_err()
    );
    assert!(matches!(
        f.repository
            .read(&f.corpus, ids.proposal_id)
            .await
            .unwrap()
            .status,
        ProposalStatus::Cancelled
    ));
    assert!(provider.typed_calls.lock().unwrap().iter().all(|c| c.stage != ferrex_core::infra::intelligence::DiscoveryGenerationStage::Planning));
    sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(f.owner).execute(&pool).await.unwrap();
    let current = f.access.resolve_corpus(f.owner).await.unwrap();
    let replay = f
        .repository
        .lookup_plan_edit(&current, &command)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (replay.run_id, replay.proposal_id),
        (ids.run_id, ids.proposal_id)
    );
    assert_eq!(
        f.repository
            .prepare_plan_edit_commit(&current, command.clone())
            .await
            .unwrap_err()
            .code,
        DiscoveryPlanEditErrorCode::AuthorityChanged
    );
    let mut changed = command.clone();
    changed.preview_revision.push('x');
    assert_eq!(
        f.repository
            .lookup_plan_edit(&current, &changed)
            .await
            .unwrap_err()
            .code,
        DiscoveryPlanEditErrorCode::RequestConflict
    );
    let mut wrong_kind = f.request.clone();
    wrong_kind.request_id = command.request_id;
    assert!(
        f.repository
            .lookup_request(&f.corpus, &wrong_kind, false)
            .await
            .is_err()
    );
    let original_replay = f
        .repository
        .lookup_plan_edit(&current, &command)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(original_replay.run_id, ids.run_id);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn metadata_and_catalog_changes_refuse_fresh_commit_and_dispatch(
    pool: PgPool,
) {
    let (f, parent_provider, operation) = parent(&pool).await;
    let accepted = accepted(&f, edit(&operation)).await;
    let before = parent_provider.typed_calls.lock().unwrap().len();
    sqlx::query("UPDATE movie_metadata SET overview='Changed after typed preview' WHERE movie_id=$1")
        .bind(accepted.request.preview_request.reviewed_media_ids[0].as_uuid())
        .execute(&pool).await.unwrap();
    assert_eq!(
        f.repository
            .prepare_plan_edit_commit(&f.corpus, accepted.request.clone())
            .await
            .unwrap_err()
            .code,
        DiscoveryPlanEditErrorCode::EvidenceChanged
    );
    assert_eq!(parent_provider.typed_calls.lock().unwrap().len(), before);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM semantic_discovery_runs WHERE owner_id=$1"
        )
        .bind(f.owner)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );

    let (g, _, operation) = parent(&pool).await;
    let accepted = self::accepted(&g, edit(&operation)).await;
    let provider = ScriptedProvider::new(vec![]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let run = runtime
        .prepare_discovery_plan_edit(
            g.corpus.clone(),
            accepted.clone(),
            g.repository.clone(),
            g.access.clone(),
            None,
        )
        .await
        .unwrap();
    let child_id = run.proposal_id;
    sqlx::query("UPDATE movie_metadata SET overview='Changed after typed reservation' WHERE movie_id=$1")
        .bind(accepted.request.preview_request.reviewed_media_ids[0].as_uuid())
        .execute(&pool).await.unwrap();
    assert!(runtime.execute_discovery(run).await.is_err());
    assert!(provider.typed_calls.lock().unwrap().is_empty());
    assert_eq!(provider.classifications.load(Ordering::SeqCst), 0);
    let failed: (String, bool) = sqlx::query_as("SELECT status,proposal IS NULL FROM semantic_discovery_runs WHERE id=$1")
        .bind(child_id).fetch_one(&pool).await.unwrap();
    assert_eq!(failed, ("failed".into(), true));

    sqlx::query(
        "UPDATE content_access_server SET corpus_revision=corpus_revision+1",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        g.repository
            .preview_plan_edit(&g.corpus, &edit(&operation))
            .await
            .unwrap_err()
            .code,
        DiscoveryPlanEditErrorCode::AuthorityChanged
    );
    let current = g.access.resolve_corpus(g.owner).await.unwrap();
    let recovered = g
        .repository
        .lookup_plan_edit(&current, &accepted.request)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(recovered.proposal_id, child_id);
    assert!(provider.typed_calls.lock().unwrap().is_empty());
}

async fn assert_reviewed_save_and_history_reopen(
    pool: &PgPool,
    f: &Fixture,
    operation: &DiscoveryOperation,
) {
    use ferrex_core::{
        api::types::{history::*, live_collections::*},
        database::repositories::{
            history::HistoryRepository,
            live_collections::LiveCollectionRepository,
        },
        query::types::MediaFilters,
    };
    let proposal = operation.record.proposal.as_ref().unwrap();
    let reviewed: Vec<_> =
        proposal.choices.iter().map(|c| c.media_id).collect();
    let revision = operation.proposal_revision.clone().unwrap();
    let before: (i64, i64) = sqlx::query_as("SELECT (SELECT COUNT(*) FROM semantic_discovery_runs),(SELECT COUNT(*) FROM intelligence_runs)")
        .fetch_one(pool).await.unwrap();
    let stored_before: Value = sqlx::query_scalar(
        "SELECT refinement FROM semantic_discovery_runs WHERE id=$1",
    )
    .bind(proposal.id)
    .fetch_one(pool)
    .await
    .unwrap();
    let collections = LiveCollectionRepository::new(pool.clone());
    let save = CreateLiveCollectionFromProposalRequest {
        request_id: Uuid::new_v4(),
        authority: operation.authority.clone(),
        proposal_id: proposal.id,
        proposal_revision: revision.clone(),
        evidence_revision: proposal
            .evaluation
            .as_ref()
            .map(|e| e.revision.clone()),
        reviewed_media_ids: reviewed.clone(),
        rule: operation.rule.clone(),
        title: "Reviewed typed or legacy result".into(),
        refresh_interval_minutes: 60,
        automatic: false,
        pinned_media_ids: vec![],
        excluded_media_ids: vec![],
    };
    let mut incorrect = save.clone();
    incorrect.request_id = Uuid::new_v4();
    incorrect.rule.filters.min_year = Some(2025);
    assert!(matches!(
        collections.create_from_proposal(&f.corpus, incorrect).await,
        Err(ferrex_core::error::MediaError::Conflict(_))
    ));
    let saved = collections
        .create_from_proposal(&f.corpus, save.clone())
        .await
        .unwrap();
    assert!(!saved.replayed && saved.collection_available);
    assert_eq!(saved.members, reviewed);
    assert!(
        saved.pinned.is_empty(),
        "reviewed Keeps must not silently become live Pins"
    );
    assert_eq!(
        canonical_hash(&saved.rule).unwrap(),
        canonical_hash(&operation.rule).unwrap()
    );
    let persisted = collections
        .state(f.owner, saved.collection_id)
        .await
        .unwrap();
    assert_eq!(persisted.members, reviewed);
    let LiveCollectionPolicyState::Configured { policy } = persisted.policy
    else {
        panic!("accepted rule must remain configured");
    };
    let expected = operation
        .rule
        .to_request(proposal.request.request_id)
        .unwrap();
    assert_eq!(
        canonical_hash(&policy.discovery).unwrap(),
        canonical_hash(&expected).unwrap()
    );
    let replay = collections
        .create_from_proposal(&f.corpus, save)
        .await
        .unwrap();
    assert!(replay.replayed && replay.collection_available);
    assert_eq!(replay.collection_id, saved.collection_id);
    assert_eq!(replay.version, saved.version);
    assert_eq!(replay.members, saved.members);
    assert_eq!(
        canonical_hash(&replay.rule).unwrap(),
        canonical_hash(&saved.rule).unwrap()
    );
    let recovered = collections
        .read_creation(&f.corpus, saved.request_id)
        .await
        .unwrap();
    assert_eq!(recovered.collection_id, saved.collection_id);
    assert_eq!(
        canonical_hash(&recovered.rule).unwrap(),
        canonical_hash(&saved.rule).unwrap()
    );

    let history = HistoryRepository::new(pool.clone());
    let epoch = history
        .list(&f.corpus, Default::default())
        .await
        .unwrap()
        .epoch;
    let record = HistoryRecord {
        schema_version: 1,
        id: Uuid::new_v4(),
        recorded_at: chrono::Utc::now(),
        kind: HistoryKind::Discovery,
        search: HistorySearch {
            query: proposal.request.prompt.clone(),
            fields: vec![],
            filters: MediaFilters::default(),
            fuzzy: false,
            library: None,
            series: false,
        },
        discovery: Some(HistoryDiscovery {
            request_id: operation.request_id,
            proposal_id: proposal.id,
            run_id: proposal.run_id,
            proposal_revision: Some(revision),
        }),
    };
    let put = HistoryPut {
        schema_version: 1,
        mutation_id: Uuid::new_v4(),
        epoch,
        expected_revision: None,
        record: record.clone(),
    };
    let recorded = history
        .put(&f.corpus, record.id, put.clone())
        .await
        .unwrap();
    assert_eq!(recorded.receipt.outcome, HistoryOutcome::Saved);
    assert_eq!(
        canonical_hash(&recorded.entry.as_ref().unwrap().record).unwrap(),
        canonical_hash(&record).unwrap()
    );
    let restart = HistoryRepository::new(pool.clone());
    let reopened = restart.reopen(&f.corpus, record.id).await.unwrap();
    assert_eq!(reopened.discovery_availability, HistoryAvailability::Ready);
    assert_eq!(
        canonical_hash(&reopened.entry.record).unwrap(),
        canonical_hash(&record).unwrap()
    );
    let replay = restart.put(&f.corpus, record.id, put).await.unwrap();
    assert_eq!(replay.receipt.revision, recorded.receipt.revision);
    let mut wrong_revision = record;
    wrong_revision.id = Uuid::new_v4();
    wrong_revision.discovery.as_mut().unwrap().proposal_revision =
        Some("wrong-revision".into());
    let incorrect = HistoryPut {
        schema_version: 1,
        mutation_id: Uuid::new_v4(),
        epoch,
        expected_revision: None,
        record: wrong_revision.clone(),
    };
    assert!(matches!(restart.put(&f.corpus, wrong_revision.id, incorrect).await,
        Err(ferrex_core::database::repositories::history::HistoryError::NotFound)));
    assert_eq!(
        restart
            .list(&f.corpus, Default::default())
            .await
            .unwrap()
            .entries
            .len(),
        1
    );
    let after: (i64, i64) = sqlx::query_as("SELECT (SELECT COUNT(*) FROM semantic_discovery_runs),(SELECT COUNT(*) FROM intelligence_runs)")
        .fetch_one(pool).await.unwrap();
    assert_eq!(
        before, after,
        "Save and history readback cannot start inference"
    );
    let stored_after: Value = sqlx::query_scalar(
        "SELECT refinement FROM semantic_discovery_runs WHERE id=$1",
    )
    .bind(proposal.id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(
        stored_before, stored_after,
        "consumers must preserve the original stored context"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn typed_plan_result_saves_exact_rule_and_reopens_pinned_history(
    pool: PgPool,
) {
    let (f, provider, operation) = parent(&pool).await;
    let mut request = edit(&operation);
    request.draft.filters.min_year = Some(2000);
    request.keep_media_ids = vec![request.reviewed_media_ids[0]];
    let accepted = accepted(&f, request).await;
    provider.steps.lock().unwrap().push_back(Step::PickAll);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let run = runtime
        .prepare_discovery_plan_edit(
            f.corpus.clone(),
            accepted.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
        )
        .await
        .unwrap();
    let child = runtime.execute_discovery(run).await.unwrap();
    let operation = f
        .repository
        .operation(&f.corpus, accepted.request.request_id)
        .await
        .unwrap();
    assert!(operation.refinement.is_none() && operation.plan_edit.is_some());
    assert_eq!(operation.rule.filters.min_year, Some(2000));
    assert_eq!(
        operation.rule.original_filters.as_ref().unwrap().min_year,
        Some(2000)
    );
    assert_eq!(operation.record.proposal.as_ref().unwrap().id, child.id);
    let calls = provider.typed_calls.lock().unwrap().len();
    let classifications = provider.classifications.load(Ordering::SeqCst);
    assert_reviewed_save_and_history_reopen(&pool, &f, &operation).await;
    assert_eq!(provider.typed_calls.lock().unwrap().len(), calls);
    assert_eq!(
        provider.classifications.load(Ordering::SeqCst),
        classifications
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn legacy_refinement_result_keeps_save_rule_and_history_reference_semantics(
    pool: PgPool,
) {
    let (f, provider, operation) = parent(&pool).await;
    let proposal = operation.record.proposal.as_ref().unwrap();
    let command = DiscoveryRefinementRequest {
        request_id: Uuid::new_v4(),
        base_proposal_id: proposal.id,
        base_revision: operation.proposal_revision.clone().unwrap(),
        reviewed_media_ids: None,
        continue_evaluation: false,
        scope: DiscoveryRefinementScope::Remaining,
        steering: DiscoverySteering {
            target: DiscoveryRefinementTarget::Results,
            instruction: "More character stories".into(),
        },
        keep_media_ids: vec![proposal.choices[0].media_id],
        exclude_media_ids: vec![],
    };
    let (effective, context) = f
        .repository
        .prepare_refinement_request(&f.corpus, command.clone())
        .await
        .unwrap();
    let legacy_bytes = serde_json::to_vec(&context).unwrap();
    let decoded: DiscoveryStoredRefinementContext =
        serde_json::from_slice(&legacy_bytes).unwrap();
    assert_eq!(serde_json::to_vec(&decoded).unwrap(), legacy_bytes);
    provider
        .steps
        .lock()
        .unwrap()
        .extend([Step::Plan, Step::PickAll]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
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
    runtime.execute_discovery(run).await.unwrap();
    let operation = f
        .repository
        .operation(&f.corpus, command.request_id)
        .await
        .unwrap();
    assert!(operation.refinement.is_some() && operation.plan_edit.is_none());
    assert_eq!(operation.rule.steering.len(), 1);
    let calls = provider.typed_calls.lock().unwrap().len();
    let classifications = provider.classifications.load(Ordering::SeqCst);
    assert_reviewed_save_and_history_reopen(&pool, &f, &operation).await;
    assert_eq!(provider.typed_calls.lock().unwrap().len(), calls);
    assert_eq!(
        provider.classifications.load(Ordering::SeqCst),
        classifications
    );
}
