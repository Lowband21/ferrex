use anyhow::Result;
use axum::Router;
use axum::http::StatusCode;
use axum_test::TestServer;
use ferrex_core::api::routes::{utils::replace_param, v1};
use ferrex_core::api::types::collections::*;
use ferrex_core::types::{MediaID, MovieID};
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use sqlx::PgPool;
use std::net::SocketAddr;
use tempfile::TempDir;
use uuid::Uuid;

mod common;
use common::build_test_app_with_hooks;

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

async fn build_server(pool: PgPool) -> Result<(TestServer, AppState, TempDir)> {
    let app = build_test_app_with_hooks(pool, &NoopStartupHooks).await?;
    let (router, state, tempdir) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let make_service =
        router.into_make_service_with_connect_info::<SocketAddr>();
    let server = TestServer::builder()
        .http_transport()
        .build(make_service)
        .map_err(|err| anyhow::anyhow!(err.to_string()))?;
    Ok((server, state, tempdir))
}

async fn register_named_user(
    server: &TestServer,
    state: &AppState,
    username: &str,
) -> Result<(Uuid, String)> {
    common::create_test_account(server, state, username).await
}

async fn register_user(
    server: &TestServer,
    state: &AppState,
) -> Result<String> {
    let (_, token) =
        register_named_user(server, state, "collection_route_user").await?;
    Ok(token)
}

async fn grant_admin(state: &AppState, user_id: Uuid) -> Result<()> {
    let roles = state.unit_of_work().rbac.get_all_roles().await?;
    let admin_role = roles
        .into_iter()
        .find(|role| role.name == "admin")
        .expect("admin role is seeded");
    state
        .unit_of_work()
        .rbac
        .assign_user_role(user_id, admin_role.id, user_id)
        .await?;
    Ok(())
}

async fn seed_movie(
    pool: &PgPool,
    movie_id: Uuid,
    file_id: Uuid,
    tmdb_id: i64,
    title: &str,
    is_available: bool,
) -> Result<Uuid> {
    let library_id = Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa")?;

    sqlx::query(
        r#"
        INSERT INTO libraries (id, name, library_type, paths)
        VALUES ($1, 'collection routes', 'movies', ARRAY['/tmp'])
        ON CONFLICT (id) DO NOTHING
        "#,
    )
    .bind(library_id)
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO media_files (
            id, library_id, media_id, media_type, file_path, filename,
            file_size, is_available, tombstone_reason
        ) VALUES ($1, $2, $3, 'movie', $4, $5, 123, $6, $7)
        "#,
    )
    .bind(file_id)
    .bind(library_id)
    .bind(movie_id)
    .bind(format!("/tmp/{file_id}.mkv"))
    .bind(format!("{file_id}.mkv"))
    .bind(is_available)
    .bind((!is_available).then_some("QA tombstone"))
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO movie_references (id, library_id, file_id, tmdb_id, title, batch_id)
        VALUES ($1, $2, $3, $4, $5, 1)
        "#,
    )
    .bind(movie_id)
    .bind(library_id)
    .bind(file_id)
    .bind(tmdb_id)
    .bind(title)
    .execute(pool)
    .await?;

    Ok(movie_id)
}

async fn insert_preserved_tombstoned_member(
    pool: &PgPool,
    collection_id: Uuid,
    movie_id: Uuid,
    title: &str,
    position: u32,
) -> Result<()> {
    let media_id = MediaID::Movie(MovieID(movie_id));
    let item_key = CollectionMemberKey::for_media(&media_id);
    sqlx::query(
        r#"
        INSERT INTO collection_manual_memberships (
            collection_id,
            item_key,
            media_type,
            media_id,
            title_snapshot,
            position_key,
            availability_status,
            availability_reason,
            availability_checked_at
        ) VALUES (
            $1, $2, 'movie', $3, $4, ($5::text)::numeric,
            'tombstoned', 'QA tombstone', NOW()
        )
        "#,
    )
    .bind(collection_id)
    .bind(item_key.as_str())
    .bind(movie_id)
    .bind(title)
    .bind(position.to_string())
    .execute(pool)
    .await?;
    Ok(())
}

