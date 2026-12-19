//! Adversarial account-isolation and revocation tests against real PostgreSQL.
use chrono::{Duration, Utc};
use ferrex_core::{
    api::types::content_access::UpdateContentAccessRequest,
    database::{
        repositories::content_access::PostgresContentAccessRepository,
        repository_ports::content_access::{
            BlobAuthorization, ContentAccessRepository,
        },
    },
    domain::content_access::AuthorizedCorpus,
    error::MediaError,
    infra::cache::ImageFileStore,
    types::{LibraryId, MediaID, MovieID},
};
use ferrex_model::{EpisodeID, SeasonID, SeriesID};
use sqlx::PgPool;
use std::collections::HashSet;
use uuid::Uuid;

async fn user(pool: &PgPool, name: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,$2)")
        .bind(id)
        .bind(name)
        .execute(pool)
        .await
        .unwrap();
    id
}
async fn library(pool: &PgPool, name: &str) -> LibraryId {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY[$2])").bind(id).bind(name).execute(pool).await.unwrap();
    LibraryId(id)
}
async fn movie(
    pool: &PgPool,
    lib: LibraryId,
    name: &str,
    tmdb: i64,
) -> (MediaID, Uuid, Uuid, String) {
    let id = Uuid::new_v4();
    let file = Uuid::new_v4();
    let image = Uuid::new_v4();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,$4,10)").bind(file).bind(lib.0).bind(id).bind(format!("/fixtures/{name}.mkv")).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,$4,$5,1)").bind(id).bind(lib.0).bind(file).bind(tmdb).bind(name).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster',$2,$3,'movie',100,150,0,0)").bind(image).bind(format!("/{name}.jpg")).bind(id).execute(pool).await.unwrap();
    let integrity = format!("sha256-{name}");
    sqlx::query("INSERT INTO cached_images(image_id,image_variant,width,height,size_variant,cache_key,integrity,byte_len) VALUES($1,'poster',100,150,'original',$2,$3,20)").bind(image).bind(name).bind(&integrity).execute(pool).await.unwrap();
    (
        MediaID::Movie(MovieID(id)),
        file,
        image,
        ImageFileStore::token_from_integrity(&integrity),
    )
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn restrictions_block_guessed_ids_files_art_and_stale_capabilities(
    pool: PgPool,
) {
    let admin = user(&pool, "owner").await;
    let child = user(&pool, "restricted").await;
    let allowed = library(&pool, "allowed").await;
    let hidden = library(&pool, "hidden").await;
    let public = movie(&pool, allowed, "public", 1).await;
    let private = movie(&pool, hidden, "private", 2).await;
    let repo = PostgresContentAccessRepository::new(pool.clone());
    assert_eq!(
        repo.resolve_corpus(child)
            .await
            .unwrap()
            .library_ids()
            .len(),
        2,
        "Existing accounts retain all libraries"
    );
    repo.update_policy(
        child,
        admin,
        UpdateContentAccessRequest {
            expected_revision: 1,
            all_libraries: false,
            library_ids: vec![allowed],
        },
    )
    .await
    .unwrap();
    let corpus = repo.resolve_corpus(child).await.unwrap();
    assert_eq!(corpus.library_ids(), &[allowed]);
    assert!(corpus.intersect_libraries(&[hidden]).is_empty());
    let allowed_media = public.0;
    let allowed_file = public.1;
    for (item, should_allow) in [(public, true), (private, false)] {
        assert_eq!(
            repo.ensure_media_access(&corpus, item.0).await.unwrap(),
            should_allow
        );
        assert_eq!(
            repo.ensure_file_access(&corpus, item.1).await.unwrap(),
            should_allow
        );
        assert_eq!(
            repo.ensure_image_access(&corpus, item.2).await.unwrap(),
            should_allow
        );
        assert_eq!(
            repo.ensure_blob_access(&corpus, &item.3).await.unwrap(),
            should_allow
        );
    }
    let now = Utc::now();
    let snapshot = corpus.verification_snapshot(now);
    assert!(corpus.verifies_snapshot(&snapshot, now + Duration::hours(23)));
    assert!(!corpus.verifies_snapshot(&snapshot, now + Duration::hours(24)));
    let owner_corpus = repo.resolve_corpus(admin).await.unwrap();
    assert!(!owner_corpus.verifies_snapshot(&snapshot, now));
    let mut wrong_server = snapshot.clone();
    wrong_server.server_id = Uuid::new_v4();
    assert!(!corpus.verifies_snapshot(&wrong_server, now));
    let mut forged = snapshot.clone();
    forged.permitted_library_ids.push(hidden);
    assert!(!corpus.verifies_snapshot(&forged, now));
    repo.update_policy(
        child,
        admin,
        UpdateContentAccessRequest {
            expected_revision: 2,
            all_libraries: false,
            library_ids: vec![],
        },
    )
    .await
    .unwrap();
    let revoked = repo.resolve_corpus(child).await.unwrap();
    assert!(revoked.library_ids().is_empty());
    assert!(!revoked.verifies_snapshot(&snapshot, now));
    assert!(
        !repo
            .ensure_media_access(&corpus, allowed_media)
            .await
            .unwrap()
    );
    assert!(
        !repo
            .ensure_file_access(&corpus, allowed_file)
            .await
            .unwrap()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn policy_updates_are_atomic_concurrent_safe_and_membership_invalidates_snapshots(
    pool: PgPool,
) {
    let admin = user(&pool, "owner").await;
    let child = user(&pool, "child").await;
    let lib = library(&pool, "first").await;
    let repo = PostgresContentAccessRepository::new(pool.clone());
    let snapshot = repo
        .resolve_corpus(child)
        .await
        .unwrap()
        .verification_snapshot(Utc::now());
    library(&pool, "later").await;
    assert!(
        !repo
            .resolve_corpus(child)
            .await
            .unwrap()
            .verifies_snapshot(&snapshot, Utc::now())
    );
    let bad = repo
        .update_policy(
            child,
            admin,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: vec![lib, LibraryId(Uuid::new_v4())],
            },
        )
        .await;
    assert!(matches!(bad, Err(MediaError::InvalidMedia(_))));
    assert_eq!(repo.get_policy(child, child).await.unwrap().revision, 1);
    repo.update_policy(
        child,
        admin,
        UpdateContentAccessRequest {
            expected_revision: 1,
            all_libraries: false,
            library_ids: vec![lib, lib],
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        repo.update_policy(
            child,
            admin,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: true,
                library_ids: vec![]
            }
        )
        .await,
        Err(MediaError::Conflict(_))
    ));
    assert_eq!(
        repo.resolve_corpus(child).await.unwrap().library_ids(),
        &[lib]
    );
    sqlx::query("UPDATE users SET is_active=false WHERE id=$1")
        .bind(child)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        repo.resolve_corpus(child).await,
        Err(MediaError::NotFound(_))
    ));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn watch_history_and_resume_cards_never_reveal_hidden_library_media(
    pool: PgPool,
) {
    use ferrex_core::database::{
        repositories::watch_status::PostgresWatchStatusRepository,
        repository_ports::watch_status::WatchStatusRepository,
    };
    let admin = user(&pool, "owner").await;
    let account = user(&pool, "restricted").await;
    let allowed = library(&pool, "allowed").await;
    let hidden = library(&pool, "hidden").await;
    let (public, _, _, _) = movie(&pool, allowed, "public-watch", 41).await;
    let (private, _, _, _) = movie(&pool, hidden, "private-watch", 42).await;
    let public_id = match public {
        MediaID::Movie(id) => id.0,
        _ => unreachable!(),
    };
    let private_id = match private {
        MediaID::Movie(id) => id.0,
        _ => unreachable!(),
    };
    for id in [public_id, private_id] {
        sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,100,1000,1000,1000)").bind(account).bind(id).execute(&pool).await.unwrap();
    }
    // Completing a film retires its direct resume row. Use distinct films
    // for the completion history and the still-resumable progress above.
    let (MediaID::Movie(MovieID(public_done)), ..) =
        movie(&pool, allowed, "public-done", 43).await
    else {
        unreachable!()
    };
    let (MediaID::Movie(MovieID(private_done)), ..) =
        movie(&pool, hidden, "private-done", 44).await
    else {
        unreachable!()
    };
    for id in [public_done, private_done] {
        sqlx::query("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,0,1000)").bind(account).bind(id).execute(&pool).await.unwrap();
    }
    let authority = PostgresContentAccessRepository::new(pool.clone());
    authority
        .update_policy(
            account,
            admin,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: vec![allowed],
            },
        )
        .await
        .unwrap();
    let corpus = authority.resolve_corpus(account).await.unwrap();
    let watch = PostgresWatchStatusRepository::new(pool);
    let state = watch
        .get_user_watch_state_authorized(&corpus)
        .await
        .unwrap();
    assert_eq!(state.in_progress.len(), 1);
    assert!(state.in_progress.contains_key(&public_id));
    assert_eq!(state.completed.len(), 1);
    assert!(state.completed.contains(&public_done));
    let cards = watch
        .get_continue_watching_authorized(&corpus, 10)
        .await
        .unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].media_id, public_id);
    assert_eq!(cards[0].title, "public-watch");
    authority
        .update_policy(
            account,
            admin,
            UpdateContentAccessRequest {
                expected_revision: 2,
                all_libraries: false,
                library_ids: vec![],
            },
        )
        .await
        .unwrap();
    assert!(
        watch
            .get_user_watch_state_authorized(&corpus)
            .await
            .is_err()
    );
    let revoked = authority.resolve_corpus(account).await.unwrap();
    assert!(
        watch
            .get_user_watch_state_authorized(&revoked)
            .await
            .unwrap()
            .in_progress
            .is_empty()
    );
    assert!(
        watch
            .get_continue_watching_authorized(&revoked, 10)
            .await
            .unwrap()
            .is_empty()
    );
}

