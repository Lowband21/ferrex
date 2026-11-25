//! PostgreSQL acceptance of durable live state, stale workers and scoped reads.
use ferrex_core::{
    api::types::{collections::*, live_collections::*, semantic_discovery::*},
    database::{
        repositories::{
            collections::PostgresCollectionRepository,
            content_access::PostgresContentAccessRepository,
            live_collections::LiveCollectionRepository,
            semantic_discovery::SemanticDiscoveryRepository,
        },
        repository_ports::{
            collections::{CollectionReadMode, CollectionRepository},
            content_access::ContentAccessRepository,
        },
    },
    domain::content_access::AuthorizedCorpus,
    error::MediaError,
};
use ferrex_model::{LibraryId, MediaID, MovieID};
use sqlx::PgPool;
use uuid::Uuid;

#[path = "live_collections/stored_contracts.rs"]
mod stored_contracts;

struct Fixture {
    owner: Uuid,
    library: Uuid,
    hidden: Uuid,
    id: CollectionId,
    corpus: AuthorizedCorpus,
    movies: Vec<MediaID>,
    repo: LiveCollectionRepository,
}
async fn fixture(pool: &PgPool) -> Fixture {
    let owner = Uuid::new_v4();
    let library = Uuid::new_v4();
    let hidden = Uuid::new_v4();
    let id = CollectionId(Uuid::new_v4());
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Live fixture')").bind(owner).bind(format!("live-{owner}")).execute(pool).await.unwrap();
    for lib in [library, hidden] {
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY['/tmp'])").bind(lib).bind(lib.to_string()).execute(pool).await.unwrap();
    }
    let mut movies = vec![];
    for n in 0..4i64 {
        let movie = Uuid::new_v4();
        let file = Uuid::new_v4();
        let lib = if n == 3 { hidden } else { library };
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,'movie',$4,$4,100,true)").bind(file).bind(lib).bind(movie).bind(format!("/tmp/{movie}.mkv")).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,$4,$5,1)").bind(movie).bind(lib).bind(file).bind(100+n).bind(format!("Film {n}")).execute(pool).await.unwrap();
        let image = Uuid::new_v4();
        sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster',$2,$3,'movie',600,900,0,0)").bind(image).bind(format!("/{image}.jpg")).bind(movie).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,release_date,overview,runtime,primary_poster_image_id) VALUES($1,$2,1,$3,$4,'2024-01-01','A catalog drama',90,$5)").bind(movie).bind(lib).bind(100+n).bind(format!("Film {n}")).bind(image).execute(pool).await.unwrap();
        movies.push(MediaID::Movie(MovieID(movie)));
    }
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility) VALUES($1,$2,'Live fixture','user',$3,'manual','manual','private')").bind(id.0).bind(id.stable_key()).bind(owner).execute(pool).await.unwrap();
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(owner)
        .await
        .unwrap();
    Fixture {
        owner,
        library,
        hidden,
        id,
        corpus,
        movies,
        repo: LiveCollectionRepository::new(pool.clone()),
    }
}
fn policy() -> LiveCollectionPolicy {
    LiveCollectionPolicy {
        discovery: DiscoveryRequest {
            pipeline: DiscoveryPipelineOptions::default(),
            request_id: Uuid::new_v4(),
            prompt: "Strange company, warm but not sentimental".into(),
            library_ids: vec![],
            filters: Default::default(),
            reference_media_ids: vec![],
            pinned_media_ids: vec![],
            target_count: 3,
            use_watch_history: false,
            language: None,
        },
        refresh_interval_minutes: 60,
        automatic: false,
    }
}
async fn accept(f: &Fixture) -> LiveCollectionVersion {
    f.repo
        .accept_policy(
            &f.corpus,
            f.id,
            AcceptLivePolicyRequest {
                request_id: Uuid::new_v4(),
                expected: Default::default(),
                expected_collection_revision: 0,
                policy: policy(),
            },
        )
        .await
        .unwrap()
        .version
}
async fn proposal(
    pool: &PgPool,
    f: &Fixture,
    version: LiveCollectionVersion,
    ids: &[MediaID],
) -> DiscoveryProposal {
    // Stage a completed provider result for commit-contract checks. Public
    // refresh is budget-gated and never dispatches a model in these fixtures.
    let state = f.repo.state(f.owner, f.id).await.unwrap();
    assert_eq!(state.version, version);
    let LiveCollectionPolicyState::Configured { policy } = state.policy else {
        panic!("Fixture must have an explicit current policy");
    };
    let mut request = policy.discovery;
    request.request_id = Uuid::new_v4();
    request.pinned_media_ids = state.pinned;
    for excluded in state.excluded {
        if !request.filters.exclude_media_ids.contains(&excluded) {
            request.filters.exclude_media_ids.push(excluded);
        }
    }
    let repo = SemanticDiscoveryRepository::new(pool.clone());
    let mut candidates: Vec<_> = repo
        .evidence_for_ids(&f.corpus, &[], ids, false)
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.evidence)
        .collect();
    for (i, e) in candidates.iter_mut().enumerate() {
        e.reference = format!("E{i}");
    }
    let proposal = DiscoveryProposal {
        query_plan: None,
        evaluation: None,
        eligibility: None,
        selection_contract_version: None,
        id: Uuid::new_v4(),
        run_id: Uuid::new_v4(),
        owner_id: f.owner,
        server_id: f.corpus.server_id(),
        policy_revision: f.corpus.policy_revision(),
        corpus_revision: f.corpus.corpus_revision(),
        request,
        candidates: candidates.clone(),
        reference_context: vec![],
        coverage: DiscoveryCoverage {
            scanned_works: 4,
            eligible_works: 4,
            candidate_works: candidates.len(),
            complete: true,
        },
        choices: candidates
            .iter()
            .map(|e| DiscoveryChoice {
                selection_rationale: None,
                uncertain: None,
                media_id: e.metadata.media_id,
                title: e.metadata.title.clone(),
                evidence_reference: e.reference.clone(),
                facts: vec![],
                card: None,
                interpretation: "Fixture interpretation".into(),
            })
            .collect(),
        notices: vec![],
        model: NEMOTRON_MODEL.into(),
    };
    sqlx::query("INSERT INTO intelligence_runs(id,run_kind,status,user_id,started_at,finished_at) VALUES($1,'recommend','succeeded',$2,now(),now())").bind(proposal.run_id).bind(f.owner).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO semantic_discovery_runs(id,run_id,owner_id,request_id,policy_revision,corpus_revision,request,status,reserved_tokens,proposal,server_id) VALUES($1,$2,$3,$4,$5,$6,$7,'succeeded',0,$8,$9)").bind(proposal.id).bind(proposal.run_id).bind(f.owner).bind(proposal.request.request_id).bind(proposal.policy_revision).bind(proposal.corpus_revision).bind(serde_json::to_value(&proposal.request).unwrap()).bind(serde_json::to_value(&proposal).unwrap()).bind(proposal.server_id).execute(pool).await.unwrap();
    proposal
}
fn overlay(
    version: LiveCollectionVersion,
    media_id: MediaID,
    action: LiveOverlayAction,
) -> UpdateLiveOverlayRequest {
    UpdateLiveOverlayRequest {
        request_id: Uuid::new_v4(),
        expected: version,
        media_id,
        action,
        expected_collection_revision: None,
    }
}

