//! Production HTTP, authorization and PostgreSQL checks for the requests
//! built by both native clients. Run with a disposable DATABASE_URL using
//! cargo test -p ferrex-server --test client_core_feature_routes.
use anyhow::{Context, Result};
use axum::{Router, body::Bytes, http::header};
use axum_test::TestServer;
use ferrex_client_core::{
    ResponseError,
    account::{AccountClient, DeviceAction, SubtitlePreference},
    catalog_index::CatalogMediaKind,
    collections::{
        authoring::{
            CollectionAddition, CollectionAuthoring, CollectionChanges,
            CollectionEditBase, collection_authoring_capabilities,
        },
        read::{collection_detail, decode_collection_detail},
        write::{CollectionWrite, CollectionWriteResult, CollectionWriteState},
    },
    feature::{FeatureGrant, FeatureMethod, FeatureRequest},
    references::{ContentId, ContentKind, ReferenceRequest},
    search::{SearchQuery, SearchRequest},
};
use ferrex_core::api::types::collections::CollectionId;
use ferrex_core::api::types::content_access::{
    ContentAccessSnapshot, UpdateContentAccessRequest,
};
use ferrex_model::LibraryId;
use ferrex_server::infra::startup::NoopStartupHooks;
use sqlx::PgPool;
use std::net::SocketAddr;
use uuid::Uuid;

mod common;
#[path = "fixtures/home_rows.rs"]
mod fixture;
use fixture::{Libraries, id};

struct Answer {
    status: u16,
    retry: Option<String>,
    body: Bytes,
}

async fn send(
    server: &TestServer,
    auth: &str,
    request: FeatureRequest,
) -> Answer {
    let path = &request.path;
    let mut outgoing = match request.method {
        FeatureMethod::Get => server.get(path),
        FeatureMethod::Post => server.post(path),
        FeatureMethod::Put => server.put(path),
        FeatureMethod::Patch => server.patch(path),
        FeatureMethod::Delete => server.delete(path),
    }
    .add_header("authorization", auth);
    for field in request.query {
        outgoing = outgoing.add_query_param(&field.name, &field.value);
    }
    if let Some(body) = request.body {
        outgoing = outgoing
            .content_type("application/json")
            .bytes(Bytes::from(body));
    }
    let response = outgoing.await;
    assert!(response.as_bytes().len() <= request.maximum_bytes as usize);
    Answer {
        status: response.status_code().as_u16(),
        retry: response
            .maybe_header(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok().map(str::to_owned)),
        body: response.as_bytes().clone(),
    }
}

async fn access(server: &TestServer, auth: &str) -> Result<FeatureGrant> {
    let answer = server
        .get("/api/v1/users/me/content-access")
        .add_header("authorization", auth)
        .await;
    answer.assert_status_ok();
    let snapshot: ContentAccessSnapshot = serde_json::from_value(
        answer.json::<serde_json::Value>()["data"].clone(),
    )?;
    Ok(FeatureGrant {
        account_id: snapshot.account_id.to_string(),
        server_id: snapshot.server_id.to_string(),
        policy_revision: snapshot.policy_revision,
        corpus_revision: snapshot.corpus_revision,
        permitted_libraries: snapshot
            .permitted_library_ids
            .iter()
            .map(|k| k.0.to_string())
            .collect(),
    })
}

fn media(kind: ContentKind, key: Uuid) -> ContentId {
    ContentId {
        kind,
        media_id: key.to_string(),
    }
}

async fn edit_base(
    server: &TestServer,
    auth: &str,
    grant: &FeatureGrant,
    id: CollectionId,
) -> Result<CollectionEditBase> {
    let id = id.to_string();
    let a = send(server, auth, collection_detail(&id)?).await;
    let header = decode_collection_detail(
        grant,
        &id,
        a.status,
        a.retry.as_deref(),
        &a.body,
    )?
    .context("missing editable collection")?;
    let a = send(server, auth, collection_authoring_capabilities()).await;
    let actions = CollectionAuthoring::decode(
        grant.clone(),
        a.status,
        a.retry.as_deref(),
        &a.body,
    )?;
    let a = send(server, auth, actions.members(&header)?).await;
    Ok(actions.snapshot(&header, a.status, a.retry.as_deref(), &a.body)?)
}

async fn send_edit(
    server: &TestServer,
    auth: &str,
    grant: &FeatureGrant,
    command: &CollectionWrite,
) -> Result<CollectionWriteResult, ResponseError> {
    let plan = command.plan(&grant.server_id).expect("valid retained edit");
    let request = match plan.method.as_str() {
        "POST" => server.post(&plan.path),
        "PUT" => server.put(&plan.path),
        _ => panic!("unexpected edit method"),
    };
    let reply = request
        .add_header("authorization", auth)
        .content_type("application/json")
        .bytes(Bytes::from(command.body.clone()))
        .await;
    command.decode(
        &grant.account_id,
        &grant.server_id,
        false,
        reply.status_code().as_u16(),
        None,
        reply.as_bytes(),
    )
}

