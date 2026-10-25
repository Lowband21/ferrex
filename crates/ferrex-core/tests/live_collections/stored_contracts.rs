//! Persisted-contract retirement must preserve records, accounting and collections.
use super::*;
use ferrex_core::application::lab_selection::canonical_hash;
use serde_json::{Value, json};

fn without_pipeline(value: &mut Value, null: bool) {
    if null {
        value["pipeline"] = Value::Null;
    } else {
        value.as_object_mut().unwrap().remove("pipeline");
    }
}

fn refinement(p: &DiscoveryProposal) -> DiscoveryRefinementContext {
    DiscoveryRefinementContext {
        request: DiscoveryRefinementRequest {
            request_id: p.request.request_id,
            base_proposal_id: p.id,
            base_revision: "frozen-parent".into(),
            reviewed_media_ids: None,
            continue_evaluation: true,
            scope: DiscoveryRefinementScope::Remaining,
            steering: DiscoverySteering {
                target: DiscoveryRefinementTarget::Results,
                instruction: String::new(),
            },
            keep_media_ids: vec![],
            exclude_media_ids: vec![],
        },
        rule: DiscoveryRule::from_request(&p.request),
        base_order: vec![],
        retained_media_ids: vec![],
    }
}

fn comparison(p: &DiscoveryProposal) -> DiscoveryComparisonContext {
    DiscoveryComparisonContext {
        request: DiscoveryComparisonRequest {
            request_id: p.request.request_id,
            base_proposal_id: p.id,
            base_revision: "frozen-parent".into(),
            profile: DiscoveryComparisonProfile::Hosted,
        },
        rule: DiscoveryRule::from_request(&p.request),
        base_proposal: p.clone(),
        retained_order: Some(refinement(p)),
        model: LUNA_COMPARISON_MODEL.into(),
        evidence_revision: "frozen-evidence".into(),
    }
}

