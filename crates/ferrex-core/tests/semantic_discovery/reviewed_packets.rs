use super::*;
use ferrex_core::{
    api::types::live_collections::{
        CreateLiveCollectionFromProposalRequest, LiveCollectionPolicyState,
        RefreshLiveCollectionRequest,
    },
    database::repositories::live_collections::LiveCollectionRepository,
    error::MediaError,
};

fn local_manager(
    pool: &PgPool,
    provider: Arc<ScriptedProvider>,
) -> IntelligenceRunManager {
    IntelligenceRunManager::from_repositories(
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
        provider,
    )
}

fn assert_bound_target(
    call: &IntelligenceChatCompletionRequest,
    title: &str,
    quality: bool,
    proposal: &DiscoveryProposal,
    target_id: MediaID,
) {
    let packet: Value =
        serde_json::from_str(&call.messages[1].content).unwrap();
    let steering = &packet["intent"]["semantic_steering"][0];
    let target = &steering["target"];
    assert_eq!(target["kind"], if quality { "quality" } else { "title" });
    assert_eq!(target["title"], title);
    assert!(
        target.get("media_id").is_none(),
        "The model must not resolve an arbitrary UUID"
    );
    assert!(!steering["instruction"].as_str().unwrap().contains(title));
    if quality {
        assert_eq!(target["quality"], "gentle pace");
    }
    let expected = proposal
        .reference_context
        .iter()
        .find(|e| e.metadata.media_id == target_id)
        .unwrap();
    assert_eq!(target["evidence_reference"], expected.reference);
    let references = packet["references"]
        .as_array()
        .or_else(|| packet["reference_context"].as_array())
        .unwrap();
    assert_eq!(references.len(), 2);
    let bound: Vec<_> = references
        .iter()
        .filter(|e| e["reference"] == target["evidence_reference"])
        .collect();
    assert_eq!(
        bound.len(),
        1,
        "The target must identify exactly one real packet item"
    );
    assert_eq!(bound[0]["title"], title);
    assert!(references.iter().any(|e| e["title"] == "Known Reference"));
    if packet.get("references").is_some() {
        // Planning receives the full bound evidence; frozen comparison
        // packets use their separate, bounded reference projection.
        assert_eq!(
            bound[0]["summary"],
            serde_json::to_value(&expected.metadata.summary).unwrap()
        );
        assert_eq!(packet["request"]["prompt"], proposal.request.prompt);
        let canonical_intent: Value =
            serde_json::from_str(&proposal.request.prompt).unwrap();
        assert_eq!(
            packet["intent"]["original_intent"],
            canonical_intent["original_intent"]
        );
    } else {
        assert!(bound[0]["summary"].as_str().unwrap().len() <= 360);
    }
    if let Some(candidates) = packet.get("candidates") {
        assert_eq!(
            packet["hard_filters"],
            serde_json::to_value(
                &proposal.query_plan.as_ref().unwrap().hard_filters
            )
            .unwrap()
        );
        assert_eq!(packet["target_count"], proposal.request.target_count);
        assert!(
            !candidates
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["identity"]["title"] == title),
            "An excluded steering reference cannot become a selectable candidate"
        );
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn targets_bind_to_packet_evidence_in_refinement_comparison_and_explicit_saved_rule_discovery(
    pool: PgPool,
) {
    for quality in [false, true] {
        let mut f = fixture(&pool, 6).await;
        let target_id = f.request.pinned_media_ids[0];
        f.request.pinned_media_ids.clear();
        f.request.reference_media_ids.push(target_id);
        f.request.filters.exclude_media_ids.push(target_id);
        f.request.prompt = "Suggest a few dramas".into();
        f.request.target_count = 2;
        let provider = ScriptedProvider::new(vec![
            Step::Plan,
            Step::PickAll,
            Step::Plan,
            Step::PickAll,
            Step::Plan,
            Step::PickAll,
        ]);
        let runtime =
            manager(&pool, provider.clone(), Duration::from_secs(120));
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
        let operation = f
            .repository
            .operation(&f.corpus, f.request.request_id)
            .await
            .unwrap();
        let target_title = parent
            .reference_context
            .iter()
            .find(|e| e.metadata.media_id == target_id)
            .unwrap()
            .metadata
            .title
            .clone();
        let request = DiscoveryRefinementRequest {
            continue_evaluation: false,
            reviewed_media_ids: None,
            request_id: Uuid::new_v4(),
            base_proposal_id: parent.id,
            base_revision: operation.proposal_revision.unwrap(),
            scope: DiscoveryRefinementScope::Remaining,
            steering: DiscoverySteering {
                target: if quality {
                    DiscoveryRefinementTarget::Quality {
                        media_id: target_id,
                        quality: "gentle pace".into(),
                    }
                } else {
                    DiscoveryRefinementTarget::Title {
                        media_id: target_id,
                    }
                },
                instruction: "More of this appeal with different stories"
                    .into(),
            },
            keep_media_ids: vec![],
            exclude_media_ids: vec![],
        };
        let (effective, context) = f
            .repository
            .prepare_refinement_request(&f.corpus, request.clone())
            .await
            .unwrap();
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
        for call in &provider.calls.lock().unwrap()[2..3] {
            assert_bound_target(
                call,
                &target_title,
                quality,
                &child,
                target_id,
            );
        }
        let reviewed = f
            .repository
            .operation(&f.corpus, request.request_id)
            .await
            .unwrap();
        let local_provider = ScriptedProvider::with_profile(
            vec![Step::PickAll],
            "fixture-local",
            "local",
        );
        let local = local_manager(&pool, local_provider.clone());
        let run = local
            .prepare_discovery_comparison(
                f.corpus.clone(),
                DiscoveryComparisonRequest {
                    request_id: Uuid::new_v4(),
                    base_proposal_id: child.id,
                    base_revision: reviewed.proposal_revision.clone().unwrap(),
                    profile: DiscoveryComparisonProfile::Local,
                },
                f.repository.clone(),
                f.access.clone(),
            )
            .await
            .unwrap();
        local.execute_discovery(run).await.unwrap();
        assert_bound_target(
            &local_provider.calls.lock().unwrap()[0],
            &target_title,
            quality,
            &child,
            target_id,
        );
        let live = LiveCollectionRepository::new(pool.clone());
        let saved = live
            .create_from_proposal(
                &f.corpus,
                CreateLiveCollectionFromProposalRequest {
                    evidence_revision: Some(
                        child.evaluation.as_ref().unwrap().revision.clone(),
                    ),
                    request_id: Uuid::new_v4(),
                    authority: reviewed.authority,
                    proposal_id: child.id,
                    proposal_revision: reviewed.proposal_revision.unwrap(),
                    rule: reviewed.rule.clone(),
                    reviewed_media_ids: child
                        .choices
                        .iter()
                        .map(|c| c.media_id)
                        .collect(),
                    title: "Bound steering fixture".into(),
                    automatic: false,
                    refresh_interval_minutes: 60,
                    pinned_media_ids: vec![],
                    excluded_media_ids: vec![],
                },
            )
            .await
            .unwrap();
        let persisted = live.state(f.owner, saved.collection_id).await.unwrap();
        let LiveCollectionPolicyState::Configured { policy } = persisted.policy
        else {
            panic!("A newly accepted typed policy must remain configured");
        };
        assert_eq!(
            policy.discovery.prompt,
            reviewed.rule.to_request(Uuid::new_v4()).unwrap().prompt
        );
        assert!(policy.discovery.pinned_media_ids.is_empty());
        // A collection budget is required before any refresh dispatch. A fresh,
        // explicitly requested interactive discovery from its concrete rule
        // resolves current reference evidence without modifying the collection.
        let renamed = "Current steering reference";
        sqlx::query("UPDATE movie_metadata SET title=$2 WHERE movie_id=$1")
            .bind(target_id.as_uuid())
            .bind(renamed)
            .execute(&pool)
            .await
            .unwrap();
        let refresh_id = Uuid::new_v4();
        let before_refresh_calls = provider.calls.lock().unwrap().len();
        let refresh_error = live
            .refresh_request(
                &f.corpus,
                saved.collection_id,
                RefreshLiveCollectionRequest {
                    request_id: refresh_id,
                    expected: saved.version,
                },
            )
            .await
            .unwrap_err();
        assert!(
            refresh_error
                .to_string()
                .contains("separate enabled budget policy")
        );
        assert_eq!(provider.calls.lock().unwrap().len(), before_refresh_calls);
        let refresh = reviewed.rule.to_request(refresh_id).unwrap();
        assert_eq!(refresh.prompt, policy.discovery.prompt);
        assert!(refresh.pinned_media_ids.is_empty());
        let current_corpus = f.access.resolve_corpus(f.owner).await.unwrap();
        let run = runtime
            .prepare_discovery(
                current_corpus.clone(),
                refresh,
                f.repository.clone(),
                f.access.clone(),
                None,
                false,
            )
            .await
            .unwrap();
        let refreshed = runtime.execute_discovery(run).await.unwrap();
        for call in &provider.calls.lock().unwrap()[4..5] {
            assert_bound_target(call, renamed, quality, &refreshed, target_id);
        }
        let current = live.state(f.owner, saved.collection_id).await.unwrap();
        assert_eq!(current.version, saved.version);
        assert_eq!(current.members, saved.members);
        assert_eq!(current.pinned, saved.pinned);
        assert!(!current.members.contains(&target_id));
        // Losing the bound reference fails before inference and keeps prior membership.
        sqlx::query(
            "UPDATE media_files SET is_available=false WHERE media_id=$1",
        )
        .bind(target_id.as_uuid())
        .execute(&pool)
        .await
        .unwrap();
        let refresh = reviewed.rule.to_request(Uuid::new_v4()).unwrap();
        let run = runtime
            .prepare_discovery(
                current_corpus.clone(),
                refresh,
                f.repository.clone(),
                f.access.clone(),
                None,
                false,
            )
            .await
            .unwrap();
        assert!(runtime.execute_discovery(run).await.is_err());
        assert_eq!(provider.calls.lock().unwrap().len(), 6);
        assert_eq!(
            live.state(f.owner, saved.collection_id)
                .await
                .unwrap()
                .members,
            current.members
        );
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn comparison_correction_never_rediscloses_changed_unselected_or_reference_metadata(
    pool: PgPool,
) {
    for mutate_reference in [false, true] {
        let f = fixture(&pool, 5).await;
        let super_provider =
            ScriptedProvider::new(vec![Step::Plan, Step::Pick]);
        let super_runtime =
            manager(&pool, super_provider.clone(), Duration::from_secs(120));
        let run = super_runtime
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
        let parent = super_runtime.execute_discovery(run).await.unwrap();
        let operation = f
            .repository
            .operation(&f.corpus, f.request.request_id)
            .await
            .unwrap();
        let changed = if mutate_reference {
            parent.reference_context[0].metadata.media_id
        } else {
            parent
                .candidates
                .iter()
                .find(|e| e.metadata.media_id != parent.choices[0].media_id)
                .unwrap()
                .metadata
                .media_id
        };
        let provider = ScriptedProvider::with_profile(
            vec![Step::BadPick],
            "fixture-local",
            "local",
        );
        *provider.mutate_metadata_on_bad_output.lock().unwrap() =
            Some((pool.clone(), changed));
        let runtime = local_manager(&pool, provider.clone());
        let request_id = Uuid::new_v4();
        let run = runtime
            .prepare_discovery_comparison(
                f.corpus.clone(),
                DiscoveryComparisonRequest {
                    request_id,
                    base_proposal_id: parent.id,
                    base_revision: operation.proposal_revision.unwrap(),
                    profile: DiscoveryComparisonProfile::Local,
                },
                f.repository.clone(),
                f.access.clone(),
            )
            .await
            .unwrap();
        assert!(matches!(
            runtime.execute_discovery(run).await,
            Err(MediaError::Conflict(_))
        ));
        let current_authority = f.access.resolve_corpus(f.owner).await.unwrap();
        assert_eq!(
            current_authority.policy_revision(),
            f.corpus.policy_revision()
        );
        assert_eq!(
            current_authority.corpus_revision(),
            f.corpus.corpus_revision()
        );
        assert_eq!(
            provider.calls.lock().unwrap().len(),
            1,
            "Metadata fencing must stop the correction even without an authority revision change"
        );
        assert_eq!(super_provider.calls.lock().unwrap().len(), 2);
        let failed =
            f.repository.operation(&f.corpus, request_id).await.unwrap();
        assert!(matches!(failed.record.status, ProposalStatus::Failed));
        assert!(failed.record.proposal.is_none());
        let usage = failed.comparison.unwrap();
        assert_eq!(usage.provider_requests, 1);
        assert_eq!(usage.accounted_tokens, 10);
        assert!(usage.usage_known);
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn live_rule_intent_correction_revalidates_its_bound_reference(
    pool: PgPool,
) {
    let f = fixture(&pool, 4).await;
    let target_id = f.request.reference_media_ids[0];
    let mut rule = DiscoveryRule::from_request(&f.request);
    rule.steering.push(DiscoverySteering {
        target: DiscoveryRefinementTarget::Title {
            media_id: target_id,
        },
        instruction: "More of this appeal".into(),
    });
    let provider = ScriptedProvider::new(vec![Step::BadPlan]);
    *provider.mutate_metadata_on_bad_output.lock().unwrap() =
        Some((pool.clone(), target_id));
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let run = runtime
        .prepare_discovery(
            f.corpus.clone(),
            rule.to_request(Uuid::new_v4()).unwrap(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    assert!(matches!(
        runtime.execute_discovery(run).await,
        Err(MediaError::Conflict(_))
    ));
    assert_eq!(
        provider.calls.lock().unwrap().len(),
        1,
        "Fresh reference metadata cannot be redisclosed by an intent correction after it changes"
    );
}