fn manual_collection_request(title: &str) -> CreateCollectionRequest {
    CreateCollectionRequest {
        title: title.to_string(),
        description: Some("Route parity collection".to_string()),
        kind: CollectionKind::Manual,
        source: CollectionSource::Manual,
        owner: CollectionOwner::default(),
        scope: CollectionScope::User,
        visibility: CollectionVisibility::Private,
        presentation: CollectionPresentationMode::Grid,
        media_scope: CollectionMediaScope::All,
        duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
        artwork: Default::default(),
        theme: Default::default(),
        provenance: None,
        rule: None,
    }
}

fn owned_manual_collection_request(
    title: &str,
    owner_id: Uuid,
    visibility: CollectionVisibility,
) -> CreateCollectionRequest {
    let mut request = manual_collection_request(title);
    request.owner = CollectionOwner {
        owner_type: CollectionOwnerType::User,
        user_id: Some(owner_id),
        device_id: None,
        display_name: Some(format!("owner-{owner_id}")),
    };
    request.visibility = visibility;
    request
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn collection_routes_enforce_auth_and_cover_manual_flow(
    pool: PgPool,
) -> Result<()> {
    let first_movie = seed_movie(
        &pool,
        Uuid::parse_str("11111111-1111-4111-8111-111111111111")?,
        Uuid::parse_str("22222222-2222-4222-8222-222222222222")?,
        4242,
        "First Route Movie",
        true,
    )
    .await?;
    let second_movie = seed_movie(
        &pool,
        Uuid::parse_str("33333333-3333-4333-8333-333333333333")?,
        Uuid::parse_str("44444444-4444-4444-8444-444444444444")?,
        4343,
        "Second Route Movie",
        true,
    )
    .await?;
    let tombstoned_movie = seed_movie(
        &pool,
        Uuid::parse_str("55555555-5555-4555-8555-555555555555")?,
        Uuid::parse_str("66666666-6666-4666-8666-666666666666")?,
        4444,
        "Tombstoned Route Movie",
        false,
    )
    .await?;
    let (server, state, _tempdir) = build_server(pool.clone()).await?;

    let unauthenticated = server.get(v1::collections::COLLECTION).await;
    unauthenticated.assert_status(StatusCode::UNAUTHORIZED);

    let token = register_user(&server, &state).await?;
    let create = server
        .post(v1::collections::COLLECTION)
        .add_header("Authorization", bearer(&token))
        .json(&manual_collection_request("Route collection"))
        .await;
    create.assert_status_ok();
    let body: serde_json::Value = create.json();
    let collection_id = Uuid::parse_str(
        body["data"]["collection"]["summary"]["identity"]["id"]
            .as_str()
            .expect("collection id"),
    )?;

    let item_path = replace_param(
        v1::collections::ITEMS,
        "{collection_id}",
        collection_id.to_string(),
    );
    let add_path = replace_param(
        v1::collections::MANUAL_ADD_ITEMS,
        "{collection_id}",
        collection_id.to_string(),
    );
    let add = server
        .post(&add_path)
        .add_header("Authorization", bearer(&token))
        .json(&ManualAddCollectionItemsRequest {
            items: vec![
                CollectionManualAddItem {
                    media_id: MediaID::Movie(MovieID(first_movie)),
                    title_override: None,
                    position: None,
                },
                CollectionManualAddItem {
                    media_id: MediaID::Movie(MovieID(second_movie)),
                    title_override: None,
                    position: None,
                },
            ],
            duplicate_policy: None,
            expected_revision: Some(0),
        })
        .await;
    add.assert_status_ok();
    let body: serde_json::Value = add.json();
    assert_eq!(body["data"]["results"][0]["status"].as_str(), Some("added"));
    assert_eq!(body["data"]["results"][1]["status"].as_str(), Some("added"));

    let duplicate = server
        .post(&add_path)
        .add_header("Authorization", bearer(&token))
        .json(&ManualAddCollectionItemsRequest {
            items: vec![CollectionManualAddItem {
                media_id: MediaID::Movie(MovieID(first_movie)),
                title_override: None,
                position: None,
            }],
            duplicate_policy: None,
            expected_revision: Some(1),
        })
        .await;
    duplicate.assert_status_ok();
    let body: serde_json::Value = duplicate.json();
    assert_eq!(
        body["data"]["results"][0]["status"].as_str(),
        Some("duplicate_skipped")
    );

    insert_preserved_tombstoned_member(
        &pool,
        collection_id,
        tombstoned_movie,
        "Tombstoned Route Movie",
        3,
    )
    .await?;

    let paged_items = server
        .get(&format!("{item_path}?limit=1"))
        .add_header("Authorization", bearer(&token))
        .await;
    paged_items.assert_status_ok();
    let body: serde_json::Value = paged_items.json();
    assert_eq!(body["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["data"]["items"][0]["title"], "First Route Movie");
    assert_eq!(body["data"]["page"]["next_cursor"], "1");

    let available_items = server
        .get(&format!("{item_path}?availability=available"))
        .add_header("Authorization", bearer(&token))
        .await;
    available_items.assert_status_ok();
    let body: serde_json::Value = available_items.json();
    assert_eq!(body["data"]["items"].as_array().unwrap().len(), 2);

    let tombstoned_items = server
        .get(&format!("{item_path}?availability=tombstoned"))
        .add_header("Authorization", bearer(&token))
        .await;
    tombstoned_items.assert_status_ok();
    let body: serde_json::Value = tombstoned_items.json();
    assert_eq!(body["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["data"]["items"][0]["title"], "Tombstoned Route Movie");
    assert_eq!(
        body["data"]["items"][0]["availability"]["status"],
        "tombstoned"
    );

    let stale_update_path = replace_param(
        v1::collections::ITEM,
        "{collection_id}",
        collection_id.to_string(),
    );
    let stale_update = server
        .put(&stale_update_path)
        .add_header("Authorization", bearer(&token))
        .json(&UpdateCollectionRequest {
            title: Some("Stale".to_string()),
            expected_revision: Some(0),
            ..Default::default()
        })
        .await;
    stale_update.assert_status(StatusCode::CONFLICT);

    let archive_path = replace_param(
        v1::collections::ARCHIVE,
        "{collection_id}",
        collection_id.to_string(),
    );
    let archive = server
        .post(&archive_path)
        .add_header("Authorization", bearer(&token))
        .json(&ArchiveCollectionRequest {
            expected_revision: Some(1),
            ..ArchiveCollectionRequest::default()
        })
        .await;
    archive.assert_status_ok();

    let delete = server
        .delete(&stale_update_path)
        .add_header("Authorization", bearer(&token))
        .json(&DeleteCollectionRequest {
            reason: Some("route cleanup".to_string()),
            expected_revision: Some(2),
        })
        .await;
    delete.assert_status_ok();

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn user_collection_mutations_require_ownership_even_for_admins(
    pool: PgPool,
) -> Result<()> {
    let first_movie = seed_movie(
        &pool,
        Uuid::parse_str("11111111-1111-4111-8111-111111111112")?,
        Uuid::parse_str("22222222-2222-4222-8222-222222222223")?,
        5252,
        "Owner Route Movie",
        true,
    )
    .await?;
    let second_movie = seed_movie(
        &pool,
        Uuid::parse_str("33333333-3333-4333-8333-333333333334")?,
        Uuid::parse_str("44444444-4444-4444-8444-444444444445")?,
        5353,
        "Other Route Movie",
        true,
    )
    .await?;
    let (server, state, _tempdir) = build_server(pool.clone()).await?;
    let (owner_id, owner_token) =
        register_named_user(&server, &state, "collection_owner").await?;
    let (_other_id, other_token) =
        register_named_user(&server, &state, "collection_intruder").await?;
    let (admin_id, admin_token) =
        register_named_user(&server, &state, "collection_admin").await?;
    grant_admin(&state, admin_id).await?;

    let collection = state
        .unit_of_work()
        .collections
        .create_collection(owned_manual_collection_request(
            "Public owner collection",
            owner_id,
            CollectionVisibility::Public,
        ))
        .await?;
    let collection_id = collection.summary.identity.id;
    let item_key =
        CollectionMemberKey::for_media(&MediaID::Movie(MovieID(first_movie)));
    state
        .unit_of_work()
        .collections
        .manual_add_collection_items(
            collection_id,
            ManualAddCollectionItemsRequest {
                items: vec![CollectionManualAddItem {
                    media_id: MediaID::Movie(MovieID(first_movie)),
                    title_override: None,
                    position: None,
                }],
                duplicate_policy: None,
                expected_revision: None,
            },
            Some(owner_id),
        )
        .await?;

    let item_path = replace_param(
        v1::collections::ITEM,
        "{collection_id}",
        collection_id.to_string(),
    );
    let archive_path = replace_param(
        v1::collections::ARCHIVE,
        "{collection_id}",
        collection_id.to_string(),
    );
    let add_path = replace_param(
        v1::collections::MANUAL_ADD_ITEMS,
        "{collection_id}",
        collection_id.to_string(),
    );
    let remove_path = replace_param(
        v1::collections::MANUAL_REMOVE_ITEMS,
        "{collection_id}",
        collection_id.to_string(),
    );
    let reorder_path = replace_param(
        v1::collections::MANUAL_REORDER_ITEMS,
        "{collection_id}",
        collection_id.to_string(),
    );
    let refresh_path = replace_param(
        v1::collections::RULE_REFRESH,
        "{collection_id}",
        collection_id.to_string(),
    );

    server
        .put(&item_path)
        .add_header("Authorization", bearer(&other_token))
        .json(&UpdateCollectionRequest {
            title: Some("Intruder rename".to_string()),
            ..Default::default()
        })
        .await
        .assert_status(StatusCode::FORBIDDEN);

    server
        .post(&archive_path)
        .add_header("Authorization", bearer(&other_token))
        .json(&ArchiveCollectionRequest::default())
        .await
        .assert_status(StatusCode::FORBIDDEN);

    server
        .delete(&item_path)
        .add_header("Authorization", bearer(&other_token))
        .json(&DeleteCollectionRequest::default())
        .await
        .assert_status(StatusCode::FORBIDDEN);

    server
        .post(&add_path)
        .add_header("Authorization", bearer(&other_token))
        .json(&ManualAddCollectionItemsRequest {
            items: vec![CollectionManualAddItem {
                media_id: MediaID::Movie(MovieID(second_movie)),
                title_override: None,
                position: None,
            }],
            duplicate_policy: None,
            expected_revision: None,
        })
        .await
        .assert_status(StatusCode::FORBIDDEN);

    server
        .post(&remove_path)
        .add_header("Authorization", bearer(&other_token))
        .json(&ManualRemoveCollectionItemsRequest {
            item_keys: vec![item_key.clone()],
            expected_revision: None,
        })
        .await
        .assert_status(StatusCode::FORBIDDEN);

    server
        .post(&reorder_path)
        .add_header("Authorization", bearer(&other_token))
        .json(&ManualReorderCollectionItemsRequest {
            ordering: vec![CollectionManualOrder {
                item_key: item_key.clone(),
                position: 0,
            }],
            expected_revision: None,
        })
        .await
        .assert_status(StatusCode::FORBIDDEN);

    server
        .post(&refresh_path)
        .add_header("Authorization", bearer(&other_token))
        .json(&RefreshCollectionRuleRequest::default())
        .await
        .assert_status(StatusCode::FORBIDDEN);

    let pin_request = PinShelfPlacementRequest {
        collection_id,
        surface: ShelfSurface::Home,
        shelf_key: "home:owner-route".to_string(),
        pinned: true,
        position: Some(0),
        presentation: None,
    };
    server
        .post(v1::shelves::PIN_PLACEMENT)
        .add_header("Authorization", bearer(&other_token))
        .json(&pin_request)
        .await
        .assert_status(StatusCode::FORBIDDEN);

    let owner_pin = server
        .post(v1::shelves::PIN_PLACEMENT)
        .add_header("Authorization", bearer(&owner_token))
        .json(&pin_request)
        .await;
    owner_pin.assert_status_ok();
    let body: serde_json::Value = owner_pin.json();
    let placement_id = ShelfPlacementId::from(Uuid::parse_str(
        body["data"]["placement"]["id"]
            .as_str()
            .expect("placement id"),
    )?);

    server
        .post(v1::shelves::REORDER_PLACEMENTS)
        .add_header("Authorization", bearer(&other_token))
        .json(&ReorderShelfPlacementsRequest {
            ordering: vec![ShelfPlacementOrder {
                placement_id,
                position: 0,
            }],
        })
        .await
        .assert_status(StatusCode::FORBIDDEN);

    let private_collection = state
        .unit_of_work()
        .collections
        .create_collection(owned_manual_collection_request(
            "Private owner collection",
            owner_id,
            CollectionVisibility::Private,
        ))
        .await?;
    let private_path = replace_param(
        v1::collections::ITEM,
        "{collection_id}",
        private_collection.summary.identity.id.to_string(),
    );
    server
        .put(&private_path)
        .add_header("Authorization", bearer(&other_token))
        .json(&UpdateCollectionRequest {
            title: Some("Hidden rename".to_string()),
            ..Default::default()
        })
        .await
        .assert_status(StatusCode::NOT_FOUND);

    server
        .put(&item_path)
        .add_header("Authorization", bearer(&admin_token))
        .json(&UpdateCollectionRequest {
            title: Some("Admin rename".to_string()),
            ..Default::default()
        })
        .await
        .assert_status(StatusCode::FORBIDDEN);

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn collection_create_and_import_routes_constrain_caller_scope(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _tempdir) = build_server(pool).await?;
    let (user_id, user_token) =
        register_named_user(&server, &state, "collection_creator").await?;
    let (other_id, _other_token) =
        register_named_user(&server, &state, "collection_target").await?;

    let create = server
        .post(v1::collections::COLLECTION)
        .add_header("Authorization", bearer(&user_token))
        .json(&manual_collection_request("Owned default collection"))
        .await;
    create.assert_status_ok();
    let body: serde_json::Value = create.json();
    assert_eq!(
        body["data"]["collection"]["summary"]["owner"]["user_id"],
        user_id.to_string()
    );
    assert_eq!(
        body["data"]["collection"]["summary"]["visibility"],
        "private"
    );

    let mut other_owner = manual_collection_request("Spoofed owner");
    other_owner.owner = CollectionOwner {
        owner_type: CollectionOwnerType::User,
        user_id: Some(other_id),
        device_id: None,
        display_name: Some("target".to_string()),
    };
    server
        .post(v1::collections::COLLECTION)
        .add_header("Authorization", bearer(&user_token))
        .json(&other_owner)
        .await
        .assert_status(StatusCode::FORBIDDEN);

    let mut global_scope = manual_collection_request("Global spoof");
    global_scope.scope = CollectionScope::Global;
    server
        .post(v1::collections::COLLECTION)
        .add_header("Authorization", bearer(&user_token))
        .json(&global_scope)
        .await
        .assert_status(StatusCode::FORBIDDEN);

    let mut shared_visibility = manual_collection_request("Shared spoof");
    shared_visibility.visibility = CollectionVisibility::Shared;
    server
        .post(v1::collections::COLLECTION)
        .add_header("Authorization", bearer(&user_token))
        .json(&shared_visibility)
        .await
        .assert_status(StatusCode::FORBIDDEN);

    server
        .post(v1::collections::tmdb::IMPORT)
        .add_header("Authorization", bearer(&user_token))
        .json(&TmdbImportCollectionRequest {
            tmdb_id: "12345".to_string(),
            import_kind: TmdbCollectionImportKind::Collection,
            title_override: None,
            owner: CollectionOwner {
                owner_type: CollectionOwnerType::User,
                user_id: Some(other_id),
                device_id: None,
                display_name: Some("target".to_string()),
            },
            visibility: CollectionVisibility::Public,
            presentation: CollectionPresentationMode::Shelf,
            duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
            media_scope: CollectionMediaScope::All,
            refresh_existing: false,
        })
        .await
        .assert_status(StatusCode::FORBIDDEN);

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn manual_create_once_route_auth_identity_replay_and_payload_conflict(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _tempdir) = build_server(pool.clone()).await?;
    let (a, token_a) =
        register_named_user(&server, &state, "create_once_a").await?;
    let (b, token_b) =
        register_named_user(&server, &state, "create_once_b").await?;
    let mut request = CreateManualCollectionOnceRequest {
        request_id: Uuid::new_v4(),
        collection: manual_collection_request("Inline destination"),
    };
    request.collection.kind = CollectionKind::System;
    request.collection.scope = CollectionScope::Global;
    request.collection.visibility = CollectionVisibility::Public;
    request.collection.owner = CollectionOwner {
        owner_type: CollectionOwnerType::User,
        user_id: Some(b),
        device_id: None,
        display_name: Some("Forged".into()),
    };
    server
        .post(v1::collections::MANUAL_CREATE_ONCE)
        .json(&request)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .post(v1::collections::MANUAL_CREATE_ONCE)
        .add_header("authorization", bearer(&token_a))
        .json(&request)
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM collection_creation_requests WHERE owner_id=$1",
    )
    .bind(a)
    .fetch_one(&pool)
    .await?;
    assert_eq!(count, 0);
    request.collection.owner.user_id = Some(a);
    let first = server
        .post(v1::collections::MANUAL_CREATE_ONCE)
        .add_header("authorization", bearer(&token_a))
        .json(&request)
        .await;
    first.assert_status_ok();
    let first: serde_json::Value = first.json();
    let collection = &first["data"]["collection"]["summary"];
    assert_eq!(collection["owner"]["user_id"], a.to_string());
    assert_eq!(collection["kind"], "manual");
    assert_eq!(collection["scope"], "user");
    assert_eq!(collection["visibility"], "private");
    assert_eq!(first["data"]["replayed"], false);
    let again = server
        .post(v1::collections::MANUAL_CREATE_ONCE)
        .add_header("authorization", bearer(&token_a))
        .json(&request)
        .await;
    again.assert_status_ok();
    let again: serde_json::Value = again.json();
    assert_eq!(
        again["data"]["collection"]["summary"]["identity"]["id"],
        collection["identity"]["id"]
    );
    assert_eq!(again["data"]["replayed"], true);
    // Same queued request under switched credentials must not create under B.
    server
        .post(v1::collections::MANUAL_CREATE_ONCE)
        .add_header("authorization", bearer(&token_b))
        .json(&request)
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM collection_definitions WHERE owner_user_id=$1",
    )
    .bind(b)
    .fetch_one(&pool)
    .await?;
    assert_eq!(count, 0);
    request.collection.owner.user_id = Some(b);
    let other = server
        .post(v1::collections::MANUAL_CREATE_ONCE)
        .add_header("authorization", bearer(&token_b))
        .json(&request)
        .await;
    other.assert_status_ok();
    let other: serde_json::Value = other.json();
    assert_ne!(
        other["data"]["collection"]["summary"]["identity"]["id"],
        collection["identity"]["id"]
    );
    request.collection.owner.user_id = Some(a);
    request.collection.title = "Changed payload".into();
    server
        .post(v1::collections::MANUAL_CREATE_ONCE)
        .add_header("authorization", bearer(&token_a))
        .json(&request)
        .await
        .assert_status(StatusCode::CONFLICT);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn collection_audiences_are_atomic_and_do_not_publish_a_directory(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::domain::users::rbac::permissions::USERS_SHARE_WITH;
    use serde_json::{Value, json};
    let (server, state, _tempdir) = build_server(pool.clone()).await?;
    let (owner, token) = register_named_user(&server, &state, "author").await?;
    let (alice, first) = register_named_user(&server, &state, "alice").await?;
    let (bob, second) = register_named_user(&server, &state, "bob").await?;
    let (outsider, outside) =
        register_named_user(&server, &state, "outside").await?;
    grant_admin(&state, outsider).await?;
    let inactive = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name,is_active) VALUES ($1,'disabled','Disabled',false)")
        .bind(inactive).execute(&pool).await?;

    let collection = state
        .unit_of_work()
        .collections
        .create_collection(owned_manual_collection_request(
            "For the weekend",
            owner,
            CollectionVisibility::Private,
        ))
        .await?;
    let id = collection.summary.identity.id;
    let detail = format!("/api/v1/collections/{id}");
    let settings = format!("{detail}/visibility");
    let items = format!("{detail}/items");
    let get = |path: &str, token: &str| {
        server.get(path).add_header("Authorization", bearer(token))
    };
    let change = |token: &str, value: Value| {
        server
            .put(&settings)
            .add_header("Authorization", bearer(token))
            .json(&value)
    };
    let revision = collection.summary.version.revision;
    let audience = json!({"visibility":"shared", "expected_revision":revision, "shared_user_ids":[alice,bob]});
    server
        .get(v1::sharing::USERS)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    get(v1::sharing::USERS, &token)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    get(&settings, &outside)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let initial = get(&settings, &token).await.json::<Value>();
    assert_eq!(initial["data"]["visibility"], "private");
    assert_eq!(initial["data"]["can_share_with_users"], false);
    change(&token, audience.clone())
        .await
        .assert_status(StatusCode::FORBIDDEN);
    for path in [&detail, &items] {
        get(path, &outside)
            .await
            .assert_status(StatusCode::NOT_FOUND);
    }

    let override_path = format!("/api/v1/users/{owner}/permissions/override");
    let grant = |granted: bool| {
        server.post(&override_path)
        .add_header("Authorization", bearer(&outside))
        .json(&json!({"user_id":owner, "permission":USERS_SHARE_WITH,"granted":granted}))
    };
    grant(true).await.assert_status_ok();
    // This narrow grant cannot access email, session counts, roles or other
    // profile details through the administrative directory.
    get(v1::users::COLLECTION, &token)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let directory = get(v1::sharing::USERS, &token).await;
    directory.assert_status_ok();
    let directory = directory.json::<Value>();
    let people = directory["data"].as_array().unwrap();
    assert!(people.iter().any(|u| u["id"] == alice.to_string()));
    for person in people {
        assert_ne!(person["id"], owner.to_string());
        assert_ne!(person["id"], inactive.to_string());
        assert!(person.as_object().unwrap().keys().all(|key| matches!(
            key.as_str(),
            "id" | "username" | "display_name"
        )));
    }
    for ids in [
        vec![],
        vec![owner],
        vec![alice, alice],
        vec![alice, inactive],
        vec![Uuid::now_v7()],
    ] {
        change(&token,json!({"visibility":"shared", "expected_revision":revision, "shared_user_ids":ids}))
            .await.assert_status(StatusCode::BAD_REQUEST);
    }
    change(&token,json!({"visibility":"public", "expected_revision":revision, "shared_user_ids":[bob]}))
        .await.assert_status(StatusCode::BAD_REQUEST);
    change(&token, audience.clone()).await.assert_status_ok();
    change(&token, audience)
        .await
        .assert_status(StatusCode::CONFLICT);
    let saved = get(&settings, &token).await.json::<Value>();
    assert_eq!(
        saved["data"]["shared_user_ids"].as_array().unwrap().len(),
        2
    );
    for viewer in [&first, &second] {
        for path in [&detail, &items, &settings] {
            let response = get(path, viewer).await;
            response.assert_status_ok();
            let document = response.json::<Value>().to_string();
            assert!(!document.contains(&owner.to_string()));
            assert!(!document.contains("shared_user_ids"));
        }
        let list = get("/api/v1/collections?visibility=shared&limit=1", viewer)
            .await
            .json::<Value>();
        assert_eq!(list["data"]["page"]["total"], 1);
        assert!(!list.to_string().contains(&owner.to_string()));
        change(
            viewer,
            json!({"visibility":"public","expected_revision":revision+1}),
        )
        .await
        .assert_status(StatusCode::NOT_FOUND);
        server
            .put(&detail)
            .add_header("Authorization", bearer(viewer))
            .json(&json!({"title":"Borrowed"}))
            .await
            .assert_status(StatusCode::FORBIDDEN);
    }
    let hidden = get("/api/v1/collections?visibility=shared&limit=1", &outside)
        .await
        .json::<Value>();
    assert_eq!(hidden["data"]["page"]["total"], 0);
    for path in [&detail, &items, &settings] {
        get(path, &outside)
            .await
            .assert_status(StatusCode::NOT_FOUND);
    }
    change(&token,json!({"visibility":"shared","expected_revision":revision+1,"shared_user_ids":[bob]})).await.assert_status_ok();
    get(&detail, &first)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    get(&items, &first)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    get(&items, &second).await.assert_status_ok();
    grant(false).await.assert_status_ok();
    get(v1::sharing::USERS, &token)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let redacted = get(&settings, &token).await.json::<Value>();
    assert!(redacted["data"].get("shared_user_ids").is_none());
    change(&token,json!({"visibility":"shared","expected_revision":revision+2,"shared_user_ids":[alice]}))
        .await.assert_status(StatusCode::FORBIDDEN);
    // Owners can withdraw or publish without directory access.
    change(
        &token,
        json!({"visibility":"public","expected_revision":revision+2}),
    )
    .await
    .assert_status_ok();
    for viewer in [&first, &second, &outside] {
        get(&detail, viewer).await.assert_status_ok();
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM collection_recipients WHERE collection_id=$1",
    )
    .bind(id.0)
    .fetch_one(&pool)
    .await?;
    assert_eq!(count, 0);
    change(
        &token,
        json!({"visibility":"private","expected_revision":revision+3}),
    )
    .await
    .assert_status_ok();
    get(&detail, &second)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    get(&detail, &token).await.assert_status_ok();
    Ok(())
}
