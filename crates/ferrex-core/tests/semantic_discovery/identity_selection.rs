use super::*;

async fn execute_fixture(
    pool: &PgPool,
    steps: Vec<Step>,
    keep_pin: bool,
) -> (
    Fixture,
    Arc<ScriptedProvider>,
    ferrex_core::error::Result<DiscoveryProposal>,
) {
    let mut f = fixture(pool, 5).await;
    f.request.target_count = if keep_pin { 3 } else { 2 };
    if !keep_pin {
        f.request.pinned_media_ids.clear();
    }
    let provider = ScriptedProvider::new(steps);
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
    let result = runtime.execute_discovery(run).await;
    (f, provider, result)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn invalid_corrected_selection_keeps_only_server_retained_identity(
    pool: PgPool,
) {
    let (f, provider, result) = execute_fixture(
        &pool,
        vec![Step::Plan, Step::MixedIdentity, Step::BadPick],
        true,
    )
    .await;
    let proposal = result.unwrap();
    assert_eq!(proposal.selection_contract_version, Some(5));
    assert_eq!(proposal.choices.len(), 1);
    assert_eq!(proposal.choices[0].media_id, f.request.pinned_media_ids[0]);
    assert!(
        proposal
            .evaluation
            .as_ref()
            .unwrap()
            .partial_reason
            .as_ref()
            .unwrap()
            .contains("Final selection stopped")
    );
    assert_eq!(provider.calls.lock().unwrap().len(), 3);
    let audit: Value = sqlx::query_scalar("SELECT payload FROM intelligence_run_events WHERE run_id=$1 AND payload ? 'validation' ORDER BY sequence LIMIT 1")
        .bind(proposal.run_id).fetch_one(&pool).await.unwrap();
    assert_eq!(audit["selection_contract_version"], 5);
    assert_eq!(
        audit["validation"]["rejection_counts"]["identity_mismatch"],
        1
    );
    let recovered = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    assert_eq!(
        recovered
            .record
            .proposal
            .unwrap()
            .selection_contract_version,
        Some(5)
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn latest_valid_correction_replaces_the_prior_subset(pool: PgPool) {
    let (_, provider, result) = execute_fixture(
        &pool,
        vec![Step::Plan, Step::MixedIdentity, Step::PickSecond],
        false,
    )
    .await;
    let proposal = result.unwrap();
    let calls = provider.calls.lock().unwrap();
    let last = selection_from_packet(&calls[2], 2);
    assert_eq!(proposal.choices.len(), 1);
    assert_eq!(
        proposal.choices[0].evidence_reference,
        last["items"][1]["reference"]
    );
    assert_ne!(
        proposal.choices[0].evidence_reference, last["items"][0]["reference"],
        "The rejected first draft cannot contribute a retained subset"
    );
    assert_eq!(calls.len(), 3);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn planning_and_final_repairs_have_independent_bounded_budgets(
    pool: PgPool,
) {
    let (_, provider, result) = execute_fixture(
        &pool,
        vec![
            Step::BadPlan,
            Step::Plan,
            Step::MixedIdentity,
            Step::BadPick,
        ],
        false,
    )
    .await;
    let proposal = result.unwrap();
    assert!(proposal.choices.is_empty());
    assert_eq!(provider.calls.lock().unwrap().len(), 4);
    assert!(
        proposal
            .evaluation
            .as_ref()
            .unwrap()
            .partial_reason
            .as_ref()
            .unwrap()
            .contains("Final selection stopped")
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn all_identity_mismatches_return_empty_but_cannot_drop_a_required_pin(
    pool: PgPool,
) {
    let (_, provider, result) = execute_fixture(
        &pool,
        vec![Step::Plan, Step::WrongIdentity, Step::WrongIdentity],
        false,
    )
    .await;
    let proposal = result.unwrap();
    assert!(proposal.choices.is_empty());
    assert_eq!(proposal.selection_contract_version, Some(5));
    assert!(
        proposal
            .evaluation
            .as_ref()
            .unwrap()
            .partial_reason
            .as_ref()
            .unwrap()
            .contains("identity mismatch")
    );
    assert_eq!(provider.calls.lock().unwrap().len(), 3);
    let (pinned_fixture, _, pinned) = execute_fixture(
        &pool,
        vec![Step::Plan, Step::WrongIdentity, Step::WrongIdentity],
        true,
    )
    .await;
    let pinned = pinned.unwrap();
    assert_eq!(pinned.choices.len(), 1);
    assert_eq!(
        pinned.choices[0].media_id,
        pinned_fixture.request.pinned_media_ids[0]
    );
    assert!(!pinned.evaluation.as_ref().unwrap().complete);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn correction_transport_failure_does_not_publish_an_earlier_subset(
    pool: PgPool,
) {
    let (f, provider, result) = execute_fixture(
        &pool,
        vec![Step::Plan, Step::MixedIdentity, Step::Unavailable],
        false,
    )
    .await;
    let proposal = result.unwrap();
    assert!(proposal.choices.is_empty());
    assert!(!proposal.evaluation.as_ref().unwrap().complete);
    assert_eq!(provider.calls.lock().unwrap().len(), 3);
    let operation = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    assert!(operation.record.proposal.unwrap().choices.is_empty());
    assert!(matches!(operation.record.status, ProposalStatus::Succeeded));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn identity_correction_cannot_redisclose_after_revocation(pool: PgPool) {
    let mut f = fixture(&pool, 5).await;
    f.request.target_count = 2;
    f.request.pinned_media_ids.clear();
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::MixedIdentity]);
    *provider.revoke_on_bad_pick.lock().unwrap() =
        Some((pool.clone(), f.owner));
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
    assert!(runtime.execute_discovery(run).await.is_err());
    assert_eq!(provider.calls.lock().unwrap().len(), 2);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn explicit_frozen_local_comparison_preserves_identity_and_keep(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 5).await;
    f.request.target_count = 3;
    // The retained Keep bypasses classification; every eligible alternative
    // is visible in the single selection packet for the two remaining places.
    let ordinary = ScriptedProvider::new(vec![Step::Plan, Step::PickAll]);
    ordinary.classification_overrides.lock().unwrap().insert(
        f.request.pinned_media_ids[0],
        typed_scripted_provider::ScriptedJudgment {
            aggregate_match: 0.9,
            aggregate_sufficient: true,
            criterion_match: 0.9,
            criterion_sufficiency: 0.9,
        },
    );
    let ordinary_runtime =
        manager(&pool, ordinary.clone(), Duration::from_secs(120));
    let prepared = ordinary_runtime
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
    let parent = ordinary_runtime.execute_discovery(prepared).await.unwrap();
    assert_eq!(parent.choices.len(), 3);
    assert_eq!(ordinary.calls.lock().unwrap().len(), 2);
    let calls = ordinary.typed_calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[0].stage,
        ferrex_core::infra::intelligence::DiscoveryGenerationStage::Planning
    );
    let mut selectable_refs = Vec::new();
    for (call, count) in calls[1..].iter().zip([2]) {
        assert_eq!(call.stage, ferrex_core::infra::intelligence::DiscoveryGenerationStage::Selection);
        let packet: Value =
            serde_json::from_str(call.messages[1]["content"].as_str().unwrap())
                .unwrap();
        assert_eq!(packet["target_count_this_round"], count);
        let rows = packet["initial_candidates"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(packet["eligible_pool_complete"], true);
        let retained = parent
            .choices
            .iter()
            .find(|choice| choice.media_id == f.request.pinned_media_ids[0])
            .unwrap();
        for row in rows {
            let evidence = &row["evidence"];
            assert_ne!(evidence["reference"], retained.evidence_reference);
            selectable_refs.push(evidence["reference"].clone());
        }
    }
    assert_ne!(selectable_refs[0], selectable_refs[1]);
    assert!(
        parent
            .choices
            .iter()
            .filter(|choice| choice.media_id != f.request.pinned_media_ids[0])
            .all(|choice| selectable_refs
                .contains(&json!(choice.evidence_reference)))
    );
    let operation = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    let stored_parent = operation.record.proposal.as_ref().unwrap().clone();
    let parent_bytes = serde_json::to_vec(&stored_parent).unwrap();
    assert_eq!(parent_bytes, serde_json::to_vec(&parent).unwrap());
    let provider = ScriptedProvider::with_profile(
        vec![Step::MixedIdentity, Step::BadPick],
        "fixture-local",
        "local",
    );
    let local = IntelligenceRunManager::from_repositories(
        IntelligenceRunManagerConfig {
            enabled: true,
            provider_name: "local-discovery-comparison".into(),
            default_model: Some("fixture-local".into()),
            model_timeout: Duration::from_secs(60),
            total_timeout: Duration::from_secs(120),
            ..Default::default()
        },
        Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
        Arc::new(PostgresQueryRepository::new(pool.clone())),
        provider.clone(),
    );
    let run = local
        .prepare_discovery_comparison(
            f.corpus.clone(),
            DiscoveryComparisonRequest {
                request_id: Uuid::now_v7(),
                base_proposal_id: parent.id,
                base_revision: operation.proposal_revision.unwrap(),
                profile: DiscoveryComparisonProfile::Local,
            },
            f.repository.clone(),
            f.access.clone(),
        )
        .await
        .unwrap();
    let compared = local.execute_discovery(run).await.unwrap();
    assert_eq!(compared.choices.len(), 1);
    assert_eq!(compared.choices[0].media_id, f.request.pinned_media_ids[0]);
    assert_eq!(
        compared.selection_contract_version,
        Some(DISCOVERY_SELECTION_CONTRACT_VERSION)
    );
    assert_eq!(
        serde_json::to_value(compared.eligibility).unwrap(),
        serde_json::to_value(parent.eligibility).unwrap()
    );
    let packet: Value = serde_json::from_str(
        &provider.calls.lock().unwrap()[0].messages[1].content,
    )
    .unwrap();
    let candidates = packet["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), stored_parent.candidates.len());
    assert_eq!(
        serde_json::to_value(&compared.candidates).unwrap(),
        serde_json::to_value(&stored_parent.candidates).unwrap()
    );
    for candidate in candidates {
        let evidence = stored_parent
            .candidates
            .iter()
            .find(|evidence| candidate["reference"] == evidence.reference)
            .unwrap();
        assert_eq!(
            candidate["identity"],
            json!({
                "title":evidence.metadata.title,
                "year":evidence.metadata.year,
                "media_kind":if matches!(evidence.metadata.media_id, MediaID::Movie(_)) { "movie" } else { "series" },
            })
        );
        // The current frozen packet retains identity and compacts display prose.
        assert!(candidate.get("title").is_none());
        let summary = evidence.metadata.summary.as_deref().unwrap();
        assert!(summary.is_ascii());
        assert_eq!(candidate["summary"], &summary[..summary.len().min(160)]);
        assert_eq!(candidate["summary_source"], "server:canonical-catalog");
    }
    let recovered = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_vec(recovered.record.proposal.as_ref().unwrap())
            .unwrap(),
        parent_bytes
    );
    assert_eq!(provider.calls.lock().unwrap().len(), 2);
    assert!(provider.typed_calls.lock().unwrap().is_empty());
    let events: Vec<Value> = sqlx::query_scalar(
        "SELECT payload FROM intelligence_run_events WHERE run_id=$1 ORDER BY sequence",
    )
    .bind(compared.run_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        events
            .iter()
            .all(|event| event.get("endpoint_model_snapshot").is_none())
    );
    let reservations: Vec<_> = events
        .iter()
        .filter_map(|event| event.get("model_dispatch_reservation"))
        .collect();
    let responses: Vec<_> = events
        .iter()
        .filter_map(|event| event.get("model_dispatch_response"))
        .collect();
    assert_eq!(reservations.len(), 2);
    assert_eq!(responses.len(), 2);
    for (index, (reservation, response)) in
        reservations.iter().zip(&responses).enumerate()
    {
        assert_eq!(
            **reservation,
            json!({"ordinal":index+1,"limit":2,"schema":"ferrex_discovery_choices_v3",
                "max_retries":0,"format_fallback":false})
        );
        assert_eq!(
            **response,
            json!({"ordinal":index+1,"schema":"ferrex_discovery_choices_v3"})
        );
    }
    let evaluated: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM semantic_discovery_evaluated_candidates WHERE proposal_id=$1",
    )
    .bind(compared.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(evaluated, 0);
    let compared_operation = f
        .repository
        .operation_for_proposal(&f.corpus, compared.id)
        .await
        .unwrap();
    let comparison = compared_operation.comparison.unwrap();
    assert_eq!(
        comparison.request.profile,
        DiscoveryComparisonProfile::Local
    );
    assert_eq!(comparison.provider_requests, 2);
    assert_eq!(comparison.accounted_tokens, 20);
    assert!(comparison.usage_known);
    assert_eq!(comparison.requested_model, "fixture-local");
    assert_eq!(comparison.actual_model.as_deref(), Some("fixture-local"));
    assert!(
        compared
            .notices
            .iter()
            .any(|n| n.contains("different selection contract"))
    );
    assert!(
        compared.choices[0]
            .interpretation
            .starts_with("Catalog evidence used.")
    );
}

async fn assert_dispatch_accounting(
    pool: &PgPool,
    run_id: Uuid,
    reserved: usize,
    responses: usize,
    _limit: usize,
) {
    let events:Vec<Value>=sqlx::query_scalar("SELECT payload FROM intelligence_run_events WHERE run_id=$1 ORDER BY sequence").bind(run_id).fetch_all(pool).await.unwrap();
    let chats = events
        .iter()
        .filter(|event| event.get("endpoint_model_snapshot").is_some())
        .count();
    assert_eq!(chats, responses);
    let charged: i32 = sqlx::query_scalar(
        "SELECT charged_requests FROM semantic_discovery_runs WHERE run_id=$1",
    )
    .bind(run_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let classified:i64=sqlx::query_scalar("SELECT COUNT(*) FROM semantic_discovery_evaluated_candidates WHERE proposal_id=(SELECT id FROM semantic_discovery_runs WHERE run_id=$1) AND judgment IS NOT NULL").bind(run_id).fetch_one(pool).await.unwrap();
    let classified = usize::try_from(classified).unwrap();
    assert_eq!(usize::try_from(charged).unwrap(), reserved + classified);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn dispatch_persistence_failures_prevent_inference(pool: PgPool) {
    for fail_audit in [true, false] {
        // Failure injection stays inside this disposable database. The audit
        // failure and budget-ledger failure must both stop before the provider.
        if fail_audit {
            sqlx::raw_sql("CREATE FUNCTION reject_dispatch_audit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.status='running' THEN RAISE EXCEPTION 'fixture audit persistence failed'; END IF; RETURN NEW; END $$; CREATE TRIGGER reject_dispatch BEFORE INSERT ON intelligence_run_events FOR EACH ROW EXECUTE FUNCTION reject_dispatch_audit();").execute(&pool).await.unwrap();
        } else {
            sqlx::raw_sql("DROP TRIGGER reject_dispatch ON intelligence_run_events; CREATE FUNCTION reject_dispatch_charge() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.charged_requests > OLD.charged_requests THEN RAISE EXCEPTION 'fixture accounting persistence failed'; END IF; RETURN NEW; END $$; CREATE TRIGGER reject_dispatch BEFORE UPDATE ON semantic_discovery_runs FOR EACH ROW EXECUTE FUNCTION reject_dispatch_charge();").execute(&pool).await.unwrap();
        }
        let (f, provider, result) = execute_fixture(&pool, vec![], false).await;
        assert!(result.is_err());
        assert!(provider.calls.lock().unwrap().is_empty());
        let operation = f
            .repository
            .operation(&f.corpus, f.request.request_id)
            .await
            .unwrap();
        assert!(matches!(operation.record.status, ProposalStatus::Failed));
        assert_dispatch_accounting(&pool, operation.record.run_id, 0, 0, 3)
            .await;
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn cancellation_discards_a_partial_selection_and_replay_never_resets_dispatch_budget(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 5).await;
    f.request.target_count = 2;
    f.request.pinned_media_ids.clear();
    let provider = ScriptedProvider::new(vec![
        Step::Plan,
        Step::MixedIdentity,
        Step::Pending,
    ]);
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
    let active = runtime.clone();
    let task = tokio::spawn(async move { active.execute_discovery(run).await });
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let notified = provider.dispatched.notified();
            if provider.calls.lock().unwrap().len() == 3 {
                break;
            }
            notified.await;
        }
    })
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
    assert!(task.await.unwrap().is_err());
    let operation = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    assert!(matches!(operation.record.status, ProposalStatus::Cancelled));
    assert!(
        operation
            .record
            .proposal
            .as_ref()
            .is_none_or(|proposal| proposal.choices.is_empty())
    );
    assert_dispatch_accounting(&pool, run_id, 3, 2, 3).await;
    assert!(
        runtime
            .prepare_discovery(
                f.corpus.clone(),
                f.request.clone(),
                f.repository.clone(),
                f.access.clone(),
                None,
                false
            )
            .await
            .is_err()
    );
    assert_eq!(provider.calls.lock().unwrap().len(), 3);
    assert_dispatch_accounting(&pool, run_id, 3, 2, 3).await;
    let request =
        ferrex_core::api::types::intelligence::IntelligenceRunEventsRequest {
            run_id,
            after_sequence: None,
            limit: 100,
        };
    let own = runtime
        .run_events(request.clone(), Some(f.owner))
        .await
        .unwrap();
    assert!(
        own.events
            .iter()
            .any(|e| e.payload.get("endpoint_model_snapshot").is_some())
    );
    let foreign = runtime.run_events(request, Some(Uuid::new_v4())).await;
    assert!(
        foreign.is_err() || foreign.unwrap().events.is_empty(),
        "Dispatch audit stays owner-scoped"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_display_disagreement_is_diagnosed_without_a_model_retry(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 5).await;
    sqlx::query("UPDATE movie_references SET title='Conflicting display title' WHERE id=$1")
        .bind(f.request.pinned_media_ids[0].as_uuid()).execute(&pool).await.unwrap();
    f.corpus = f.access.resolve_corpus(f.owner).await.unwrap();
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::Pick]);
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
    let error = runtime
        .execute_discovery(run)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("disagree on title"));
    assert!(!error.contains("prepare again"));
    assert_eq!(provider.calls.lock().unwrap().len(), 1);
    assert_eq!(
        provider
            .classifications
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert_eq!(
        provider
            .researches
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    let audit: Value = sqlx::query_scalar("SELECT payload FROM intelligence_run_events WHERE run_id=$1 AND payload ? 'catalog_identity_disagreement'").bind(run_id).fetch_one(&pool).await.unwrap();
    let diagnostic = &audit["catalog_identity_disagreement"];
    assert_eq!(
        diagnostic["display_identity"]["title"],
        "Conflicting display title"
    );
    assert_ne!(
        diagnostic["expected_identity"]["title"],
        diagnostic["display_identity"]["title"]
    );
    assert_eq!(
        diagnostic["expected_identity"]["media_id"],
        diagnostic["display_identity"]["media_id"]
    );
    assert_dispatch_accounting(&pool, run_id, 1, 1, 3).await;
    assert!(
        f.repository
            .operation(&f.corpus, f.request.request_id)
            .await
            .unwrap()
            .record
            .proposal
            .is_none()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn selector_reason_is_separate_from_catalog_facts_and_survives_stored_review_save(
    pool: PgPool,
) {
    use ferrex_core::{
        api::types::live_collections::CreateLiveCollectionFromProposalRequest,
        database::repositories::live_collections::LiveCollectionRepository,
    };
    let mut f = fixture(&pool, 10).await;
    f.request.target_count = 2;
    f.request.pinned_media_ids.clear();
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::PickAll]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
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
    let proposal = runtime.execute_discovery(prepared).await.unwrap();
    assert_eq!(proposal.choices.len(), 2);
    assert_eq!(
        provider.calls.lock().unwrap().len(),
        2,
        "Reasons use the existing final call, not an explanation generation"
    );
    let calls = provider.calls.lock().unwrap().clone();
    let selected = selection_from_packet(&calls[1], 2);
    for choice in &proposal.choices {
        let reason = choice.selection_rationale.as_ref().unwrap();
        let item = selected["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["reference"] == choice.evidence_reference)
            .unwrap();
        assert_eq!(reason.version, 2);
        assert_eq!(reason.text, item["rationale"].as_str().unwrap());
        assert!(choice.interpretation.contains("Catalog"));
        assert!(!choice.interpretation.contains(&reason.text));
        assert!(choice.facts.iter().all(|fact| !fact.contains(&reason.text)));
    }
    let operation = f
        .repository
        .operation_for_proposal(&f.corpus, proposal.id)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(operation.record.proposal.as_ref().unwrap())
            .unwrap(),
        serde_json::to_value(&proposal).unwrap()
    );
    assert_eq!(
        serde_json::to_value(
            f.repository
                .read(&f.corpus, proposal.id)
                .await
                .unwrap()
                .proposal
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(&proposal).unwrap()
    );
    let reviewed: Vec<_> = proposal
        .choices
        .iter()
        .map(|choice| choice.media_id)
        .collect();
    let request = CreateLiveCollectionFromProposalRequest {
        request_id: Uuid::new_v4(),
        authority: operation.authority,
        proposal_id: proposal.id,
        proposal_revision: operation.proposal_revision.unwrap(),
        evidence_revision: Some(
            proposal.evaluation.as_ref().unwrap().revision.clone(),
        ),
        reviewed_media_ids: reviewed.clone(),
        rule: operation.rule,
        title: "Separate model reasons".into(),
        refresh_interval_minutes: 60,
        automatic: false,
        pinned_media_ids: Vec::new(),
        excluded_media_ids: Vec::new(),
    };
    let collections = LiveCollectionRepository::new(pool.clone());
    let receipt = collections
        .create_from_proposal(&f.corpus, request.clone())
        .await
        .unwrap();
    assert_eq!(receipt.members, reviewed);
    assert!(
        collections
            .create_from_proposal(&f.corpus, request)
            .await
            .unwrap()
            .replayed
    );
    assert_eq!(
        collections
            .state(f.owner, receipt.collection_id)
            .await
            .unwrap()
            .members,
        reviewed
    );
    assert_eq!(provider.calls.lock().unwrap().len(), 2);
    assert_eq!(
        serde_json::to_value(
            f.repository
                .read(&f.corpus, proposal.id)
                .await
                .unwrap()
                .proposal
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(&proposal).unwrap()
    );
}
