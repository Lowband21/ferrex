//! Production HTTP, authorization and PostgreSQL checks for the requests
//! built by both native clients. Run with a disposable DATABASE_URL using
//! cargo test -p ferrex-server --test client_core_feature_routes.
use anyhow::{Context, Result};
use axum::{Router, body::Bytes, http::header};
use axum_test::TestServer;
use ferrex_client_core::{
    ResponseError,
    account::{AccountClient, SubtitlePreference},
    catalog_index::CatalogMediaKind,
    feature::{FeatureGrant, FeatureMethod, FeatureRequest},
    references::{ContentId, ContentKind, ReferenceRequest},
    search::{SearchQuery, SearchRequest},
};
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
    let libraries = Libraries::new();
    fixture::seed(&pool, libraries, 3, 1, false).await?;
    // Home needs only the snapshot. Search and the episode reference loader
    // also use normalized series, season and episode details.
    for (kind, key) in [("series", id(1)), ("season", fixture::season(1))] {
        let poster = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt)
             VALUES($1,'poster',$2,$3,$4::media_type,100,150,0,0)"
        ).bind(poster).bind(format!("/fixture/{kind}.jpg")).bind(key).bind(kind).execute(&pool).await?;
        let statement = if kind == "series" {
            "INSERT INTO series_metadata(series_id,tmdb_id,name,primary_poster_image_id) VALUES($1,1000001,'Alpha',$2)"
        } else {
            "INSERT INTO season_metadata(season_id,tmdb_id,name,primary_poster_image_id) VALUES($1,2000001,'Season 1',$2)"
        };
        sqlx::query(statement)
            .bind(key)
            .bind(poster)
            .execute(&pool)
            .await?;
    }
    sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,season_number,episode_number) VALUES($1,3000001,'Opening',1,1)")
        .bind(fixture::episode(1,1)).execute(&pool).await?;
    fixture::refresh(&pool).await?;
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
    let read = ReferenceRequest::new(fresh, &Uuid::new_v4().to_string(), &ids)?;
    let a = send(&server, &auth, read.request()?).await;
    let reduced = read
        .decode(a.status, a.retry.as_deref(), &a.body)
        .context("refs after policy change")?;
    assert_eq!(reduced[0].route.as_ref(), Some(movie));
    assert!(reduced[1..].iter().all(|r| r.route.is_none()));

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
        collections::{
            authoring::{
                CollectionAuthoring, collection_authoring_capabilities,
            },
            read::{CollectionDirectory, CollectionItems},
            write::CollectionWriteState,
        },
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
    let mut members = CollectionItems::new(&collection, header.revision)?;
    let a = send(&server, &auth, members.request()?).await;
    let items = members.decode(a.status, a.retry.as_deref(), &a.body)?;
    assert!(!items.more);
    assert_eq!(items.items.len(), 3);
    let a = send(&server, &auth, authoring.members(header)?).await;
    let editable =
        authoring.snapshot(header, a.status, a.retry.as_deref(), &a.body)?;
    assert_eq!(editable.count(), 3);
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