/// Series with one season and one episode. `season_library` and
/// `file_library` let a fixture break the library coherence the single-item
/// checks require.
async fn episode(
    pool: &PgPool,
    series_library: LibraryId,
    season_library: LibraryId,
    file_library: LibraryId,
    tmdb: i64,
) -> (MediaID, MediaID, MediaID) {
    let (series, season, episode, file) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,$3,'Batch series')").bind(series).bind(series_library.0).bind(tmdb).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO season_references(id,series_id,library_id,season_number,tmdb_series_id) VALUES($1,$2,$3,1,$4)").bind(season).bind(series).bind(season_library.0).bind(tmdb).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,$4,10)").bind(file).bind(file_library.0).bind(episode).bind(format!("/fixtures/{episode}.mkv")).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,1,$5)").bind(episode).bind(series).bind(season).bind(file).bind(tmdb).execute(pool).await.unwrap();
    (
        MediaID::Series(SeriesID(series)),
        MediaID::Season(SeasonID(season)),
        MediaID::Episode(EpisodeID(episode)),
    )
}

/// An attached custom upload readable by `owner` through a private collection.
async fn custom_artwork(pool: &PgPool, owner: Uuid) -> (Uuid, String) {
    let (collection, upload, iid) =
        (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let token = format!("{:064x}", iid.as_u128());
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,visibility,artwork) VALUES($1,$2,'Batch artwork','user',$3,'private',jsonb_build_object('presentation',jsonb_build_object('poster',jsonb_build_object('iid',$4::text))))")
        .bind(collection).bind(format!("batch-art:{collection}")).bind(owner).bind(iid).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO artwork_uploads(id,owner_id,iid,input_hash,token,jpeg,width,height,collection_id) VALUES($1,$2,$3,'batch',$4,$5,1,1,$6)")
        .bind(upload).bind(owner).bind(iid).bind(&token).bind(vec![0xFF_u8, 0xD8, 0xFF, 0xE0]).bind(collection).execute(pool).await.unwrap();
    (iid, token)
}