fn reviewed_creation(
    p: &DiscoveryProposal,
    members: Vec<MediaID>,
) -> CreateLiveCollectionFromProposalRequest {
    let rule = DiscoveryRule::from_request(&p.request);
    CreateLiveCollectionFromProposalRequest {
        evidence_revision: None,
        request_id: Uuid::new_v4(),
        authority: DiscoveryAuthority {
            owner_id: p.owner_id,
            server_id: p.server_id,
            policy_revision: p.policy_revision,
            corpus_revision: p.corpus_revision,
        },
        proposal_id: p.id,
        proposal_revision:
            ferrex_core::application::discovery_refinement::proposal_revision(
                p, &rule,
            )
            .unwrap(),
        reviewed_media_ids: members,
        rule,
        title: "Reviewed exact collection".into(),
        refresh_interval_minutes: 60,
        automatic: false,
        pinned_media_ids: vec![],
        excluded_media_ids: vec![],
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reviewed_creation_is_atomic_exact_and_replayable_even_after_deletion(
    pool: PgPool,
) {
    let f = fixture(&pool).await;
    let version = accept(&f).await;
    let p = proposal(&pool, &f, version, &f.movies[..3]).await;
    let mut request = reviewed_creation(&p, vec![f.movies[1], f.movies[0]]);
    request.pinned_media_ids = vec![f.movies[0]];
    request.excluded_media_ids = vec![f.movies[2]];
    let (a, b) = tokio::join!(
        f.repo.create_from_proposal(&f.corpus, request.clone()),
        f.repo.create_from_proposal(&f.corpus, request.clone())
    );
    let a = a.unwrap();
    let b = b.unwrap();
    assert_eq!(a.collection_id, b.collection_id);
    assert_ne!(a.replayed, b.replayed);
    assert_ne!(a.collection_id, f.id);
    assert_eq!(a.members, request.reviewed_media_ids);
    assert_eq!(a.pinned, vec![f.movies[0]]);
    let state = f.repo.state(f.owner, a.collection_id).await.unwrap();
    assert_eq!(state.members, request.reviewed_media_ids);
    assert_eq!(state.pinned, request.pinned_media_ids);
    let LiveCollectionPolicyState::Configured { policy } = state.policy else {
        panic!("Newly saved policy must be configured");
    };
    assert!(policy.discovery.pinned_media_ids.is_empty());
    let generated: serde_json::Value = sqlx::query_scalar("SELECT generated_members FROM live_collection_heads WHERE collection_id=$1").bind(a.collection_id.0).fetch_one(&pool).await.unwrap();
    assert_eq!(generated, serde_json::to_value(vec![f.movies[1]]).unwrap());
    let projection: Vec<Uuid> = sqlx::query_scalar("SELECT media_id FROM collection_manual_memberships WHERE collection_id=$1 ORDER BY position_key").bind(a.collection_id.0).fetch_all(&pool).await.unwrap();
    assert_eq!(
        projection,
        vec![*f.movies[1].as_uuid(), *f.movies[0].as_uuid()]
    );
    assert_eq!(
        f.repo
            .read_creation(&f.corpus, request.request_id)
            .await
            .unwrap()
            .members,
        request.reviewed_media_ids
    );
    let mut mismatch = request.clone();
    mismatch.reviewed_media_ids.reverse();
    assert!(matches!(
        f.repo.create_from_proposal(&f.corpus, mismatch).await,
        Err(MediaError::Conflict(_))
    ));
    // Soft deletion is the public deletion contract; retained receipt cannot resurrect it.
    sqlx::query(
        "UPDATE collection_definitions SET deleted_at=now() WHERE id=$1",
    )
    .bind(a.collection_id.0)
    .execute(&pool)
    .await
    .unwrap();
    let deleted = f
        .repo
        .create_from_proposal(&f.corpus, request.clone())
        .await
        .unwrap();
    assert!(deleted.replayed && !deleted.collection_available);
    assert_eq!(deleted.collection_id, a.collection_id);
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM live_collection_creation_requests WHERE owner_id=$1").bind(f.owner).fetch_one(&pool).await.unwrap(), 1);
    assert!(
        f.repo
            .state(f.owner, f.id)
            .await
            .unwrap()
            .members
            .is_empty()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reviewed_creation_rolls_back_and_rejects_forged_or_stale_review(
    pool: PgPool,
) {
    let f = fixture(&pool).await;
    let version = accept(&f).await;
    let p = proposal(&pool, &f, version, &f.movies[..2]).await;
    let request = reviewed_creation(&p, vec![f.movies[0]]);
    let mut forged = request.clone();
    forged.rule.prompt = "Different accepted intent".into();
    assert!(matches!(
        f.repo.create_from_proposal(&f.corpus, forged).await,
        Err(MediaError::Conflict(_))
    ));
    let mut unreviewed = request.clone();
    unreviewed.reviewed_media_ids = vec![f.movies[2]];
    assert!(matches!(
        f.repo.create_from_proposal(&f.corpus, unreviewed).await,
        Err(MediaError::Conflict(_))
    ));
    sqlx::raw_sql("CREATE FUNCTION fail_reviewed_projection() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture projection failure'; END $$; CREATE TRIGGER fail_reviewed_projection BEFORE INSERT ON collection_manual_memberships FOR EACH ROW EXECUTE FUNCTION fail_reviewed_projection();").execute(&pool).await.unwrap();
    assert!(
        f.repo
            .create_from_proposal(&f.corpus, request.clone())
            .await
            .is_err()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_definitions WHERE owner_user_id=$1"
        )
        .bind(f.owner)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );
    assert!(matches!(
        f.repo.read_creation(&f.corpus, request.request_id).await,
        Err(MediaError::NotFound(_))
    ));
    sqlx::query("DROP TRIGGER fail_reviewed_projection ON collection_manual_memberships").execute(&pool).await.unwrap();
    // An in-flight metadata writer must finish before acceptance validates evidence.
    let mut writer = pool.begin().await.unwrap();
    sqlx::query("UPDATE movie_metadata SET overview='Changed after review' WHERE movie_id=$1").bind(f.movies[0].as_uuid()).execute(&mut *writer).await.unwrap();
    let repo = f.repo.clone();
    let corpus = f.corpus.clone();
    let r = request.clone();
    let creating =
        tokio::spawn(
            async move { repo.create_from_proposal(&corpus, r).await },
        );
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert!(!creating.is_finished());
    writer.commit().await.unwrap();
    assert!(matches!(
        creating.await.unwrap(),
        Err(MediaError::Conflict(_))
    ));
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM live_collection_creation_requests WHERE owner_id=$1").bind(f.owner).fetch_one(&pool).await.unwrap(), 0);
    sqlx::query("UPDATE movie_metadata SET overview='A catalog drama' WHERE movie_id=$1").bind(f.movies[0].as_uuid()).execute(&pool).await.unwrap();
    let created = f
        .repo
        .create_from_proposal(&f.corpus, request.clone())
        .await
        .unwrap();
    assert!(!created.replayed);
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(f.owner).execute(&pool).await.unwrap();
    assert!(matches!(
        f.repo
            .create_from_proposal(&f.corpus, request.clone())
            .await,
        Err(MediaError::Conflict(_))
    ));
    let fresh = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(f.owner)
        .await
        .unwrap();
    assert!(matches!(
        f.repo.read_creation(&fresh, request.request_id).await,
        Err(MediaError::Conflict(_))
    ));
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn pins_exclusions_undo_replay_and_projection_are_atomic(pool: PgPool) {
    let f = fixture(&pool).await;
    let version = accept(&f).await;
    let p = proposal(&pool, &f, version, &f.movies[..2]).await;
    let refresh = f
        .repo
        .commit_refresh(&f.corpus, f.id, Uuid::new_v4(), version, &p, None)
        .await
        .unwrap();
    // Saving an already generated title is an explicit pin; undo preserves its
    // generated membership. A new pin is removed by undo until selected later.
    let pin = f
        .repo
        .legacy_overlay(&f.corpus, f.id, 2, f.movies[0], LiveOverlayAction::Pin)
        .await
        .unwrap();
    let replay = f
        .repo
        .legacy_overlay(&f.corpus, f.id, 2, f.movies[0], LiveOverlayAction::Pin)
        .await
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.version, pin.version);
    let clear = f
        .repo
        .legacy_overlay(
            &f.corpus,
            f.id,
            3,
            f.movies[0],
            LiveOverlayAction::Clear,
        )
        .await
        .unwrap();
    let state = f.repo.state(f.owner, f.id).await.unwrap();
    assert!(state.pinned.is_empty());
    assert!(state.members.contains(&f.movies[0]));
    let pinned = f
        .repo
        .update_overlay(
            &f.corpus,
            f.id,
            overlay(clear.version, f.movies[2], LiveOverlayAction::Pin),
        )
        .await
        .unwrap();
    let excluded = f
        .repo
        .update_overlay(
            &f.corpus,
            f.id,
            overlay(pinned.version, f.movies[2], LiveOverlayAction::Exclude),
        )
        .await
        .unwrap();
    let state = f.repo.state(f.owner, f.id).await.unwrap();
    assert!(!state.pinned.contains(&f.movies[2]));
    assert!(!state.members.contains(&f.movies[2]));
    assert!(state.excluded.contains(&f.movies[2]));
    assert!(matches!(
        f.repo
            .commit_refresh(
                &f.corpus,
                f.id,
                Uuid::new_v4(),
                refresh.version,
                &p,
                None
            )
            .await,
        Err(MediaError::Conflict(_))
    ));
    // Old manual SQL paths cannot bypass the live projection lock.
    let bypass = sqlx::query(
        "DELETE FROM collection_manual_memberships WHERE collection_id=$1",
    )
    .bind(f.id.0)
    .execute(&pool)
    .await;
    assert!(bypass.is_err());
    let detail = PostgresCollectionRepository::new(pool.clone())
        .get_collection_detail(
            f.id,
            Default::default(),
            CollectionReadMode::Normal,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.summary.version.revision, 6);
    assert_eq!(
        detail.summary.version.etag,
        Some(format!("collection:{}:v6", f.id))
    );
    let count:i64=sqlx::query_scalar("SELECT COUNT(*) FROM live_collection_overlay_versions WHERE collection_id=$1").bind(f.id.0).fetch_one(&pool).await.unwrap();
    assert_eq!(count, 5);
    assert_eq!(excluded.version.overlay, 4);
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn delayed_refresh_rechecks_metadata_and_atomic_job_outcome(
    pool: PgPool,
) {
    let f = fixture(&pool).await;
    let version = accept(&f).await;
    let p = proposal(&pool, &f, version, &f.movies[..1]).await;
    let request = Uuid::new_v4();
    f.repo
        .record_job(
            f.owner,
            &LiveRefreshJob {
                request_id: request,
                collection_id: f.id,
                expected: version,
                proposal_id: p.id,
                run_id: p.run_id,
                lease_id: None,
                status: "running".into(),
                error: None,
            },
        )
        .await
        .unwrap();
    sqlx::query("UPDATE movie_metadata SET overview='Changed evidence' WHERE movie_id=$1").bind(f.movies[0].as_uuid()).execute(&pool).await.unwrap();
    assert!(matches!(
        f.repo
            .commit_refresh(&f.corpus, f.id, request, version, &p, None)
            .await,
        Err(MediaError::Conflict(_))
    ));
    assert!(
        f.repo
            .state(f.owner, f.id)
            .await
            .unwrap()
            .members
            .is_empty()
    );
    sqlx::query("UPDATE movie_metadata SET overview='A catalog drama' WHERE movie_id=$1").bind(f.movies[0].as_uuid()).execute(&pool).await.unwrap();
    let committed = f
        .repo
        .commit_refresh(&f.corpus, f.id, request, version, &p, None)
        .await
        .unwrap();
    f.repo.finish_job(f.owner, request, false).await.unwrap();
    assert_eq!(
        f.repo
            .refresh_job(f.owner, request)
            .await
            .unwrap()
            .unwrap()
            .status,
        "succeeded"
    );
    assert!(
        f.repo
            .commit_refresh(&f.corpus, f.id, request, version, &p, None)
            .await
            .unwrap()
            .replayed
    );
    assert_eq!(
        f.repo.state(f.owner, f.id).await.unwrap().version,
        committed.version
    );
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn lease_fencing_archive_and_authority_reject_stale_workers(
    pool: PgPool,
) {
    let f = fixture(&pool).await;
    let version = accept(&f).await;
    // Seed an already-issued lease to verify delayed-worker fencing. Automatic
    // dispatch is disabled; a current server must not create a new lease.
    assert!(f.repo.claim_due().await.unwrap().is_none());
    let lease = Uuid::new_v4();
    sqlx::query("UPDATE live_collection_heads SET lease_id=$2,lease_until=now()+interval '5 minutes' WHERE collection_id=$1").bind(f.id.0).bind(lease).execute(&pool).await.unwrap();
    let p = proposal(&pool, &f, version, &f.movies[..1]).await;
    sqlx::query("UPDATE live_collection_heads SET lease_until=now()-interval '1 second' WHERE collection_id=$1").bind(f.id.0).execute(&pool).await.unwrap();
    let new_lease = Uuid::new_v4();
    sqlx::query("UPDATE live_collection_heads SET lease_id=$2,lease_until=now()+interval '5 minutes' WHERE collection_id=$1").bind(f.id.0).bind(new_lease).execute(&pool).await.unwrap();
    assert_ne!(new_lease, lease);
    assert!(matches!(
        f.repo
            .commit_refresh(
                &f.corpus,
                f.id,
                Uuid::new_v4(),
                version,
                &p,
                Some(lease)
            )
            .await,
        Err(MediaError::Conflict(_))
    ));
    f.repo.defer_lease(f.id, lease).await.unwrap();
    let actual: Option<Uuid> = sqlx::query_scalar(
        "SELECT lease_id FROM live_collection_heads WHERE collection_id=$1",
    )
    .bind(f.id.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(actual, Some(new_lease));
    sqlx::query("UPDATE users SET is_active=false WHERE id=$1")
        .bind(f.owner)
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        f.repo
            .commit_refresh(
                &f.corpus,
                f.id,
                Uuid::new_v4(),
                version,
                &p,
                Some(new_lease)
            )
            .await
            .is_err()
    );
    sqlx::query("UPDATE users SET is_active=true WHERE id=$1")
        .bind(f.owner)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(f.owner).execute(&pool).await.unwrap();
    assert!(matches!(
        f.repo
            .commit_refresh(
                &f.corpus,
                f.id,
                Uuid::new_v4(),
                version,
                &p,
                Some(new_lease)
            )
            .await,
        Err(MediaError::Conflict(_))
    ));
    f.repo.defer_lease(f.id, new_lease).await.unwrap();
    sqlx::query(
        "UPDATE collection_definitions SET archived_at=now() WHERE id=$1",
    )
    .bind(f.id.0)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE live_collection_heads SET next_refresh_at=now() WHERE collection_id=$1").bind(f.id.0).execute(&pool).await.unwrap();
    assert!(f.repo.claim_due().await.unwrap().is_none());
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn accepted_policy_bounds_history_cursor_and_authorized_projection(
    pool: PgPool,
) {
    let f = fixture(&pool).await;
    let mut invalid = policy();
    invalid.discovery.prompt = "x".repeat(2049);
    assert!(
        f.repo
            .accept_policy(
                &f.corpus,
                f.id,
                AcceptLivePolicyRequest {
                    request_id: Uuid::new_v4(),
                    expected: Default::default(),
                    expected_collection_revision: 0,
                    policy: invalid
                }
            )
            .await
            .is_err()
    );
    let version = accept(&f).await;
    let p = proposal(&pool, &f, version, &[f.movies[0], f.movies[3]]).await;
    f.repo
        .commit_refresh(&f.corpus, f.id, Uuid::new_v4(), version, &p, None)
        .await
        .unwrap();
    // Shared timestamps still paginate every receipt exactly once.
    let template = serde_json::to_value(
        &f.repo.history(f.owner, f.id, None).await.unwrap().entries[0].receipt,
    )
    .unwrap();
    for _ in 0..105 {
        let request = Uuid::new_v4();
        let mut receipt = template.clone();
        receipt["request_id"] = serde_json::json!(request);
        sqlx::query("INSERT INTO live_collection_receipts(owner_id,request_id,collection_id,payload_hash,receipt,created_at) VALUES($1,$2,$3,'fixture',$4,'2026-01-01')").bind(f.owner).bind(request).bind(f.id.0).bind(receipt).execute(&pool).await.unwrap();
    }
    let first = f.repo.history(f.owner, f.id, None).await.unwrap();
    assert_eq!(first.entries.len(), 100);
    let second = f
        .repo
        .history(f.owner, f.id, first.next_cursor)
        .await
        .unwrap();
    assert_eq!(second.entries.len(), 7);
    assert!(second.next_cursor.is_none());
    assert!(first.entries.iter().all(|a| {
        second
            .entries
            .iter()
            .all(|b| a.receipt.request_id != b.receipt.request_id)
    }));
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(f.owner).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(f.owner).bind(f.library).execute(&pool).await.unwrap();
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(f.owner)
        .await
        .unwrap();
    assert!(!corpus.permits_library(LibraryId(f.hidden)));
    let scoped = PostgresCollectionRepository::new(pool.clone())
        .authorized(&corpus)
        .unwrap();
    let items = scoped
        .list_collection_items(
            f.id,
            ListCollectionItemsRequest::default(),
            CollectionReadMode::Normal,
        )
        .await
        .unwrap();
    assert_eq!(items.page.total, 1);
    assert_eq!(items.items.len(), 1);
    assert_eq!(items.items[0].media_id, f.movies[0]);
    let detail = scoped
        .get_collection_detail(
            f.id,
            GetCollectionDetailRequest {
                include_items_preview: true,
                ..Default::default()
            },
            CollectionReadMode::Normal,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.items_preview.len(), 1);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn refresh_waits_for_inflight_metadata_write_then_revalidates(
    pool: PgPool,
) {
    let f = fixture(&pool).await;
    let version = accept(&f).await;
    let p = proposal(&pool, &f, version, &f.movies[..1]).await;
    let mut writer = pool.begin().await.unwrap();
    sqlx::query("UPDATE movie_metadata SET overview='New evidence before commit' WHERE movie_id=$1").bind(f.movies[0].as_uuid()).execute(&mut *writer).await.unwrap();
    let repository = f.repo.clone();
    let corpus = f.corpus.clone();
    let id = f.id;
    let commit = tokio::spawn(async move {
        repository
            .commit_refresh(&corpus, id, Uuid::new_v4(), version, &p, None)
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    assert!(
        !commit.is_finished(),
        "Refresh must wait for the metadata writer before taking its validation snapshot"
    );
    writer.commit().await.unwrap();
    assert!(matches!(
        commit.await.unwrap(),
        Err(MediaError::Conflict(_))
    ));
    assert!(
        f.repo
            .state(f.owner, f.id)
            .await
            .unwrap()
            .members
            .is_empty()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn policy_refinement_immediately_removes_hard_violations_and_cannot_resurrect_them(
    pool: PgPool,
) {
    let f = fixture(&pool).await;
    let version = accept(&f).await;
    let p = proposal(&pool, &f, version, &f.movies[..3]).await;
    let refreshed = f
        .repo
        .commit_refresh(&f.corpus, f.id, Uuid::new_v4(), version, &p, None)
        .await
        .unwrap();
    let mut next = policy();
    next.discovery.filters.exclude_media_ids = vec![f.movies[1]];
    next.discovery.target_count = 1;
    let accepted = f
        .repo
        .accept_policy(
            &f.corpus,
            f.id,
            AcceptLivePolicyRequest {
                request_id: Uuid::new_v4(),
                expected: refreshed.version,
                expected_collection_revision: 2,
                policy: next,
            },
        )
        .await
        .unwrap();
    assert_eq!(accepted.removed.len(), 2);
    let state = f.repo.state(f.owner, f.id).await.unwrap();
    assert_eq!(state.members.len(), 1);
    assert!(!state.members.contains(&f.movies[1]));
    let result = f
        .repo
        .update_overlay(
            &f.corpus,
            f.id,
            overlay(accepted.version, f.movies[1], LiveOverlayAction::Pin),
        )
        .await;
    assert!(result.is_err(), "A Save cannot override an exact exclusion");
    let cleared = f
        .repo
        .update_overlay(
            &f.corpus,
            f.id,
            overlay(accepted.version, f.movies[2], LiveOverlayAction::Clear),
        )
        .await
        .unwrap();
    let state = f.repo.state(f.owner, f.id).await.unwrap();
    assert_eq!(state.members.len(), 1);
    assert!(!state.members.contains(&f.movies[1]));
    assert_eq!(state.version, cleared.version);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn staged_live_edits_keep_overlays_and_saved_survivor_order_across_refresh(
    pool: PgPool,
) {
    use ferrex_core::api::types::collection_authoring::*;
    let f = fixture(&pool).await;
    let version = accept(&f).await;
    let p = proposal(&pool, &f, version, &f.movies[..2]).await;
    f.repo
        .commit_refresh(&f.corpus, f.id, Uuid::now_v7(), version, &p, None)
        .await
        .unwrap();
    let single = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await
        .unwrap();
    let author = PostgresCollectionRepository::new(single.clone());
    let request_for =
        |s: &CollectionEditableSnapshot| SaveCollectionEditsRequest {
            schema_version: 1,
            operation_id: Uuid::now_v7(),
            expected: CollectionEditVersion::Live {
                definition_revision: s.state.definition_revision,
                version: s.observation.live_version.unwrap(),
            },
            expected_observation: s.observation.clone(),
            title: None,
            duplicate_policy: None,
            edits: vec![],
            order: None,
            live_order_intent: None,
        };
    let initial = author
        .collection_editable_snapshot(f.owner, f.id)
        .await
        .unwrap();
    let mut request = request_for(&initial);
    request.title = Some("Ordered live".into());
    request.edits = vec![CollectionEdit::Add {
        client_key: "pin".into(),
        media_id: f.movies[2],
        title_override: None,
    }];
    request.order = Some(vec![
        CollectionEditKey::Added {
            client_key: "pin".into(),
        },
        CollectionEditKey::Existing {
            item_key: initial
                .items
                .iter()
                .find(|v| v.media_id == Some(f.movies[1]))
                .unwrap()
                .item_key
                .clone(),
        },
        CollectionEditKey::Existing {
            item_key: initial
                .items
                .iter()
                .find(|v| v.media_id == Some(f.movies[0]))
                .unwrap()
                .item_key
                .clone(),
        },
    ]);
    let mut invalid = request.clone();
    invalid.order.as_mut().unwrap().pop();
    assert!(
        author
            .save_collection_edits(f.owner, f.id, invalid)
            .await
            .is_err()
    );
    assert_eq!(
        author
            .collection_editable_snapshot(f.owner, f.id)
            .await
            .unwrap()
            .observation,
        initial.observation
    );
    sqlx::raw_sql("CREATE FUNCTION reject_live_atomic_fixture() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.title='Fail live publication' THEN RAISE EXCEPTION 'fixture late live failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER reject_live_atomic_fixture BEFORE UPDATE ON collection_definitions FOR EACH ROW EXECUTE FUNCTION reject_live_atomic_fixture();").execute(&pool).await.unwrap();
    let mut late = request.clone();
    late.title = Some("Fail live publication".into());
    assert!(
        author
            .save_collection_edits(f.owner, f.id, late)
            .await
            .is_err()
    );
    assert_eq!(
        author
            .collection_editable_snapshot(f.owner, f.id)
            .await
            .unwrap()
            .observation,
        initial.observation
    );
    assert_eq!(
        f.repo.state(f.owner, f.id).await.unwrap().version,
        initial.observation.live_version.unwrap()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM live_collection_order_versions WHERE collection_id=$1"
        )
        .bind(f.id.0)
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );
    let ack = author
        .save_collection_edits(f.owner, f.id, request.clone())
        .await
        .unwrap();
    assert!(ack.live_version.is_some());
    assert_eq!(ack.outcomes[0].status, "pinned");
    assert!(
        author
            .save_collection_edits(f.owner, f.id, request.clone())
            .await
            .unwrap()
            .replayed
    );
    request.operation_id = Uuid::now_v7();
    assert!(
        author
            .save_collection_edits(f.owner, f.id, request)
            .await
            .is_err()
    );
    let state = f.repo.state(f.owner, f.id).await.unwrap();
    assert_eq!(state.pinned, vec![f.movies[2]]);
    assert_eq!(state.members, vec![f.movies[2], f.movies[1], f.movies[0]]);
    let s = author
        .collection_editable_snapshot(f.owner, f.id)
        .await
        .unwrap();
    let mut remove = request_for(&s);
    remove.edits = vec![CollectionEdit::Remove {
        item_key: s.items[2].item_key.clone(),
    }];
    author
        .save_collection_edits(f.owner, f.id, remove)
        .await
        .unwrap();
    let state = f.repo.state(f.owner, f.id).await.unwrap();
    assert!(state.excluded.contains(&f.movies[0]));
    assert!(!state.members.contains(&f.movies[0]));
    let s = author
        .collection_editable_snapshot(f.owner, f.id)
        .await
        .unwrap();
    let mut clear = request_for(&s);
    clear.edits = vec![CollectionEdit::ClearOverlay {
        media_id: f.movies[0],
    }];
    author
        .save_collection_edits(f.owner, f.id, clear)
        .await
        .unwrap();
    let state = f.repo.state(f.owner, f.id).await.unwrap();
    assert!(!state.excluded.contains(&f.movies[0]));
    assert_eq!(state.members, vec![f.movies[2], f.movies[1], f.movies[0]]);
    // The original overlay writer must honor saved order too.
    f.repo
        .update_overlay(
            &f.corpus,
            f.id,
            UpdateLiveOverlayRequest {
                request_id: Uuid::now_v7(),
                expected: state.version,
                expected_collection_revision: None,
                media_id: f.movies[0],
                action: LiveOverlayAction::Pin,
            },
        )
        .await
        .unwrap();
    let state = f.repo.state(f.owner, f.id).await.unwrap();
    assert_eq!(state.members, vec![f.movies[2], f.movies[1], f.movies[0]]);
    // This is a persisted, deterministic proposal fixture, never a provider call.
    let p = proposal(
        &pool,
        &f,
        state.version,
        &[f.movies[2], f.movies[0], f.movies[3]],
    )
    .await;
    f.repo
        .commit_refresh(
            &f.corpus,
            f.id,
            Uuid::now_v7(),
            state.version,
            &p,
            None,
        )
        .await
        .unwrap();
    let final_state = f.repo.state(f.owner, f.id).await.unwrap();
    assert_eq!(
        final_state.members,
        vec![f.movies[2], f.movies[0], f.movies[3]]
    );
    let s = author
        .collection_editable_snapshot(f.owner, f.id)
        .await
        .unwrap();
    assert_eq!(
        s.items
            .iter()
            .map(|v| v.media_id.unwrap())
            .collect::<Vec<_>>(),
        final_state.members
    );
    let CollectionAuthoringDefinition::Live { order, .. } = s.state.definition
    else {
        panic!("live owner lost")
    };
    assert_eq!(order, final_state.members);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM live_collection_order_versions WHERE collection_id=$1"
        )
        .bind(f.id.0)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );
    single.close().await;
}

fn intent_request(
    s: &ferrex_core::api::types::collection_authoring::CollectionEditableSnapshot,
) -> ferrex_core::api::types::collection_authoring::SaveCollectionEditsRequest {
    use ferrex_core::api::types::collection_authoring::*;
    SaveCollectionEditsRequest {
        schema_version: 1,
        operation_id: Uuid::now_v7(),
        expected: CollectionEditVersion::Live {
            definition_revision: s.state.definition_revision,
            version: s.observation.live_version.unwrap(),
        },
        expected_observation: s.observation.clone(),
        title: None,
        duplicate_policy: None,
        edits: vec![],
        order: None,
        live_order_intent: None,
    }
}
fn rank(
    s: &ferrex_core::api::types::collection_authoring::CollectionEditableSnapshot,
    ids: &[MediaID],
) -> Vec<ferrex_core::api::types::collection_authoring::CollectionEditKey> {
    use ferrex_core::api::types::collection_authoring::CollectionEditKey;
    ids.iter()
        .map(|id| CollectionEditKey::Existing {
            item_key: s
                .items
                .iter()
                .find(|m| m.media_id == Some(*id))
                .unwrap()
                .item_key
                .clone(),
        })
        .collect()
}
async fn intent_fixture(
    pool: &PgPool,
) -> (
    Fixture,
    ferrex_core::api::types::collection_authoring::CollectionEditableSnapshot,
) {
    let f = fixture(pool).await;
    let version = accept(&f).await;
    let generated = [f.movies[0], f.movies[1], f.movies[3]];
    let mut p = proposal(pool, &f, version, &generated).await;
    // The shared fixture's evidence arrives in database order; pin the stored
    // selector choices to this example's explicit G=[A,B,D] order.
    p.choices.sort_by_key(|choice| {
        generated
            .iter()
            .position(|id| *id == choice.media_id)
            .unwrap()
    });
    sqlx::query("UPDATE semantic_discovery_runs SET proposal=$2 WHERE id=$1")
        .bind(p.id)
        .bind(serde_json::to_value(&p).unwrap())
        .execute(pool)
        .await
        .unwrap();
    f.repo
        .commit_refresh(&f.corpus, f.id, Uuid::now_v7(), version, &p, None)
        .await
        .unwrap();
    let state = f.repo.state(f.owner, f.id).await.unwrap();
    f.repo
        .update_overlay(
            &f.corpus,
            f.id,
            UpdateLiveOverlayRequest {
                request_id: Uuid::now_v7(),
                expected: state.version,
                expected_collection_revision: None,
                media_id: f.movies[2],
                action: LiveOverlayAction::Pin,
            },
        )
        .await
        .unwrap();
    let author = PostgresCollectionRepository::new(pool.clone());
    let s = author
        .collection_editable_snapshot(f.owner, f.id)
        .await
        .unwrap();
    let mut r = intent_request(&s);
    r.order = Some(rank(&s, &[f.movies[1], f.movies[2], f.movies[0]]));
    author
        .save_collection_edits(f.owner, f.id, r)
        .await
        .unwrap();
    let s = author
        .collection_editable_snapshot(f.owner, f.id)
        .await
        .unwrap();
    (f, s)
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn live_order_intent_mixed_sequences_append_capacity_replacements(
    pool: PgPool,
) {
    use ferrex_core::api::types::collection_authoring::*;
    for case in 0..6 {
        let (f, s) = intent_fixture(&pool).await;
        let a = f.movies[0];
        let b = f.movies[1];
        let c = f.movies[2];
        let d = f.movies[3];
        let remove_b = CollectionEdit::Remove {
            item_key: s
                .items
                .iter()
                .find(|m| m.media_id == Some(b))
                .unwrap()
                .item_key
                .clone(),
        };
        let clear_b = CollectionEdit::ClearOverlay { media_id: b };
        let clear_c = CollectionEdit::ClearOverlay { media_id: c };
        let pin = |id| CollectionEdit::Add {
            client_key: "pin".into(),
            media_id: id,
            title_override: None,
        };
        let (edits, ranking, want) = match case {
            0 => (vec![remove_b], vec![a, c], vec![a, c, d]),
            1 => (vec![clear_c], vec![a, b, c], vec![a, b, d]),
            2 => (vec![remove_b, clear_b], vec![a, c, b], vec![a, c, b]),
            3 => (vec![clear_b, remove_b], vec![a, c, b], vec![a, c, d]),
            4 => (vec![pin(b)], vec![a, c, b], vec![a, c, b]),
            _ => (vec![clear_c, pin(c)], vec![b, c, a], vec![b, c, a]),
        };
        let author = PostgresCollectionRepository::new(pool.clone());
        let mut r = intent_request(&s);
        r.edits = edits;
        r.title = Some(format!("Ranked {case}"));
        r.live_order_intent = Some(LiveOrderIntent::SurvivorsThenAppendV1 {
            keys: rank(&s, &ranking),
        });
        let ack = author
            .save_collection_edits(f.owner, f.id, r.clone())
            .await
            .unwrap();
        let after = author
            .collection_editable_snapshot(f.owner, f.id)
            .await
            .unwrap();
        assert_eq!(
            after
                .items
                .iter()
                .map(|m| m.media_id.unwrap())
                .collect::<Vec<_>>(),
            want,
            "case {case}"
        );
        assert_eq!(after.state.title, format!("Ranked {case}"));
        assert_eq!(after.observation.live_version, ack.live_version);
        assert_eq!(
            after.observation.ordered_membership_hash,
            ack.membership_hash
        );
        assert_eq!(after.observation.member_count, ack.member_count);
        let stored:serde_json::Value=sqlx::query_scalar("SELECT ordered_members FROM live_collection_order_versions WHERE collection_id=$1 AND overlay_revision=$2").bind(f.id.0).bind(ack.live_version.unwrap().overlay).fetch_one(&pool).await.unwrap();
        assert_eq!(stored, serde_json::to_value(&want).unwrap());
        assert!(
            author
                .save_collection_edits(f.owner, f.id, r)
                .await
                .unwrap()
                .replayed
        );
    }
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn live_order_intent_aliases_validate_before_pruning_and_rollback(
    pool: PgPool,
) {
    use ferrex_core::api::types::collection_authoring::*;
    let (f, s) = intent_fixture(&pool).await;
    let author = PostgresCollectionRepository::new(pool.clone());
    let a = f.movies[0];
    let b = f.movies[1];
    let c = f.movies[2];
    let d = f.movies[3];
    let add = |client: &str, media| CollectionEdit::Add {
        client_key: client.into(),
        media_id: media,
        title_override: None,
    };
    let alias = |client: &str| CollectionEditKey::Added {
        client_key: client.into(),
    };
    let base = rank(&s, &[b, a, c]);
    let mut bads = vec![];
    let mut unknown = base.clone();
    unknown.push(alias("never-added"));
    bads.push((vec![], unknown, "unknown_key"));
    let mut unknown = base.clone();
    unknown.push(CollectionEditKey::Existing {
        item_key: CollectionMemberKey::new("not-original"),
    });
    bads.push((vec![], unknown, "unknown_key"));
    let mut duplicate = base.clone();
    duplicate.push(alias("same-b"));
    bads.push((vec![add("same-b", b)], duplicate, "duplicate"));
    bads.push((vec![], rank(&s, &[a, c]), "missing_survivor"));
    bads.push((vec![add("d", d)], base.clone(), "missing_survivor"));
    // D is known through Add, but absent after Clear and capacity truncation.
    // Duplicate aliases must still fail before pruning D from the ranking.
    let mut duplicate = base.clone();
    duplicate.extend([alias("d1"), alias("d2")]);
    bads.push((
        vec![
            add("d1", d),
            add("d2", d),
            CollectionEdit::ClearOverlay { media_id: d },
        ],
        duplicate,
        "duplicate",
    ));
    // A forged alias is not accepted as an Existing reference, even if it is
    // the correct opaque key of a title newly pinned within this batch.
    let d_key = CollectionMemberKey::new(
        ferrex_core::application::lab_selection::canonical_hash(&(
            "collection-edit-key-v1",
            f.id,
            CollectionMemberKey::for_media(&d),
        ))
        .unwrap(),
    );
    let mut unknown = base.clone();
    unknown.push(CollectionEditKey::Existing { item_key: d_key });
    bads.push((vec![add("d", d)], unknown, "unknown_key"));
    for (edits, keys, reason) in bads {
        let mut r = intent_request(&s);
        r.edits = edits;
        r.title = Some("Must roll back".into());
        r.live_order_intent =
            Some(LiveOrderIntent::SurvivorsThenAppendV1 { keys });
        let op = r.operation_id;
        assert!(
            author
                .save_collection_edits(f.owner, f.id, r)
                .await
                .unwrap_err()
                .to_string()
                .contains(reason)
        );
        assert_eq!(
            author
                .collection_editable_snapshot(f.owner, f.id)
                .await
                .unwrap()
                .observation,
            s.observation
        );
        assert!(
            author
                .collection_authoring_operation(f.owner, op)
                .await
                .is_err()
        );
    }
    // Deliberately ranked known D survives; evicted B is valid then pruned.
    let mut r = intent_request(&s);
    r.edits = vec![add("d", d)];
    let mut keys = rank(&s, &[b, a, c]);
    keys.insert(2, alias("d"));
    r.live_order_intent = Some(LiveOrderIntent::SurvivorsThenAppendV1 { keys });
    author
        .save_collection_edits(f.owner, f.id, r)
        .await
        .unwrap();
    assert_eq!(
        f.repo.state(f.owner, f.id).await.unwrap().members,
        vec![a, d, c]
    );
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn live_order_intent_cleared_add_scope_drift_and_restricted_state(
    pool: PgPool,
) {
    use ferrex_core::api::types::collection_authoring::*;
    let (f, s) = intent_fixture(&pool).await;
    let author = PostgresCollectionRepository::new(pool.clone());
    // X has an available identity but is not in the generated baseline.
    let x = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,'movie',$4,'x.mkv',100,true)").bind(file).bind(f.library).bind(x).bind(format!("/tmp/{x}.mkv")).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,99999,'X',1)").bind(x).bind(f.library).bind(file).execute(&pool).await.unwrap();
    let x = MediaID::Movie(MovieID(x));
    let mut r = intent_request(&s);
    r.edits = vec![
        CollectionEdit::Add {
            client_key: "x".into(),
            media_id: x,
            title_override: None,
        },
        CollectionEdit::ClearOverlay { media_id: x },
    ];
    let mut keys = rank(&s, &[f.movies[0], f.movies[2], f.movies[1]]);
    keys.insert(
        1,
        CollectionEditKey::Added {
            client_key: "x".into(),
        },
    );
    r.live_order_intent = Some(LiveOrderIntent::SurvivorsThenAppendV1 { keys });
    let ack = author
        .save_collection_edits(f.owner, f.id, r.clone())
        .await
        .unwrap();
    assert_eq!(ack.outcomes.len(), 2);
    assert_eq!(
        f.repo.state(f.owner, f.id).await.unwrap().members,
        vec![f.movies[0], f.movies[2], f.movies[1]]
    );
    // A later real overlay publication fences the stale source; original replay
    // still returns the original receipt without applying its ranking again.
    let current = f.repo.state(f.owner, f.id).await.unwrap();
    f.repo
        .update_overlay(
            &f.corpus,
            f.id,
            UpdateLiveOverlayRequest {
                request_id: Uuid::now_v7(),
                expected: current.version,
                expected_collection_revision: None,
                media_id: f.movies[0],
                action: LiveOverlayAction::Exclude,
            },
        )
        .await
        .unwrap();
    let later = f.repo.state(f.owner, f.id).await.unwrap();
    assert_eq!(
        author
            .save_collection_edits(f.owner, f.id, r.clone())
            .await
            .unwrap()
            .membership_hash,
        ack.membership_hash
    );
    assert_eq!(
        f.repo.state(f.owner, f.id).await.unwrap().version,
        later.version
    );
    r.operation_id = Uuid::now_v7();
    assert!(
        author
            .save_collection_edits(f.owner, f.id, r)
            .await
            .unwrap_err()
            .to_string()
            .contains("observation_changed")
    );
    // Start independently: D is an undisclosed generated replacement. Restrict
    // access to D's library while preserving every published original identity.
    let (f, s) = intent_fixture(&pool).await;
    let access = PostgresContentAccessRepository::new(pool.clone());
    access
        .update_policy(
            f.owner,
            f.owner,
            ferrex_core::api::types::content_access::UpdateContentAccessRequest {
                expected_revision: f.corpus.policy_revision(),
                all_libraries: false,
                library_ids: vec![LibraryId(f.library)],
            },
        )
        .await
        .unwrap();
    let mut stale = intent_request(&s);
    stale.live_order_intent = Some(LiveOrderIntent::SurvivorsThenAppendV1 {
        keys: rank(&s, &[f.movies[0], f.movies[2], f.movies[1]]),
    });
    assert!(
        author
            .save_collection_edits(f.owner, f.id, stale)
            .await
            .is_err()
    );
    let current = author
        .collection_editable_snapshot(f.owner, f.id)
        .await
        .unwrap();
    assert!(matches!(
        current.state.definition,
        CollectionAuthoringDefinition::Live { .. }
    ));
    let mut r = intent_request(&current);
    r.edits = vec![CollectionEdit::Remove {
        item_key: current
            .items
            .iter()
            .find(|m| m.media_id == Some(f.movies[1]))
            .unwrap()
            .item_key
            .clone(),
    }];
    r.live_order_intent = Some(LiveOrderIntent::SurvivorsThenAppendV1 {
        keys: rank(&current, &[f.movies[0], f.movies[2]]),
    });
    author
        .save_collection_edits(f.owner, f.id, r)
        .await
        .unwrap();
    assert_eq!(
        f.repo.state(f.owner, f.id).await.unwrap().members,
        vec![f.movies[0], f.movies[2]]
    );
    // A published restricted identity yields opaque editable keys but the new
    // intent mode must explicitly refuse LiveRestricted on the server.
    let (f, _) = intent_fixture(&pool).await;
    let state = f.repo.state(f.owner, f.id).await.unwrap();
    f.repo
        .update_overlay(
            &f.corpus,
            f.id,
            UpdateLiveOverlayRequest {
                request_id: Uuid::now_v7(),
                expected: state.version,
                expected_collection_revision: None,
                media_id: f.movies[3],
                action: LiveOverlayAction::Pin,
            },
        )
        .await
        .unwrap();
    access
        .update_policy(
            f.owner,
            f.owner,
            ferrex_core::api::types::content_access::UpdateContentAccessRequest {
                expected_revision: f.corpus.policy_revision(),
                all_libraries: false,
                library_ids: vec![LibraryId(f.library)],
            },
        )
        .await
        .unwrap();
    let restricted = author
        .collection_editable_snapshot(f.owner, f.id)
        .await
        .unwrap();
    assert!(matches!(
        restricted.state.definition,
        CollectionAuthoringDefinition::LiveRestricted { .. }
    ));
    let mut r = intent_request(&restricted);
    r.live_order_intent = Some(LiveOrderIntent::SurvivorsThenAppendV1 {
        keys: restricted
            .items
            .iter()
            .map(|m| CollectionEditKey::Existing {
                item_key: m.item_key.clone(),
            })
            .collect(),
    });
    assert!(
        author
            .save_collection_edits(f.owner, f.id, r)
            .await
            .unwrap_err()
            .to_string()
            .contains("intent_unsupported")
    );
    assert_eq!(
        author
            .collection_editable_snapshot(f.owner, f.id)
            .await
            .unwrap()
            .observation,
        restricted.observation
    );
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn live_order_intent_late_publication_failure_and_legacy_order_stay_atomic(
    pool: PgPool,
) {
    use ferrex_core::api::types::collection_authoring::*;
    let (f, s) = intent_fixture(&pool).await;
    let author = PostgresCollectionRepository::new(pool.clone());
    let mut r = intent_request(&s);
    r.edits = vec![CollectionEdit::Remove {
        item_key: s
            .items
            .iter()
            .find(|m| m.media_id == Some(f.movies[1]))
            .unwrap()
            .item_key
            .clone(),
    }];
    // Today's complete order cannot omit the undisclosed replacement D.
    r.order = Some(rank(&s, &[f.movies[0], f.movies[2]]));
    assert!(
        author
            .save_collection_edits(f.owner, f.id, r.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("order_not_complete")
    );
    r.live_order_intent = Some(LiveOrderIntent::SurvivorsThenAppendV1 {
        keys: rank(&s, &[f.movies[0], f.movies[2]]),
    });
    assert!(
        author
            .save_collection_edits(f.owner, f.id, r.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("order_modes_conflict")
    );
    r.order = None;
    r.title = Some("Late failure".into());
    let before_orders = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM live_collection_order_versions WHERE collection_id=$1",
    )
    .bind(f.id.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::raw_sql("CREATE FUNCTION fail_intent_receipt() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture final receipt failure'; END $$; CREATE TRIGGER fail_intent_receipt BEFORE INSERT ON collection_authoring_operations FOR EACH ROW EXECUTE FUNCTION fail_intent_receipt();").execute(&pool).await.unwrap();
    assert!(
        author
            .save_collection_edits(f.owner, f.id, r.clone())
            .await
            .is_err()
    );
    assert_eq!(
        author
            .collection_editable_snapshot(f.owner, f.id)
            .await
            .unwrap()
            .observation,
        s.observation
    );
    assert_eq!(
        author
            .collection_editable_snapshot(f.owner, f.id)
            .await
            .unwrap()
            .state
            .title,
        s.state.title
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM live_collection_order_versions WHERE collection_id=$1"
        )
        .bind(f.id.0)
        .fetch_one(&pool)
        .await
        .unwrap(),
        before_orders
    );
    assert!(
        author
            .collection_authoring_operation(f.owner, r.operation_id)
            .await
            .is_err()
    );
    sqlx::raw_sql(
        "DROP TRIGGER fail_intent_receipt ON collection_authoring_operations",
    )
    .execute(&pool)
    .await
    .unwrap();
    author
        .save_collection_edits(f.owner, f.id, r)
        .await
        .unwrap();
}