async fn seed_feature_library(pool: &PgPool) -> Result<Libraries> {
    let libraries = Libraries::new();
    fixture::seed(pool, libraries, 3, 1, false).await?;
    // Home needs only the snapshot. Search and the episode reference loader
    // also use normalized series, season and episode details.
    for (kind, key) in [("series", id(1)), ("season", fixture::season(1))] {
        let poster = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt)
             VALUES($1,'poster',$2,$3,$4::media_type,100,150,0,0)"
        ).bind(poster).bind(format!("/fixture/{kind}.jpg")).bind(key).bind(kind).execute(pool).await?;
        let statement = if kind == "series" {
            "INSERT INTO series_metadata(series_id,tmdb_id,name,primary_poster_image_id) VALUES($1,1000001,'Alpha',$2)"
        } else {
            "INSERT INTO season_metadata(season_id,tmdb_id,name,primary_poster_image_id) VALUES($1,2000001,'Season 1',$2)"
        };
        sqlx::query(statement)
            .bind(key)
            .bind(poster)
            .execute(pool)
            .await?;
    }
    sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,season_number,episode_number) VALUES($1,3000001,'Opening',1,1)")
        .bind(fixture::episode(1,1)).execute(pool).await?;
    fixture::refresh(pool).await?;
    Ok(libraries)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn shared_reads_observe_the_current_identity_and_policy(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "feature_owner").await?;
    let (_, other_token) =
        common::create_test_account(&server, &state, "feature_other").await?;
    let auth = format!("Bearer {token}");
    let other = format!("Bearer {other_token}");
    let libraries = seed_feature_library(&pool).await?;
    let policy = |revision, ids: Vec<Uuid>| UpdateContentAccessRequest {
        expected_revision: revision,
        all_libraries: false,
        library_ids: ids.into_iter().map(LibraryId).collect(),
    };
    let permissions = &state.unit_of_work().content_access;
    permissions
        .update_policy(
            owner,
            owner,
            policy(1, vec![libraries.movies, libraries.series]),
        )
        .await?;
    let grant = access(&server, &auth).await?;
    assert_eq!(grant.account_id, owner.to_string());
    assert_eq!(grant.permitted_libraries.len(), 2);
    check_account(&server, &auth, &other, &grant).await?;
    check_devices(&pool, &server, &auth, &other, &grant).await?;

    let search = SearchRequest::new(
        grant.clone(),
        SearchQuery {
            text: " Alpha ".into(),
            tab: CatalogMediaKind::Series,
            libraries: vec![libraries.series.to_string()],
            page_size: 1,
            cursor: None,
        },
    )?;
    let a = send(&server, &auth, search.request()?).await;
    let page = search
        .decode(a.status, a.retry.as_deref(), &a.body)
        .context("series search")?;
    assert_eq!(page.total_groups, 1);
    let series = &page.groups[0].parent.route;

    // A movie and a series deliberately have the same raw UUID.
    let ids = [
        media(ContentKind::Movie, id(1)),
        media(ContentKind::Series, id(1)),
        media(ContentKind::Season, fixture::season(1)),
        media(ContentKind::Episode, fixture::episode(1, 1)),
        media(ContentKind::Movie, id(900_000)), // denied
        media(ContentKind::Movie, id(900_001)), // absent
    ];
    let request = ReferenceRequest::new(
        grant.clone(),
        &Uuid::new_v4().to_string(),
        &ids,
    )?;
    let plan = request.request()?;
    let a = send(&server, &auth, plan.clone()).await;
    let rows = request
        .decode(a.status, a.retry.as_deref(), &a.body)
        .context("reference batch")?;
    assert_eq!(rows[1].route.as_ref(), Some(series));
    let movie = rows[0].route.as_ref().context("missing authorized movie")?;
    assert_eq!(movie.library_id, libraries.movies.to_string());
    assert_ne!(series.library_id, movie.library_id);
    assert!(rows[4..].iter().all(|r| r.route.is_none()));
    let episode = rows[3]
        .route
        .as_ref()
        .context("missing authorized episode")?;
    assert_eq!(episode.series_id.as_ref(), Some(&ids[1].media_id));
    assert_eq!(episode.season_id.as_ref(), Some(&ids[2].media_id));

    let cold = ReferenceRequest::new(
        grant.clone(),
        &Uuid::new_v4().to_string(),
        &ids[..1],
    )?;
    let a = send(&server, &auth, cold.request()?).await;
    let details = cold
        .decode_movie(a.status, a.retry.as_deref(), &a.body)
        .context("movie detail response")?
        .context("cold detail")?;
    assert_eq!(details.file_id, fixture::movie_file(1).to_string());

    // Save two resolved items before one library is withdrawn. This is an
    // ordinary manual collection, independent of the saved query test.
    let list = CollectionId::new();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility)
        VALUES($1,$2,'Weekend','user',$3,'manual','manual','private')")
        .bind(list.0).bind(list.stable_key()).bind(owner).execute(&pool).await?;
    let base = edit_base(&server, &auth, &grant, list).await?;
    assert_eq!(base.count(), 0);
    let add = base.prepare(
        &grant,
        &Uuid::new_v4().to_string(),
        CollectionChanges {
            title: None,
            removed: vec![],
            moves: vec![],
            added: [movie, episode]
                .into_iter()
                .map(|route| CollectionAddition {
                    key: Uuid::new_v4().to_string(),
                    route: route.clone(),
                })
                .collect(),
        },
    )?;
    let saved = send_edit(&server, &auth, &grant, &add).await?;
    assert_eq!(saved.state, CollectionWriteState::Committed);
    assert_eq!(saved.collection_id, Some(list.to_string()));
    let visible = edit_base(&server, &auth, &grant, list).await?.window(0, 2);
    assert_eq!(visible.len(), 2);
    assert_eq!(visible[1].item.as_ref(), Some(&episode.item));

    let refused = send(&server, &other, plan.clone()).await;
    assert!(
        request
            .decode(refused.status, refused.retry.as_deref(), &refused.body)
            .is_err()
    );
    permissions
        .update_policy(owner, owner, policy(2, vec![libraries.movies]))
        .await?;
    let stale = send(&server, &auth, plan).await;
    assert_eq!(stale.status, 409);
    assert!(matches!(
        request.decode(stale.status, stale.retry.as_deref(), &stale.body),
        Err(ResponseError::Conflict { .. })
    ));
    let fresh = access(&server, &auth).await?;
    assert!(fresh.policy_revision > grant.policy_revision);
    let read = ReferenceRequest::new(
        fresh.clone(),
        &Uuid::new_v4().to_string(),
        &ids,
    )?;
    let a = send(&server, &auth, read.request()?).await;
    let reduced = read
        .decode(a.status, a.retry.as_deref(), &a.body)
        .context("refs after policy change")?;
    assert_eq!(reduced[0].route.as_ref(), Some(movie));
    assert!(reduced[1..].iter().all(|r| r.route.is_none()));

    // Editing a visible row must not unmask or drop its hidden sibling.
    let narrowed = edit_base(&server, &auth, &fresh, list).await?;
    let rows = narrowed.window(0, 2);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].item.as_ref(), Some(&movie.item));
    let hidden = &rows[1];
    assert!(
        hidden.restricted && hidden.item.is_none() && hidden.title.is_none()
    );
    assert_eq!(hidden.key, visible[1].key);
    assert!(!hidden.key.contains(&episode.item.media_id));
    let remove = narrowed.prepare(
        &fresh,
        &Uuid::new_v4().to_string(),
        CollectionChanges {
            title: None,
            added: vec![],
            moves: vec![],
            removed: vec![rows[0].key.clone()],
        },
    )?;
    let receipt = send_edit(&server, &auth, &fresh, &remove).await?;
    assert_eq!(receipt.state, CollectionWriteState::Committed);
    let remaining = edit_base(&server, &auth, &fresh, list).await?.window(0, 2);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].key, hidden.key);
    assert!(
        remaining[0].restricted
            && remaining[0].item.is_none()
            && remaining[0].title.is_none()
    );

    // The movie was just admitted. Deleting it leaves the typed key in
    // the answer with no route, even though the library is still allowed.
    let removed = sqlx::query("DELETE FROM movie_references WHERE id=$1")
        .bind(id(1))
        .execute(&pool)
        .await?;
    assert_eq!(removed.rows_affected(), 1);
    fixture::refresh(&pool).await?;
    let current = access(&server, &auth).await?;
    let deleted =
        ReferenceRequest::new(current, &Uuid::new_v4().to_string(), &ids[..1])?;
    let a = send(&server, &auth, deleted.request()?).await;
    assert!(
        deleted
            .decode_movie(a.status, a.retry.as_deref(), &a.body)?
            .is_none()
    );
    Ok(())
}

