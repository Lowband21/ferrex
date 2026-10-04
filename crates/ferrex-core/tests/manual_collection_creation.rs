//! Lost-response recovery uses durable owner/request identity, never title matching.
use anyhow::Result;
use ferrex_core::api::types::collections::*;
use ferrex_core::database::{
    repositories::collections::PostgresCollectionRepository,
    repository_ports::collections::CollectionRepository,
};
use ferrex_core::error::MediaError;
use sqlx::PgPool;
use uuid::Uuid;

async fn owner(pool: &PgPool) -> Result<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO users (id, username, display_name) VALUES ($1, $2, 'Creation test')")
        .bind(id).bind(format!("create-{id}")).execute(pool).await?;
    Ok(id)
}
fn request() -> CreateManualCollectionOnceRequest {
    CreateManualCollectionOnceRequest {
        request_id: Uuid::new_v4(),
        collection: CreateCollectionRequest {
            title: "Strange company".into(),
            description: None,
            kind: Default::default(),
            source: Default::default(),
            owner: Default::default(),
            scope: Default::default(),
            visibility: Default::default(),
            presentation: Default::default(),
            media_scope: CollectionMediaScope::All,
            duplicate_policy: Default::default(),
            artwork: Default::default(),
            theme: Default::default(),
            provenance: None,
            rule: None,
        },
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn manual_create_once_replays_identity_and_current_detail(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let request = request();
    let first = repo
        .create_manual_collection_once(user, request.clone())
        .await?;
    let id = first.collection.summary.identity.id;
    assert!(!first.replayed);
    // Pretend first response was lost. Renaming elsewhere must not make recovery
    // title-match another collection or restore the original title/revision.
    repo.update_collection(
        id,
        UpdateCollectionRequest {
            title: Some("Renamed elsewhere".into()),
            expected_revision: Some(0),
            ..Default::default()
        },
    )
    .await?;
    let recovered = repo
        .create_manual_collection_once(user, request.clone())
        .await?;
    assert!(recovered.replayed);
    assert_eq!(recovered.request_id, request.request_id);
    assert_eq!(recovered.collection.summary.identity.id, id);
    assert_eq!(recovered.collection.summary.title, "Renamed elsewhere");
    assert_eq!(recovered.collection.summary.version.revision, 1);
    let mut changed = request.clone();
    changed.collection.title = "Different draft".into();
    assert!(matches!(
        repo.create_manual_collection_once(user, changed).await,
        Err(MediaError::Conflict(_))
    ));
    repo.archive_collection(
        id,
        ArchiveCollectionRequest {
            archived: true,
            expected_revision: Some(1),
            ..Default::default()
        },
        Some(user),
    )
    .await?;
    let archived = repo
        .create_manual_collection_once(user, request.clone())
        .await?;
    assert!(archived.collection.summary.timestamps.archived_at.is_some());
    // A deleted result leaves an immutable receipt. Recovery cannot create again.
    sqlx::query(
        "UPDATE collection_definitions SET deleted_at = NOW() WHERE id = $1",
    )
    .bind(id.to_uuid())
    .execute(&pool)
    .await?;
    assert!(matches!(
        repo.create_manual_collection_once(user, request.clone())
            .await,
        Err(MediaError::NotFound(_))
    ));
    let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM collection_creation_requests WHERE owner_id=$1 AND request_id=$2").bind(user).bind(request.request_id).fetch_one(&pool).await?;
    assert_eq!(receipts, 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn manual_create_once_concurrent_replay_and_owner_isolation(
    pool: PgPool,
) -> Result<()> {
    let a = owner(&pool).await?;
    let b = owner(&pool).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let request = request();
    let (left, right) = tokio::join!(
        repo.create_manual_collection_once(a, request.clone()),
        repo.create_manual_collection_once(a, request.clone())
    );
    let (left, right) = (left?, right?);
    assert_eq!(
        left.collection.summary.identity.id,
        right.collection.summary.identity.id
    );
    assert_ne!(left.replayed, right.replayed);
    // A delayed explicit-A request authenticated as B must not write as B.
    let mut explicit_a = request.clone();
    explicit_a.collection.owner = left.collection.summary.owner.clone();
    assert!(matches!(
        repo.create_manual_collection_once(b, explicit_a).await,
        Err(MediaError::InvalidMedia(_))
    ));
    let b_receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM collection_creation_requests WHERE owner_id=$1",
    )
    .bind(b)
    .fetch_one(&pool)
    .await?;
    let b_collections: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM collection_definitions WHERE owner_user_id=$1",
    )
    .bind(b)
    .fetch_one(&pool)
    .await?;
    assert_eq!((b_receipts, b_collections), (0, 0));
    // B can independently use the same UUID with its own/default owner, without
    // learning A's collection identity. Broader requested modes stay private/manual.
    let mut b_request = request.clone();
    b_request.collection.kind = CollectionKind::System;
    b_request.collection.visibility = CollectionVisibility::Public;
    let other = repo.create_manual_collection_once(b, b_request).await?;
    assert_ne!(
        other.collection.summary.identity.id,
        left.collection.summary.identity.id
    );
    assert_eq!(other.collection.summary.owner.user_id, Some(b));
    assert_eq!(other.collection.summary.kind, CollectionKind::Manual);
    assert_eq!(
        other.collection.summary.visibility,
        CollectionVisibility::Private
    );
    let mut same_title = request.clone();
    same_title.request_id = Uuid::new_v4();
    let distinct = repo.create_manual_collection_once(a, same_title).await?;
    assert_ne!(
        distinct.collection.summary.identity.id,
        left.collection.summary.identity.id
    );
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM collection_creation_requests")
            .fetch_one(&pool)
            .await?;
    assert_eq!(count, 3);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn manual_create_once_receipt_rolls_back_with_definition_failure(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let request = request();
    sqlx::raw_sql("CREATE FUNCTION reject_inline_create() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'injected definition failure'; END $$; CREATE TRIGGER reject_inline_create BEFORE INSERT ON collection_definitions FOR EACH ROW EXECUTE FUNCTION reject_inline_create();").execute(&pool).await?;
    assert!(
        repo.create_manual_collection_once(user, request.clone())
            .await
            .is_err()
    );
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM collection_creation_requests")
            .fetch_one(&pool)
            .await?;
    assert_eq!(count, 0, "receipt cannot commit without its definition");
    sqlx::query("DROP TRIGGER reject_inline_create ON collection_definitions")
        .execute(&pool)
        .await?;
    let successful = repo
        .create_manual_collection_once(user, request.clone())
        .await?;
    assert!(
        !successful.replayed,
        "rolled-back identity is available for its original request"
    );
    let replayed = repo.create_manual_collection_once(user, request).await?;
    assert_eq!(
        successful.collection.summary.identity.id,
        replayed.collection.summary.identity.id
    );
    Ok(())
}