async fn stored_run(pool: &PgPool, id: Uuid) -> String {
    sqlx::query_scalar("SELECT row_to_json(d)::text FROM semantic_discovery_runs d WHERE id=$1")
        .bind(id).fetch_one(pool).await.unwrap()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn unsupported_stored_contracts_retire_without_rewriting_or_spending(
    pool: PgPool,
) {
    let f = fixture(&pool).await;
    let version = accept(&f).await;
    let p = proposal(&pool, &f, version, &f.movies[..1]).await;
    let repo = SemanticDiscoveryRepository::new(pool.clone());
    let current = repo
        .operation(&f.corpus, p.request.request_id)
        .await
        .unwrap();
    assert_eq!(current.record.proposal.unwrap().id, p.id);
    assert!(
        repo.lookup_request(&f.corpus, &p.request, false)
            .await
            .unwrap()
            .is_some()
    );
    let request = serde_json::to_value(&p.request).unwrap();
    let payload = serde_json::to_value(&p).unwrap();
    let refinement = refinement(&p);
    let comparison = comparison(&p);
    let refined = serde_json::to_value(&refinement).unwrap();
    let compared = serde_json::to_value(&comparison).unwrap();
    // These independent shapes can be encountered on restart/recovery. Missing
    // and explicit null settings both retire before typed decoding/checkpoints.
    for null in [false, true] {
        for path in 0..6 {
            let mut stored_request = request.clone();
            let mut stored_proposal = payload.clone();
            let mut stored_refinement: Option<Value> = None;
            let mut stored_comparison: Option<Value> = None;
            match path {
                0 => without_pipeline(&mut stored_request, null),
                1 => without_pipeline(&mut stored_proposal["request"], null),
                2 => {
                    let mut value = refined.clone();
                    without_pipeline(&mut value["rule"], null);
                    stored_refinement = Some(value);
                }
                3..=5 => {
                    let mut value = compared.clone();
                    let target = match path {
                        3 => &mut value["rule"],
                        4 => &mut value["base_proposal"]["request"],
                        _ => &mut value["retained_order"]["rule"],
                    };
                    without_pipeline(target, null);
                    stored_comparison = Some(value);
                }
                _ => unreachable!(),
            }
            let historical_hash = canonical_hash(&json!({
                "request": stored_request, "proposal": stored_proposal,
                "refinement": stored_refinement, "comparison": stored_comparison,
            })).unwrap();
            sqlx::query("UPDATE semantic_discovery_runs SET request=$2,proposal=$3,refinement=$4,comparison=$5,reserved_tokens=205000,accounted_tokens=17,usage_known=false,charged_requests=2 WHERE id=$1")
                .bind(p.id).bind(&stored_request).bind(&stored_proposal)
                .bind(&stored_refinement).bind(&stored_comparison).execute(&pool).await.unwrap();
            let before = stored_run(&pool, p.id).await;
            assert!(
                matches!(
                    repo.read(&f.corpus, p.id).await,
                    Err(MediaError::DiscoveryRetired(_))
                ),
                "read path={path} null={null}"
            );
            assert!(matches!(
                repo.operation(&f.corpus, p.request.request_id).await,
                Err(MediaError::DiscoveryRetired(_))
            ));
            assert!(matches!(
                repo.lookup_request(&f.corpus, &p.request, false).await,
                Err(MediaError::DiscoveryRetired(_))
            ));
            assert!(matches!(
                repo.lookup_refinement(&f.corpus, &refinement.request).await,
                Err(MediaError::DiscoveryRetired(_))
            ));
            assert!(matches!(
                repo.lookup_comparison(&f.corpus, &comparison.request).await,
                Err(MediaError::DiscoveryRetired(_))
            ));
            assert!(matches!(
                f.repo
                    .create_from_proposal(
                        &f.corpus,
                        reviewed_creation(&p, vec![f.movies[0]])
                    )
                    .await,
                Err(MediaError::DiscoveryRetired(_))
            ));
            let after = stored_run(&pool, p.id).await;
            assert_eq!(
                after, before,
                "Retirement must preserve every stored/audit/accounting field"
            );
            let stored: Value = serde_json::from_str(&after).unwrap();
            assert_eq!(canonical_hash(&json!({
                "request": stored["request"], "proposal": stored["proposal"],
                "refinement": stored["refinement"], "comparison": stored["comparison"],
            })).unwrap(), historical_hash);
        }
    }
    // Absence of a completed proposal must not hide an incompatible reservation.
    let mut old_request = request;
    without_pipeline(&mut old_request, false);
    sqlx::query("UPDATE semantic_discovery_runs SET status='queued',request=$2,proposal=NULL,refinement=NULL,comparison=NULL WHERE id=$1")
        .bind(p.id).bind(old_request).execute(&pool).await.unwrap();
    let before = stored_run(&pool, p.id).await;
    assert!(matches!(
        repo.read(&f.corpus, p.id).await,
        Err(MediaError::DiscoveryRetired(_))
    ));
    assert_eq!(
        stored_run(&pool, p.id).await,
        before,
        "Do not cancel or release an unknown old reservation during a read"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn ownership_and_authority_precede_stored_contract_retirement(
    pool: PgPool,
) {
    let f = fixture(&pool).await;
    let other = fixture(&pool).await;
    // The second fixture changed the corpus; refresh the owner's actual grants.
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(f.owner)
        .await
        .unwrap();
    let repo = SemanticDiscoveryRepository::new(pool.clone());
    let id = Uuid::new_v4();
    let run = Uuid::new_v4();
    let request = policy().discovery;
    let mut raw = serde_json::to_value(&request).unwrap();
    without_pipeline(&mut raw, false);
    sqlx::query("INSERT INTO intelligence_runs(id,run_kind,status,user_id,finished_at) VALUES($1,'recommend','failed',$2,now())").bind(run).bind(f.owner).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO semantic_discovery_runs(id,run_id,owner_id,request_id,policy_revision,corpus_revision,request,status,reserved_tokens,server_id) VALUES($1,$2,$3,$4,$5,$6,$7,'failed',205000,$8)")
        .bind(id).bind(run).bind(f.owner).bind(request.request_id).bind(corpus.policy_revision()).bind(corpus.corpus_revision()).bind(raw).bind(corpus.server_id()).execute(&pool).await.unwrap();
    let other_corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(other.owner)
        .await
        .unwrap();
    assert!(matches!(
        repo.read(&other_corpus, id).await,
        Err(MediaError::NotFound(_))
    ));
    assert!(matches!(
        repo.operation(&other_corpus, request.request_id).await,
        Err(MediaError::NotFound(_))
    ));
    sqlx::query("UPDATE semantic_discovery_runs SET server_id=$2 WHERE id=$1")
        .bind(id)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .unwrap();
    let before = stored_run(&pool, id).await;
    assert!(matches!(
        repo.read(&corpus, id).await,
        Err(MediaError::Conflict(_))
    ));
    assert!(matches!(
        repo.lookup_request(&corpus, &request, false).await,
        Err(MediaError::Conflict(_))
    ));
    assert_eq!(stored_run(&pool, id).await, before);
    sqlx::query("UPDATE semantic_discovery_runs SET server_id=$2 WHERE id=$1")
        .bind(id)
        .bind(corpus.server_id())
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        repo.read(&corpus, id).await,
        Err(MediaError::DiscoveryRetired(_))
    ));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn incompatible_collection_policy_preserves_readable_members_pins_and_history(
    pool: PgPool,
) {
    let f = fixture(&pool).await;
    let version = accept(&f).await;
    let p = proposal(&pool, &f, version, &f.movies[..2]).await;
    let mut request = reviewed_creation(&p, vec![f.movies[1], f.movies[0]]);
    request.pinned_media_ids = vec![f.movies[0]];
    request.excluded_media_ids = vec![f.movies[2]];
    let created = f
        .repo
        .create_from_proposal(&f.corpus, request.clone())
        .await
        .unwrap();
    let original = f.repo.state(f.owner, created.collection_id).await.unwrap();
    let history = serde_json::to_value(
        f.repo
            .history(f.owner, created.collection_id, None)
            .await
            .unwrap(),
    )
    .unwrap();
    let mut old_policy = match &original.policy {
        LiveCollectionPolicyState::Configured { policy } => {
            serde_json::to_value(policy).unwrap()
        }
        _ => unreachable!(),
    };
    old_policy["automatic"] = json!(true);
    for null in [false, true] {
        without_pipeline(&mut old_policy["discovery"], null);
        sqlx::query("UPDATE live_collection_heads SET policy=$2,next_refresh_at=now()-interval '1 hour' WHERE collection_id=$1").bind(created.collection_id.0).bind(&old_policy).execute(&pool).await.unwrap();
        sqlx::query("UPDATE live_collection_policy_versions SET policy=$2 WHERE collection_id=$1 AND revision=1").bind(created.collection_id.0).bind(&old_policy).execute(&pool).await.unwrap();
        let before: String = sqlx::query_scalar("SELECT row_to_json(h)::text FROM live_collection_heads h WHERE collection_id=$1").bind(created.collection_id.0).fetch_one(&pool).await.unwrap();
        let state = f.repo.state(f.owner, created.collection_id).await.unwrap();
        assert!(matches!(
            state.policy,
            LiveCollectionPolicyState::ReconfigurationRequired
        ));
        assert_eq!(state.version, original.version);
        assert_eq!(state.members, original.members);
        assert_eq!(state.pinned, original.pinned);
        assert_eq!(state.excluded, original.excluded);
        assert_eq!(
            serde_json::to_value(
                f.repo
                    .history(f.owner, created.collection_id, None)
                    .await
                    .unwrap()
            )
            .unwrap(),
            history
        );
        assert!(matches!(
            f.repo
                .refresh_request(
                    &f.corpus,
                    created.collection_id,
                    RefreshLiveCollectionRequest {
                        request_id: Uuid::new_v4(),
                        expected: state.version
                    }
                )
                .await,
            Err(MediaError::DiscoveryRetired(_))
        ));
        assert!(matches!(
            f.repo
                .update_overlay(
                    &f.corpus,
                    created.collection_id,
                    overlay(
                        state.version,
                        f.movies[0],
                        LiveOverlayAction::Clear
                    )
                )
                .await,
            Err(MediaError::DiscoveryRetired(_))
        ));
        assert!(f.repo.claim_due().await.unwrap().is_none());
        let after: String = sqlx::query_scalar("SELECT row_to_json(h)::text FROM live_collection_heads h WHERE collection_id=$1").bind(created.collection_id.0).fetch_one(&pool).await.unwrap();
        assert_eq!(
            after, before,
            "Views and blocked dispatch must not rewrite the policy, overlays or lease"
        );
        let historical_policy: Value = sqlx::query_scalar("SELECT policy FROM live_collection_policy_versions WHERE collection_id=$1 AND revision=1").bind(created.collection_id.0).fetch_one(&pool).await.unwrap();
        assert_eq!(historical_policy, old_policy);
        let collection = PostgresCollectionRepository::new(pool.clone())
            .authorized(&f.corpus)
            .unwrap();
        let items = collection
            .list_collection_items(
                created.collection_id,
                ListCollectionItemsRequest::default(),
                CollectionReadMode::Normal,
            )
            .await
            .unwrap();
        assert_eq!(
            items
                .items
                .iter()
                .map(|item| item.media_id)
                .collect::<Vec<_>>(),
            request.reviewed_media_ids
        );
    }
    // Explicit manual replacement is a new policy version, not a backfill of
    // the unsupported historical policy or permission to dispatch inference.
    let revision: i64 = sqlx::query_scalar(
        "SELECT revision FROM collection_definitions WHERE id=$1",
    )
    .bind(created.collection_id.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    let replaced = f
        .repo
        .accept_policy(
            &f.corpus,
            created.collection_id,
            AcceptLivePolicyRequest {
                request_id: Uuid::new_v4(),
                expected: original.version,
                expected_collection_revision: revision,
                policy: policy(),
            },
        )
        .await
        .unwrap();
    assert_eq!(replaced.version.policy, original.version.policy + 1);
    let state = f.repo.state(f.owner, created.collection_id).await.unwrap();
    assert!(matches!(
        state.policy,
        LiveCollectionPolicyState::Configured { .. }
    ));
    assert_eq!(state.pinned, original.pinned);
    assert_eq!(state.excluded, original.excluded);
    assert_eq!(state.members, original.members);
    let historical_policy: Value = sqlx::query_scalar("SELECT policy FROM live_collection_policy_versions WHERE collection_id=$1 AND revision=1").bind(created.collection_id.0).fetch_one(&pool).await.unwrap();
    assert_eq!(
        historical_policy, old_policy,
        "Explicit replacement must retain the original policy version"
    );
    assert!(matches!(
        f.repo
            .refresh_request(
                &f.corpus,
                created.collection_id,
                RefreshLiveCollectionRequest {
                    request_id: Uuid::new_v4(),
                    expected: state.version
                }
            )
            .await,
        Err(MediaError::InvalidMedia(_))
    ));
    let mut automatic = policy();
    automatic.automatic = true;
    assert!(
        f.repo
            .accept_policy(
                &f.corpus,
                created.collection_id,
                AcceptLivePolicyRequest {
                    request_id: Uuid::new_v4(),
                    expected: state.version,
                    expected_collection_revision: revision + 1,
                    policy: automatic
                }
            )
            .await
            .is_err()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn incompatible_creation_receipt_is_retired_without_reinterpretation(
    pool: PgPool,
) {
    let f = fixture(&pool).await;
    let version = accept(&f).await;
    let p = proposal(&pool, &f, version, &f.movies[..1]).await;
    let request = reviewed_creation(&p, vec![f.movies[0]]);
    let created = f
        .repo
        .create_from_proposal(&f.corpus, request.clone())
        .await
        .unwrap();
    let payload: Value = sqlx::query_scalar("SELECT receipt FROM live_collection_creation_requests WHERE owner_id=$1 AND request_id=$2").bind(f.owner).bind(request.request_id).fetch_one(&pool).await.unwrap();
    for null in [false, true] {
        let mut old = payload.clone();
        without_pipeline(&mut old["rule"], null);
        sqlx::query("UPDATE live_collection_creation_requests SET receipt=$3 WHERE owner_id=$1 AND request_id=$2").bind(f.owner).bind(request.request_id).bind(&old).execute(&pool).await.unwrap();
        assert!(matches!(
            f.repo.read_creation(&f.corpus, request.request_id).await,
            Err(MediaError::DiscoveryRetired(_))
        ));
        assert!(matches!(
            f.repo
                .create_from_proposal(&f.corpus, request.clone())
                .await,
            Err(MediaError::DiscoveryRetired(_))
        ));
        let after: Value = sqlx::query_scalar("SELECT receipt FROM live_collection_creation_requests WHERE owner_id=$1 AND request_id=$2").bind(f.owner).bind(request.request_id).fetch_one(&pool).await.unwrap();
        assert_eq!(after, old);
        assert_eq!(
            f.repo
                .state(f.owner, created.collection_id)
                .await
                .unwrap()
                .members,
            vec![f.movies[0]]
        );
        let mut stale = old;
        stale["authority"]["server_id"] = json!(Uuid::new_v4());
        sqlx::query("UPDATE live_collection_creation_requests SET receipt=$3 WHERE owner_id=$1 AND request_id=$2").bind(f.owner).bind(request.request_id).bind(stale).execute(&pool).await.unwrap();
        assert!(matches!(
            f.repo.read_creation(&f.corpus, request.request_id).await,
            Err(MediaError::Conflict(_))
        ));
    }
}