/// The fixture has no registered playback device. Profile and preference
/// requests must never use the registration UUID to choose an account.
async fn check_account(
    server: &TestServer,
    auth: &str,
    other: &str,
    grant: &FeatureGrant,
) -> Result<()> {
    let account = AccountClient::new(grant, &Uuid::new_v4().to_string(), true)?;
    let a = send(server, auth, account.profile()).await;
    let profile = account
        .decode_profile(a.status, a.retry.as_deref(), &a.body)
        .context("current profile")?;
    assert_eq!(profile.username, "feature_owner");
    let name = "Feature owner";
    let a = send(server, auth, account.edit_profile(name, None, None)?).await;
    let updated = account
        .edited_profile(name, a.status, a.retry.as_deref(), &a.body)
        .context("self-service edit")?;
    assert_eq!(updated.username, profile.username);
    let a = send(server, auth, account.profile()).await;
    assert_eq!(
        account.decode_profile(a.status, a.retry.as_deref(), &a.body)?,
        updated
    );
    let foreign = send(server, other, account.profile()).await;
    assert_eq!(
        account.decode_profile(
            foreign.status,
            foreign.retry.as_deref(),
            &foreign.body
        ),
        Err(ResponseError::Forbidden)
    );
    let a = send(server, auth, account.permissions()).await;
    let rights = account
        .decode_permissions(a.status, a.retry.as_deref(), &a.body)
        .context("current permissions")?;
    assert!(!rights.administrator);
    let mode = SubtitlePreference::Off;
    let a = send(server, auth, account.set_subtitles(mode)?).await;
    account
        .decode_subtitles(Some(mode), a.status, a.retry.as_deref(), &a.body)
        .context("saving subtitles")?;
    let a = send(server, auth, account.preferences()).await;
    assert_eq!(
        account
            .decode_subtitles(None, a.status, a.retry.as_deref(), &a.body)
            .context("reading subtitles")?,
        Some(mode)
    );
    Ok(())
}