/// Both batch primitives must equal a loop over their single-item checks.
async fn batch_parity(
    repo: &PostgresContentAccessRepository,
    corpus: &AuthorizedCorpus,
    media: &[MediaID],
    images: &[Uuid],
) -> (HashSet<MediaID>, HashSet<Uuid>) {
    let mut media_loop = HashSet::new();
    for &id in media {
        if repo.ensure_media_access(corpus, id).await.unwrap() {
            media_loop.insert(id);
        }
    }
    let mut image_loop = HashSet::new();
    for &iid in images {
        if repo.ensure_image_access(corpus, iid).await.unwrap() {
            image_loop.insert(iid);
        }
    }
    let media_batch =
        repo.ensure_media_access_many(corpus, media).await.unwrap();
    let image_batch = repo.ensure_images_access(corpus, images).await.unwrap();
    assert_eq!(media_batch, media_loop);
    assert_eq!(image_batch, image_loop);
    (media_batch, image_batch)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn batched_authority_matches_single_item_checks_and_stale_corpora(
    pool: PgPool,
) {
    let admin = user(&pool, "owner").await;
    let child = user(&pool, "batched").await;
    let allowed = library(&pool, "allowed").await;
    let hidden = library(&pool, "hidden").await;
    let public = movie(&pool, allowed, "batch-public", 61).await;
    let private = movie(&pool, hidden, "batch-private", 62).await;
    let (series, season, episode_id) =
        episode(&pool, allowed, allowed, allowed, 63).await;
    let (hidden_series, hidden_season, hidden_episode) =
        episode(&pool, hidden, hidden, hidden, 64).await;
    // Season row in an allowed library under a hidden series.
    let (_, incoherent_season, _) =
        episode(&pool, hidden, allowed, hidden, 65).await;
    // Episode of an allowed series whose file lives in a hidden library.
    let (_, _, incoherent_episode) =
        episode(&pool, allowed, allowed, hidden, 66).await;
    let (artwork, artwork_token) = custom_artwork(&pool, child).await;
    let repo = PostgresContentAccessRepository::new(pool.clone());
    repo.update_policy(
        child,
        admin,
        UpdateContentAccessRequest {
            expected_revision: 1,
            all_libraries: false,
            library_ids: vec![allowed],
        },
    )
    .await
    .unwrap();
    let corpus = repo.resolve_corpus(child).await.unwrap();
    let unknown = MediaID::Movie(MovieID(Uuid::new_v4()));
    // A movie id presented as another kind is not that kind.
    let mismatched = MediaID::Series(SeriesID(*public.0.as_uuid()));
    let media = vec![
        public.0,
        private.0,
        series,
        season,
        episode_id,
        hidden_series,
        hidden_season,
        hidden_episode,
        incoherent_season,
        incoherent_episode,
        unknown,
        mismatched,
        public.0,
    ];
    let mut images =
        vec![public.2, private.2, Uuid::new_v4(), artwork, public.2];
    let (media_allowed, images_allowed) =
        batch_parity(&repo, &corpus, &media, &images).await;
    assert_eq!(
        media_allowed,
        HashSet::from([public.0, series, season, episode_id])
    );
    assert_eq!(images_allowed, HashSet::from([public.2, artwork]));
    // More than one statement chunk still yields the same set.
    images.extend((0..1100).map(|_| Uuid::new_v4()));
    images.push(private.2);
    assert_eq!(
        repo.ensure_images_access(&corpus, &images).await.unwrap(),
        HashSet::from([public.2, artwork])
    );
    assert!(
        repo.ensure_images_access(&corpus, &[])
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        repo.ensure_media_access_many(&corpus, &[])
            .await
            .unwrap()
            .is_empty()
    );
    // The single blob statement agrees with ensure_blob_access and keeps the
    // artwork-before-catalog precedence.
    let unknown_token = "0".repeat(64);
    for (token, expected) in [
        (public.3.as_str(), BlobAuthorization::Catalog),
        (private.3.as_str(), BlobAuthorization::Denied),
        (
            artwork_token.as_str(),
            BlobAuthorization::Artwork(vec![0xFF, 0xD8, 0xFF, 0xE0]),
        ),
        (unknown_token.as_str(), BlobAuthorization::Denied),
    ] {
        let decision = repo.authorize_blob(&corpus, token).await.unwrap();
        assert_eq!(
            decision != BlobAuthorization::Denied,
            repo.ensure_blob_access(&corpus, token).await.unwrap()
        );
        assert_eq!(decision, expected);
    }

    // A policy revision bump (same grants) makes the old corpus stale.
    repo.update_policy(
        child,
        admin,
        UpdateContentAccessRequest {
            expected_revision: 2,
            all_libraries: false,
            library_ids: vec![allowed],
        },
    )
    .await
    .unwrap();
    let (stale_media, stale_images) =
        batch_parity(&repo, &corpus, &media, &images[..5]).await;
    assert!(stale_media.is_empty() && stale_images.is_empty());
    for token in [public.3.as_str(), artwork_token.as_str()] {
        assert_eq!(
            repo.authorize_blob(&corpus, token).await.unwrap(),
            BlobAuthorization::Denied
        );
        assert!(!repo.ensure_blob_access(&corpus, token).await.unwrap());
    }
    let current = repo.resolve_corpus(child).await.unwrap();
    let (fresh_media, fresh_images) =
        batch_parity(&repo, &current, &media, &images[..5]).await;
    assert_eq!(fresh_media, media_allowed);
    assert_eq!(fresh_images, images_allowed);

    // Deactivating the account makes even a freshly resolved corpus stale.
    sqlx::query("UPDATE users SET is_active=false WHERE id=$1")
        .bind(child)
        .execute(&pool)
        .await
        .unwrap();
    let (inactive_media, inactive_images) =
        batch_parity(&repo, &current, &media, &images[..5]).await;
    assert!(inactive_media.is_empty() && inactive_images.is_empty());
    assert_eq!(
        repo.authorize_blob(&current, &public.3).await.unwrap(),
        BlobAuthorization::Denied
    );
}

// A second account has the broad default policy. A normal grant alone must
// not be enough to discover a private library, even after a policy edit.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn private_membership_intersects_policy_and_invalidates_cached_scopes(
    pool: PgPool,
) {
    let owner = user(&pool, "owner").await;
    let other = user(&pool, "viewer").await;
    let ordinary = library(&pool, "Movies").await;
    let private = LibraryId::new();
    let access = PostgresContentAccessRepository::new(pool.clone());

    let missing_owner = sqlx::query("INSERT INTO libraries(name,library_type,paths) VALUES('bad','personal_videos',ARRAY['/bad'])")
        .execute(&pool).await.unwrap_err();
    assert_eq!(
        missing_owner.as_database_error().unwrap().constraint(),
        Some("libraries_personal_owner")
    );
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,private_owner_id) VALUES($1,'home','personal_videos',ARRAY['/family'],$2)")
        .bind(private.0).bind(owner).execute(&pool).await.unwrap();

    use ferrex_core::database::{
        repositories::library::PostgresLibraryRepository,
        repository_ports::library::LibraryRepository,
    };
    let libraries = PostgresLibraryRepository::new(pool.clone());
    let viewer = access.resolve_corpus(other).await.unwrap();
    let admin = access.resolve_corpus(owner).await.unwrap();
    let private_root = libraries
        .catalog_directory(&admin)
        .await
        .unwrap()
        .into_iter()
        .find(|library| library.id == private)
        .unwrap();
    assert!(private_root.private);
    assert_eq!(
        private_root.family,
        ferrex_model::catalog::LibraryFamily::PersonalVideos
    );
    assert_eq!(libraries.catalog_directory(&viewer).await.unwrap().len(), 1);
    assert_eq!(
        libraries.video_references_in(&admin).await.unwrap().len(),
        1
    );
    assert!(libraries.get_library(private).await.unwrap().is_none());
    let can_read = |id: Uuid| {
        sqlx::query_scalar::<_, bool>(
            "SELECT content_account_can_read_library($1,$2)",
        )
        .bind(id)
        .bind(private.0)
        .fetch_one(&pool)
    };
    assert!(can_read(owner).await.unwrap());
    assert!(!can_read(other).await.unwrap());
    assert!(access.can_read_all_libraries(owner).await.unwrap());
    assert!(!access.can_read_all_libraries(other).await.unwrap());
    assert_eq!(
        access.resolve_corpus(other).await.unwrap().library_ids(),
        &[ordinary]
    );
    assert!(
        access
            .resolve_corpus(owner)
            .await
            .unwrap()
            .permits_library(private)
    );

    access
        .update_policy(
            other,
            owner,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: vec![ordinary, private],
            },
        )
        .await
        .unwrap();
    assert!(!can_read(other).await.unwrap());
    // The general policy API must not reveal a private ID to a reviewer
    // outside the audience, or let a hidden grant be overwritten.
    let reviewer = user(&pool, "reviewer").await;
    let saved = access.get_policy(other, owner).await.unwrap();
    assert!(saved.library_ids.contains(&private));
    assert!(access.get_policy(other, reviewer).await.is_err());
    let update = |revision, ids| UpdateContentAccessRequest {
        expected_revision: revision,
        all_libraries: false,
        library_ids: ids,
    };
    assert!(
        access
            .update_policy(
                other,
                reviewer,
                update(saved.revision, vec![ordinary])
            )
            .await
            .is_err()
    );
    assert!(
        access
            .update_policy(reviewer, reviewer, update(1, vec![private]))
            .await
            .is_err()
    );
    assert_eq!(
        access.get_policy(other, owner).await.unwrap().revision,
        saved.revision
    );
    let pair = sqlx::query("INSERT INTO private_library_members(library_id,owner_id,account_id) VALUES($1,$2,$3)")
        .bind(private.0).bind(owner).bind(other).execute(&pool).await.unwrap();
    assert_eq!(pair.rows_affected(), 1);
    assert!(can_read(other).await.unwrap());
    let shared = access.resolve_corpus(other).await.unwrap();
    assert!(shared.permits_library(private));
    assert!(!access.can_read_all_libraries(other).await.unwrap());
    let timestamp = Utc::now();
    let snapshot = shared.verification_snapshot(timestamp);
    sqlx::query("DELETE FROM private_library_members WHERE library_id=$1 AND account_id=$2")
        .bind(private.0).bind(other).execute(&pool).await.unwrap();
    let revoked = access.resolve_corpus(other).await.unwrap();
    assert!(!revoked.verifies_snapshot(&snapshot, timestamp));
    assert_eq!(revoked.library_ids(), &[ordinary]);
    assert!(!can_read(other).await.unwrap());
    assert!(sqlx::query("UPDATE libraries SET library_type='music', private_owner_id=NULL WHERE id=$1")
        .bind(private.0).execute(&pool).await.is_err());
}
