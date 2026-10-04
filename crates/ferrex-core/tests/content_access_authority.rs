//! Adversarial account-isolation and revocation tests against real PostgreSQL.
use chrono::{Duration, Utc};
use ferrex_core::{
    api::types::content_access::UpdateContentAccessRequest,
    database::{
        repositories::content_access::PostgresContentAccessRepository,
        repository_ports::content_access::ContentAccessRepository,
    },
    error::MediaError,
    infra::cache::ImageFileStore,
    types::{LibraryId, MediaID, MovieID},
};
use sqlx::PgPool;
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
    assert_eq!(repo.get_policy(child).await.unwrap().revision, 1);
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
    assert!(state.completed.contains(&public_id));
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