/// Revoke one of two owned devices, then collide with the other device's
/// label. A rename never restores access or changes another registration.
async fn check_devices(
    pool: &PgPool,
    server: &TestServer,
    auth: &str,
    other: &str,
    grant: &FeatureGrant,
) -> Result<()> {
    let owner = Uuid::parse_str(&grant.account_id)?;
    let first = Uuid::now_v7();
    let second = Uuid::now_v7();
    for (device, name) in [(first, "Living room"), (second, "Office")] {
        sqlx::query(
            "INSERT INTO auth_device_sessions
                (id,user_id,device_fingerprint,device_name,status,first_authenticated_by,trusted_until)
             VALUES($1,$2,$3,$4,'trusted',$2,now()+interval '1 day')",
        )
        .bind(device)
        .bind(owner)
        .bind(device.simple().to_string().repeat(2))
        .bind(name)
        .execute(pool)
        .await?;
    }
    let account = AccountClient::new(grant, &first.to_string(), true)?;
    let target = second.to_string();
    let trusted = send(server, auth, account.trusted()?).await;
    let ids = account.decode_trusted(
        trusted.status,
        trusted.retry.as_deref(),
        &trusted.body,
    )?;
    assert!(ids.contains(&target));
    let revoke = DeviceAction::Revoke;
    let a =
        send(server, auth, account.change_device(revoke, &target, None)?).await;
    assert_eq!(
        account.changed_device(
            revoke,
            &target,
            None,
            a.status,
            a.retry.as_deref(),
            &a.body
        )?,
        None
    );
    let rename = DeviceAction::Rename;
    let proposed = Some("Living room");
    let request = account.change_device(rename, &target, proposed)?;
    let foreign = send(server, other, request.clone()).await;
    assert_eq!(foreign.status, 403);
    let a = send(server, auth, request).await;
    let label = account
        .changed_device(
            rename,
            &target,
            proposed,
            a.status,
            a.retry.as_deref(),
            &a.body,
        )?
        .context("allocated device name")?;
    assert_eq!(label, "Living room (2)");

    let trusted = send(server, auth, account.trusted()?).await;
    let ids = account.decode_trusted(
        trusted.status,
        trusted.retry.as_deref(),
        &trusted.body,
    )?;
    assert!(!ids.contains(&target));
    let a = send(server, auth, account.devices()?).await;
    let rows =
        account.decode_devices(&ids, a.status, a.retry.as_deref(), &a.body)?;
    let renamed = rows
        .iter()
        .find(|r| r.id == target)
        .context("revoked device")?;
    assert_eq!(renamed.name, label);
    assert!(renamed.revoked && !renamed.remembered && !renamed.current);
    let unchanged = rows
        .iter()
        .find(|r| r.current)
        .context("other registration")?;
    assert_eq!(unchanged.name, "Living room");
    assert!(unchanged.remembered && !unchanged.revoked);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_saved_library_survives_receipt_recovery_and_feeds_a_channel(
    pool: PgPool,
) -> Result<()> {
    use ferrex_client_core::{
        catalog_index::{
            CatalogIndex, CatalogIndexCapabilities, CatalogIndexQuery,
            CatalogIndexRequest, CatalogIndexScope, CatalogSort,
            CatalogSortOrder,
        },
        collections::read::{CollectionDirectory, CollectionItems},
    };
    use ferrex_core::api::routes::v1;

    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (_, token) =
        common::create_test_account(&server, &state, "feature_library").await?;
    let (_, other_token) =
        common::create_test_account(&server, &state, "feature_private").await?;
    let auth = format!("Bearer {token}");
    let other = format!("Bearer {other_token}");
    let libraries = Libraries::new();
    fixture::seed(&pool, libraries, 3, 1, false).await?;
    fixture::refresh(&pool).await?;
    let grant = access(&server, &auth).await?;
    let foreign = access(&server, &other).await?;

    let cap = server
        .get(v1::libraries::INDEX_CAPABILITIES)
        .add_header("authorization", &auth)
        .await;
    let capabilities = CatalogIndexCapabilities::decode(
        cap.status_code().as_u16(),
        None,
        cap.as_bytes(),
    )?;
    let catalog = CatalogIndexRequest::new(
        &Uuid::new_v4().to_string(),
        CatalogIndexScope::Library {
            library_id: libraries.movies.to_string(),
            kind: CatalogMediaKind::Movie,
        },
        CatalogIndexQuery {
            sort: CatalogSort::Title,
            order: CatalogSortOrder::Ascending,
            genres: Vec::new(),
            year_range: None,
            rating_range: None,
            resolution_range: None,
            watch_status: None,
            search: None,
        },
        &capabilities,
        None,
    )?;
    let a = server
        .post(catalog.path())
        .add_header("authorization", &auth)
        .content_type("application/json")
        .bytes(Bytes::from(catalog.body()))
        .await;
    let index = CatalogIndex::decode_answer(
        &catalog,
        a.status_code().as_u16(),
        None,
        a.as_bytes(),
    )
    .map_err(|error| anyhow::anyhow!("library index: {error:?}"))?;
    let source = index
        .collection_capture()
        .context("library query capture")?;
    let cap = send(&server, &auth, collection_authoring_capabilities()).await;
    let authoring = CollectionAuthoring::decode(
        grant.clone(),
        cap.status,
        cap.retry.as_deref(),
        &cap.body,
    )?;
    let a = send(&server, &auth, source.preview(&authoring)?).await;
    let confirmed =
        source.confirmed(&authoring, a.status, a.retry.as_deref(), &a.body)?;
    assert_eq!(confirmed.count(), 3);
    let operation = Uuid::new_v4().to_string();
    assert!(
        confirmed
            .prepare(&foreign, &operation, "Small library", None)
            .is_err()
    );
    let command =
        confirmed.prepare(&grant, &operation, "Small library", None)?;
    let plan = command.plan(&grant.server_id)?;
    assert_eq!(plan.method, "POST");
    let sent = server
        .post(&plan.path)
        .add_header("authorization", &auth)
        .content_type("application/json")
        .bytes(Bytes::from(command.body.clone()))
        .await;
    sent.assert_status_ok();

    // The journal can lose a response. Recover by the same operation without
    // sending the create a second time, then compare with the original receipt.
    let lookup = server
        .get(&plan.receipt_path)
        .add_header("authorization", &auth)
        .await;
    let read = |a: &axum_test::TestResponse, outcome| {
        command.decode(
            &grant.account_id,
            &grant.server_id,
            outcome,
            a.status_code().as_u16(),
            None,
            a.as_bytes(),
        )
    };
    let receipt = read(&lookup, false)?;
    assert_eq!(receipt.state, CollectionWriteState::Committed);
    assert!(receipt.available);
    assert_eq!(read(&sent, false)?, receipt);
    let collection = receipt.collection_id.context("committed collection")?;
    let unavailable = server
        .get(&plan.receipt_path)
        .add_header("authorization", &other)
        .await;
    unavailable.assert_status_not_found();
    if authoring.actions().terminal_resolution {
        let check = server
            .get(&plan.outcome_path)
            .add_header("authorization", &auth)
            .await;
        assert_eq!(read(&check, true)?.state, CollectionWriteState::Committed);
        assert!(
            command
                .decode(
                    &foreign.account_id,
                    &grant.server_id,
                    true,
                    check.status_code().as_u16(),
                    None,
                    check.as_bytes()
                )
                .is_err()
        );
        let absent = server
            .get(&plan.outcome_path)
            .add_header("authorization", &other)
            .await;
        let unresolved = command.decode(
            &foreign.account_id,
            &grant.server_id,
            true,
            absent.status_code().as_u16(),
            None,
            absent.as_bytes(),
        )?;
        assert_eq!(unresolved.state, CollectionWriteState::Unresolved);
    }

    let mut directory = CollectionDirectory::new(grant.clone())?;
    let a = send(&server, &auth, directory.request()?).await;
    let page = directory.decode(a.status, a.retry.as_deref(), &a.body)?;
    assert!(!page.more);
    let header = page
        .collections
        .iter()
        .find(|c| c.id == collection)
        .context("private saved header")?;
    assert_eq!(header.title, "Small library");
    assert_eq!(Some(header.revision), receipt.result_revision);
    assert!(header.owned);
    let detail = collection_detail(&collection)?;
    let a = send(&server, &auth, detail.clone()).await;
    let opened = decode_collection_detail(
        &grant,
        &collection,
        a.status,
        a.retry.as_deref(),
        &a.body,
    )
    .context("saved collection can reopen from its ID")?;
    assert_eq!(opened.as_ref(), Some(header));
    let a = send(&server, &other, detail).await;
    assert!(matches!(a.status, 403 | 404));
    let mut members = CollectionItems::new(&collection, header.revision)?;
    let a = send(&server, &auth, members.request()?).await;
    let items = members.decode(a.status, a.retry.as_deref(), &a.body)?;
    assert!(!items.more);
    assert_eq!(items.items.len(), 3);
    let a = send(&server, &auth, authoring.members(header)?).await;
    let editable =
        authoring.snapshot(header, a.status, a.retry.as_deref(), &a.body)?;
    assert_eq!(editable.count(), 3);
    // Two confirmed edits can race. Only the first may consume this revision.
    let replace = |title| {
        confirmed.prepare(
            &grant,
            &Uuid::new_v4().to_string(),
            title,
            Some(&editable),
        )
    };
    let update = replace("Recent movies")?;
    let obsolete = replace("Obsolete")?;
    let receipt = send_edit(&server, &auth, &grant, &update).await?;
    assert_eq!(receipt.state, CollectionWriteState::Committed);
    assert_eq!(receipt.collection_id.as_ref(), Some(&collection));
    assert_eq!(receipt.result_revision, Some(header.revision + 1));
    assert!(matches!(
        send_edit(&server, &auth, &grant, &obsolete).await,
        Err(ResponseError::Conflict { .. })
    ));
    let a = send(&server, &auth, authoring.members(header)?).await;
    assert!(matches!(
        authoring.snapshot(header, a.status, a.retry.as_deref(), &a.body),
        Err(ResponseError::Conflict { .. })
    ));
    let a = send(&server, &auth, collection_detail(&collection)?).await;
    let current = decode_collection_detail(
        &grant,
        &collection,
        a.status,
        a.retry.as_deref(),
        &a.body,
    )?
    .context("updated collection")?;
    assert_eq!(current.title, "Recent movies");
    assert_eq!(Some(current.revision), receipt.result_revision);
    let mut private = CollectionDirectory::new(foreign)?;
    let a = send(&server, &other, private.request()?).await;
    assert!(
        private
            .decode(a.status, a.retry.as_deref(), &a.body)?
            .collections
            .iter()
            .all(|c| c.id != collection)
    );

    check_channel(&server, &auth, &grant, &collection).await
}

async fn check_channel(
    server: &TestServer,
    auth: &str,
    grant: &FeatureGrant,
    collection: &str,
) -> Result<()> {
    use ferrex_client_core::channels::{
        ChannelBase, ChannelClient, channel_capabilities,
    };
    use std::time::{SystemTime, UNIX_EPOCH};
    let caps = send(server, auth, channel_capabilities()).await;
    let client = ChannelClient::decode(
        grant.clone(),
        caps.status,
        caps.retry.as_deref(),
        &caps.body,
    )?;
    let draft = client.collection(
        "Evening",
        collection,
        client.support().max_entries,
        None,
    )?;
    let a = send(server, auth, draft.request()?).await;
    let confirmation = draft.confirm(a.status, a.retry.as_deref(), &a.body)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?;
    let save = confirmation.save(grant, &Uuid::new_v4().to_string(), now)?;
    let a = send(server, auth, save.request(grant)?).await;
    let changed = save.decode(a.status, a.retry.as_deref(), &a.body)?;
    let a = send(server, auth, client.directory()).await;
    let cards = client.cards(a.status, a.retry.as_deref(), &a.body)?;
    let card = cards
        .into_iter()
        .find(|c| c.id == changed.channel)
        .context("saved channel")?;
    assert_eq!(card.title, "Evening");
    let a = send(server, auth, client.definition(&card.id)?).await;
    let detail = client.decode_definition(
        &card.id,
        a.status,
        a.retry.as_deref(),
        &a.body,
    )?;
    assert_eq!(detail.card, card);
    assert_eq!(detail.programme.len(), 3);
    let base = ChannelBase {
        id: card.id,
        revision: card.revision,
        kind: card.kind,
    };
    let archive = client.archive(base, true)?;
    let a = send(server, auth, archive.request(grant)?).await;
    assert!(
        archive
            .decode(a.status, a.retry.as_deref(), &a.body)?
            .archived
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn administration_reads_and_policy_changes_stay_with_their_accounts(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (operator, token) =
        common::create_test_account(&server, &state, "feature_operator")
            .await?;
    let (member, member_token) =
        common::create_test_account(&server, &state, "feature_member").await?;
    let role = state
        .unit_of_work()
        .rbac
        .get_all_roles()
        .await?
        .into_iter()
        .find(|r| r.name == "admin")
        .context("seeded admin role")?;
    state
        .unit_of_work()
        .rbac
        .assign_user_role(operator, role.id, operator)
        .await?;
    let library = Uuid::new_v4();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes)
        VALUES($1,'Family','movies',ARRAY['/media/family'],false,false)")
        .bind(library).execute(&pool).await?;
    let auth = format!("Bearer {token}");
    let limited = format!("Bearer {member_token}");
    let grant = access(&server, &auth).await?;
    let account =
        AccountClient::new(&grant, &Uuid::new_v4().to_string(), true)?;
    let a = send(&server, &auth, account.permissions()).await;
    let admin = account
        .administration(a.status, a.retry.as_deref(), &a.body)
        .context("operator permissions")?;
    assert!(admin.rights().administrator);
    let user = member.to_string();
    let mut directory = admin.users()?;
    let a = send(&server, &auth, directory.request()?).await;
    let page = directory
        .accept(a.status, a.retry.as_deref(), &a.body)
        .context("user directory")?;
    assert!(page.complete);
    assert!(
        page.users
            .iter()
            .any(|row| row.id == user && row.username == "feature_member")
    );
    let a = send(&server, &auth, admin.roles()?).await;
    let roles = admin
        .decode_roles(a.status, a.retry.as_deref(), &a.body)
        .context("available roles")?;
    assert!(roles.iter().any(|row| row.id == role.id.to_string()));
    let a = send(&server, &auth, admin.catalog()?).await;
    let catalog = admin
        .decode_catalog(a.status, a.retry.as_deref(), &a.body)
        .context("permission catalog")?;
    assert!(catalog.iter().any(|p| p.name == "users:read"));
    let a = send(&server, &auth, admin.access(&user)?).await;
    let own = admin
        .decode_access(&user, a.status, a.retry.as_deref(), &a.body)
        .context("member rights")?;
    assert_eq!(own.user, user);
    assert!(!own.roles.contains(&role.id.to_string()));
    let a = send(&server, &auth, admin.sign_ins(&user)?).await;
    let sessions = admin
        .decode_sign_ins(&user, a.status, a.retry.as_deref(), &a.body)
        .context("member sign-ins")?;
    assert!(!sessions.is_empty());
    let a = send(&server, &auth, admin.security()?).await;
    admin
        .decode_security(None, a.status, a.retry.as_deref(), &a.body)
        .context("security settings")?;
    let a = send(&server, &auth, admin.libraries()?).await;
    let rows = admin
        .decode_libraries(a.status, a.retry.as_deref(), &a.body)
        .context("library settings")?;
    let key = library.to_string();
    assert!(
        rows.iter()
            .any(|row| row.id == key && row.settings.name == "Family")
    );

    // The target's policy has its own revision. The member must not be
    // able to use the operator's plan, nor accept it under a different ID.
    let a = send(&server, &auth, admin.policy(&user)?).await;
    let mut policy = admin
        .decode_policy(&user, a.status, a.retry.as_deref(), &a.body)
        .context("member policy")?;
    assert_eq!(
        admin.decode_policy(
            &operator.to_string(),
            a.status,
            a.retry.as_deref(),
            &a.body
        ),
        Err(ResponseError::Forbidden)
    );
    let revision = policy.revision;
    policy.all = false;
    policy.libraries = vec![key.clone()];
    let action = admin.set_policy(policy)?;
    let a = send(&server, &limited, action.request()).await;
    assert_eq!(a.status, 403);
    assert!(matches!(
        action.acknowledge(a.status, a.retry.as_deref(), &a.body),
        Err(ResponseError::Forbidden)
    ));
    let a = send(&server, &auth, action.request()).await;
    assert_eq!(
        action
            .acknowledge(a.status, a.retry.as_deref(), &a.body)
            .context("policy write")?,
        user
    );
    let updated = access(&server, &limited).await?;
    assert_eq!(updated.policy_revision, revision + 1);
    assert_eq!(updated.permitted_libraries, [key]);
    let a = send(&server, &auth, action.request()).await;
    assert_eq!(a.status, 409);
    assert!(matches!(
        action.acknowledge(a.status, a.retry.as_deref(), &a.body),
        Err(ResponseError::Conflict { .. })
    ));
    assert_eq!(
        access(&server, &auth).await?.policy_revision,
        grant.policy_revision
    );
    let ordinary = roles
        .iter()
        .find(|row| row.name != "admin")
        .context("non-administrator role")?;
    check_user_actions(&server, &auth, &admin, &ordinary.id).await
}

/// Confirm the receipts and the subsequent reads used by Settings. The
/// operator and the account being edited have different permissions.
async fn check_user_actions(
    server: &TestServer,
    auth: &str,
    admin: &ferrex_client_core::account::administration::Administration,
    ordinary_role: &str,
) -> Result<()> {
    use ferrex_client_core::account::administration::UserFields;
    let mut fields = UserFields {
        display_name: "Family member".into(),
        email: None,
        avatar_url: None,
        active: true,
    };
    let creation = admin.create_user(
        "feature_relative",
        fields.clone(),
        &[],
        &format!("Fixture!9-{}", Uuid::new_v4()),
    )?;
    let a = send(server, auth, creation.request()).await;
    let user = creation
        .acknowledge(a.status, a.retry.as_deref(), &a.body)
        .context("user creation")?;
    fields.display_name = "Family reviewer".into();
    let roles = [ordinary_role.to_string()];
    for action in [
        admin.assign(&user, &roles)?,
        admin.edit_user(&user, fields.clone(), None)?,
    ] {
        let a = send(server, auth, action.request()).await;
        assert_eq!(
            action.acknowledge(a.status, a.retry.as_deref(), &a.body)?,
            user
        );
    }
    let key = "users:read";
    for allowed in [true, false] {
        let change = admin.set_permission(&user, key, allowed, None)?;
        let a = send(server, auth, change.request()).await;
        assert_eq!(
            change.acknowledge(a.status, a.retry.as_deref(), &a.body)?,
            user
        );
        let a = send(server, auth, admin.access(&user)?).await;
        let latest = admin.decode_access(
            &user,
            a.status,
            a.retry.as_deref(),
            &a.body,
        )?;
        assert_eq!(
            latest.roles, roles,
            "a profile edit must preserve assigned roles"
        );
        assert_eq!(latest.granted.iter().any(|p| p == key), allowed);
        assert_eq!(latest.denied.iter().any(|p| p == key), !allowed);
    }
    let mut before = admin.users()?;
    let a = send(server, auth, before.request()?).await;
    let page = before.accept(a.status, a.retry.as_deref(), &a.body)?;
    assert!(page.complete);
    assert!(
        page.users
            .iter()
            .any(|u| u.id == user && u.display_name == fields.display_name)
    );

    let change = admin.delete_user(&user)?;
    let a = send(server, auth, change.request()).await;
    assert_eq!(
        change.acknowledge(a.status, a.retry.as_deref(), &a.body)?,
        user
    );
    let mut after = admin.users()?;
    let a = send(server, auth, after.request()?).await;
    let page = after.accept(a.status, a.retry.as_deref(), &a.body)?;
    assert!(page.complete);
    assert!(!page.users.iter().any(|u| u.id == user));
    let a = send(server, auth, admin.access(&user)?).await;
    assert_eq!(a.status, 404);
    assert!(
        admin
            .decode_access(&user, a.status, a.retry.as_deref(), &a.body)
            .is_err()
    );
    Ok(())
}

/// The scheduler sees files before all normalized episode details arrive.
/// Even a fresh Following forecast can contain unavailable destinations.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_forecast_cannot_authorize_a_missing_or_withdrawn_episode(
    pool: PgPool,
) -> Result<()> {
    use ferrex_client_core::channels::{ChannelClient, channel_capabilities};

    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "feature_follow").await?;
    let auth = format!("Bearer {token}");
    let libraries = seed_feature_library(&pool).await?;
    let grant = access(&server, &auth).await?;
    let caps = send(&server, &auth, channel_capabilities()).await;
    let client = ChannelClient::decode(
        grant.clone(),
        caps.status,
        caps.retry.as_deref(),
        &caps.body,
    )?;
    let series = media(ContentKind::Series, id(1));
    let provider = 1_000_001;
    let reference = ReferenceRequest::new(
        grant.clone(),
        &Uuid::new_v4().to_string(),
        std::slice::from_ref(&series),
    )?;
    let a = send(&server, &auth, reference.request()?).await;
    let local = reference
        .decode_series(provider, a.status, a.retry.as_deref(), &a.body)?
        .context("matching local series")?;
    let follow =
        client.follow(&Uuid::new_v4().to_string(), &local.item, provider)?;
    let a = send(&server, &auth, follow.request(&grant)?).await;
    let added = follow.decode(a.status, a.retry.as_deref(), &a.body)?;
    assert!(!added.already_following);
    let again =
        client.follow(&Uuid::new_v4().to_string(), &local.item, provider)?;
    let a = send(&server, &auth, again.request(&grant)?).await;
    let existing = again.decode(a.status, a.retry.as_deref(), &a.body)?;
    assert!(existing.already_following);
    assert_eq!(existing.channel, added.channel);
    let a = send(&server, &auth, client.following()?).await;
    let members =
        client.decode_following(a.status, a.retry.as_deref(), &a.body)?;
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].channel_id, added.channel);
    assert_eq!(members[0].series, provider);

    let limit = client.support().max_forecast;
    let a = send(&server, &auth, client.forecast(&added.channel, limit)?).await;
    let forecast = client.decode_forecast(
        existing.revision,
        limit,
        a.status,
        a.retry.as_deref(),
        &a.body,
    )?;
    assert!(!forecast.stale);
    let items: Vec<_> =
        forecast.programme.into_iter().map(|p| p.item).collect();
    assert_eq!(items.len(), 3);
    let first = media(ContentKind::Episode, fixture::episode(1, 1));
    let rows = resolve_programme(&server, &auth, &items).await?;
    let available: Vec<_> =
        rows.iter().filter_map(|r| r.route.as_ref()).collect();
    assert_eq!(available.len(), 1);
    assert_eq!(available[0].item, first);

    for number in [2i32, 3] {
        sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,season_number,episode_number) VALUES($1,$2,$3,1,$4)")
            .bind(fixture::episode(1, number as u128)).bind(3_000_000 + number)
            .bind(format!("Episode {number}")).bind(number)
            .execute(&pool).await?;
    }
    fixture::refresh(&pool).await?;
    let complete = resolve_programme(&server, &auth, &items).await?;
    assert_eq!(complete.len(), 3);
    for (item, row) in items.iter().zip(complete) {
        let route = row.route.context("normalized episode")?;
        assert_eq!(&route.item, item);
        assert_eq!(route.library_id, libraries.series.to_string());
        assert_eq!(route.series_id.as_ref(), Some(&series.media_id));
    }

    state
        .unit_of_work()
        .content_access
        .update_policy(
            owner,
            owner,
            UpdateContentAccessRequest {
                expected_revision: grant.policy_revision,
                all_libraries: false,
                library_ids: vec![LibraryId(libraries.movies)],
            },
        )
        .await?;
    let hidden = resolve_programme(&server, &auth, &items).await?;
    assert_eq!(hidden.len(), 3);
    assert!(hidden.iter().all(|r| r.route.is_none()));
    Ok(())
}

async fn resolve_programme(
    server: &TestServer,
    auth: &str,
    items: &[ContentId],
) -> Result<Vec<ferrex_client_core::references::ContentResolution>> {
    let grant = access(server, auth).await?;
    let request =
        ReferenceRequest::new(grant, &Uuid::new_v4().to_string(), items)?;
    let a = send(server, auth, request.request()?).await;
    Ok(request.decode(a.status, a.retry.as_deref(), &a.body)?)
}

#[path = "fixtures/catalog_projection.rs"]
mod catalog_projection;
