//! Real TCP tests of production Home and the same route factory with fixture catalog.
use anyhow::Result;
use axum::{Router, http::StatusCode, middleware};
use axum_test::TestServer;
use ferrex_core::{
    api::routes::v1,
    api::{
        ApiResponse,
        types::{collections::DynamicCollectionRule, home::*},
    },
    domain::home::{HomeCatalog, HomeDefinition, HomeRuleKind},
};
use ferrex_server::{
    handlers::{home, users::auth},
    infra::startup::NoopStartupHooks,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{net::SocketAddr, sync::Arc};
use uuid::Uuid;
mod common;
#[path = "fixtures/home_rows.rs"]
mod home_fixture;
fn server(router: Router) -> Result<TestServer> {
    TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_continue_uses_authorized_parent_backdrops_without_changing_playback(
    pool: PgPool,
) -> Result<()> {
    use ferrex_model::{MediaID, MovieID, SeriesID};
    use home_fixture::{Libraries, episode, id};

    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let server = server(router.with_state(state.clone()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "home-backdrops").await?;
    let bearer = format!("Bearer {token}");
    let libraries = Libraries::new();
    home_fixture::seed(&pool, libraries, 3, 1, false).await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1").bind(owner).execute(&pool).await?;
    for library in [libraries.movies, libraries.series] {
        sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(owner).bind(library).execute(&pool).await?;
    }
    let movie_art = Uuid::now_v7();
    let series_art = Uuid::now_v7();
    let denied_art = Uuid::now_v7();
    for (kind, media, image) in [
        ("movie", id(1), movie_art),
        ("series", id(1), series_art),
        ("movie", id(900_000), denied_art),
    ] {
        sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'backdrop',$2,$3,$4::media_type,1920,1080,0,0)")
            .bind(image).bind(format!("/{image}.jpg")).bind(media).bind(kind).execute(&pool).await?;
    }
    let series_poster = Uuid::now_v7();
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster',$2,$3,'series',600,900,0,0)")
        .bind(series_poster).bind(format!("/{series_poster}.jpg")).bind(id(1)).execute(&pool).await?;
    sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,primary_poster_image_id) VALUES($1,1000001,'Alpha',$2)")
        .bind(id(1)).bind(series_poster).execute(&pool).await?;
    // Canonical snapshot art is present even without normalized metadata art.
    for (kind, media, image) in [
        ("movie", id(1), movie_art),
        ("series", id(1), series_art),
        ("movie", id(2), denied_art),
    ] {
        sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||jsonb_build_object('primary_backdrop_iid',$3::uuid) WHERE media_kind=$1 AND media_id=$2")
            .bind(kind).bind(media).bind(image).execute(&pool).await?;
    }
    for media in [id(1), id(2), id(3), id(900_000)] {
        home_fixture::movie_progress(&pool, owner, media, 500., 1000., 1000, 1)
            .await?;
    }
    // Historical file-keyed and logical progress can both name the same card.
    // Art demand deduplicates its batch without altering existing watch rows.
    home_fixture::movie_progress(
        &pool,
        owner,
        home_fixture::movie_file(1),
        500.,
        1000.,
        1000,
        1,
    )
    .await?;
    home_fixture::episode_progress(
        &pool,
        owner,
        1,
        1,
        500.,
        1000.,
        2000,
        false,
        episode(1, 1),
    )
    .await?;
    let cold = server
        .get(v1::home::ROOT)
        .add_header("authorization", bearer.as_str())
        .await;
    cold.assert_status_ok();
    let cold = cold.json::<ApiResponse<HomeResponse>>().data.unwrap();
    assert_eq!(cold.rows[0].state, HomeRowState::Ready);
    assert_eq!(cold.rows[0].items.len(), 5);
    assert!(
        cold.rows[0]
            .items
            .iter()
            .all(|item| item.backdrop_iid.is_none())
    );
    home_fixture::refresh(&pool).await?;
    let response = server
        .get(v1::home::ROOT)
        .add_header("authorization", bearer.as_str())
        .await;
    response.assert_status_ok();
    let body: Value = response.json();
    assert!(!body.to_string().contains(&denied_art.to_string()));
    assert!(!body.to_string().contains("PRIVATE HOME TITLE"));
    let home = response.json::<ApiResponse<HomeResponse>>().data.unwrap();
    assert_eq!(home.layout_revision, 0);
    assert_eq!(
        home.suggestions.as_ref().unwrap().v1().unwrap().enrollment,
        HomeSuggestionEnrollment::Pending
    );
    assert_eq!(home.rows.len(), 1);
    let row = &home.rows[0];
    assert_eq!(row.state, HomeRowState::Ready, "{row:?}");
    assert_eq!(row.items.len(), 5);
    assert_eq!(
        row.items
            .iter()
            .filter(|item| item.media_id == MediaID::Movie(MovieID(id(1)))
                && item.backdrop_iid == Some(movie_art))
            .count(),
        2
    );
    let movie = row
        .items
        .iter()
        .find(|item| item.media_id == MediaID::Movie(MovieID(id(1))))
        .unwrap();
    assert_eq!(movie.backdrop_iid, Some(movie_art));
    assert_eq!(movie.playback.as_ref().unwrap().target_media_id, id(1));
    assert_eq!(movie.watch.as_ref().unwrap().position_seconds, Some(500.));
    let series = row
        .items
        .iter()
        .find(|item| item.media_id == MediaID::Series(SeriesID(id(1))))
        .unwrap();
    assert_eq!(series.backdrop_iid, Some(series_art));
    assert_eq!(
        series.playback.as_ref().unwrap().target_media_id,
        episode(1, 1)
    );
    for media in [id(2), id(3)] {
        let item = row
            .items
            .iter()
            .find(|item| item.media_id == MediaID::Movie(MovieID(media)))
            .unwrap();
        assert_eq!(
            item.backdrop_iid, None,
            "denied or absent art remains unknown"
        );
    }
    // Exercise the additive search transport alongside the same real account.
    let search = server.post(v1::media::SEARCH).add_header("authorization", bearer.as_str())
        .json(&json!({"text":"Alpha","fields":["title"],"group_type":"series","page_size":1})).await;
    search.assert_status_ok();
    let search: Value = search.json();
    assert_eq!(search["data"]["group_type"], "series");
    assert_eq!(search["data"]["total_groups"], 1);
    assert_eq!(
        search["data"]["groups"][0]["card"]["media_id"],
        json!({"Series":id(1)})
    );
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_production_empty_fixture_reads_layout_copy_and_existing_edit_routes(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let production = server(router.with_state(state.clone()))?;
    let (owner, token) =
        common::create_test_account(&production, &state, "home-owner").await?;
    let (_, other) =
        common::create_test_account(&production, &state, "home-other").await?;
    let bearer = format!("Bearer {token}");
    let other = format!("Bearer {other}");
    production
        .get(v1::home::ROOT)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let response = production
        .get(v1::home::ROOT)
        .add_header("authorization", bearer.as_str())
        .await;
    response.assert_status_ok();
    let response = response.json::<ApiResponse<HomeResponse>>().data.unwrap();
    assert!(matches!(response.catalog_status, HomeCatalogStatus::Ready));
    assert_eq!(response.rows.len(), 1);
    assert_eq!(response.rows[0].kind, HomeRowKind::ContinueWatching);
    assert!(!response.rows[0].can_copy);
    assert!(!response.taste.enabled);
    assert!(!response.taste.supported);
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM collection_definitions WHERE stable_key LIKE 'system:native-home:%'").fetch_one(&pool).await?,0);
    let capabilities: Value = production
        .get(v1::native::CAPABILITIES)
        .add_header("authorization", bearer.as_str())
        .await
        .json();
    assert_eq!(capabilities["data"]["home"]["version"], 1);
    assert_eq!(capabilities["data"]["history"]["version"], 1);
    assert!(capabilities["data"]["discovery_progress"].is_null());
    let cat = Arc::new(HomeCatalog::new(vec![HomeDefinition {
        row_key: "fixture_movies".into(),
        title: "Fixture movies".into(),
        reason: "Synthetic fixture".into(),
        rule: HomeRuleKind::RecentlyAddedMovies,
        requires_taste_consent: false,
    }])?);
    let fixture = server(
        home::routes(cat.clone())
            .route_layer(middleware::from_fn_with_state(
                state.clone(),
                auth::middleware::auth_middleware,
            ))
            .with_state(state.clone()),
    )?;
    let response = fixture
        .get("/api/v1/home?include_hidden=true")
        .add_header("authorization", bearer.as_str())
        .await;
    response.assert_status_ok();
    let response = response.json::<ApiResponse<HomeResponse>>().data.unwrap();
    assert_eq!(response.rows[1].state, HomeRowState::Hidden);
    let rows: Vec<_> = response
        .rows
        .iter()
        .map(|r| HomePreference {
            row_key: r.row_key.clone(),
            position: r.position,
            pinned: r.pinned,
            hidden: r.kind == HomeRowKind::Collection,
        })
        .collect();
    let layout = HomeLayoutRequest {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        expected_revision: response.layout_revision,
        expected_catalog_revision: response.catalog_revision.clone(),
        rows,
        suggestion_action: Some(HomeSuggestionAction::SaveChoices),
    };
    let saved = fixture
        .put(v1::home::LAYOUT)
        .add_header("authorization", bearer.as_str())
        .json(&layout)
        .await;
    saved.assert_status_ok();
    assert_eq!(
        saved
            .json::<ApiResponse<HomeLayoutResponse>>()
            .data
            .unwrap()
            .layout_revision,
        1
    );
    assert_eq!(
        fixture
            .get(v1::home::ROOT)
            .add_header("authorization", bearer.as_str())
            .await
            .json::<ApiResponse<HomeResponse>>()
            .data
            .unwrap()
            .rows
            .len(),
        1
    );
    let hidden = fixture
        .get("/api/v1/home?include_hidden=true")
        .add_header("authorization", bearer.as_str())
        .await
        .json::<ApiResponse<HomeResponse>>()
        .data
        .unwrap();
    assert_eq!(hidden.rows[1].state, HomeRowState::Hidden);
    assert!(hidden.rows[1].items.is_empty());
    assert_eq!(
        fixture
            .get("/api/v1/home?include_hidden=true")
            .add_header("authorization", other.as_str())
            .await
            .json::<ApiResponse<HomeResponse>>()
            .data
            .unwrap()
            .rows
            .len(),
        2
    );
    let request = HomeCopyRequest {
        schema_version: 1,
        request_id: Uuid::now_v7(),
        expected_catalog_revision: cat.revision().into(),
        title: "Detached fixture".into(),
    };
    fixture
        .post("/api/v1/home/rows/continue_watching:copy")
        .add_header("authorization", bearer.as_str())
        .json(&request)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    fixture
        .post("/api/v1/home/rows/fixture_movies:other")
        .add_header("authorization", bearer.as_str())
        .json(&request)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let copied = fixture
        .post("/api/v1/home/rows/fixture_movies:copy")
        .add_header("authorization", bearer.as_str())
        .json(&request)
        .await;
    copied.assert_status_ok();
    let copied = copied.json::<ApiResponse<HomeCopyResponse>>().data.unwrap();
    let id = copied.collection_id.unwrap();
    let collection_path = format!("/api/v1/collections/{}", id.0);
    production
        .get(&collection_path)
        .add_header("authorization", other.as_str())
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let mut rule: DynamicCollectionRule =
        cat.definition("fixture_movies").unwrap().rule(owner);
    rule.limit.max_items = Some(3);
    production.put(&collection_path).add_header("authorization",bearer.as_str()).json(&json!({"title":"Edited detached fixture","rule":rule,"expected_revision":copied.collection_revision})).await.assert_status_ok();
    let detail: Value = production
        .get(&format!("{collection_path}?include_rule=true"))
        .add_header("authorization", bearer.as_str())
        .await
        .json();
    assert!(detail.to_string().contains("Edited detached fixture"));
    fixture
        .get("/api/v1/home?limit=41")
        .add_header("authorization", bearer.as_str())
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let mut invalid = serde_json::to_value(&layout)?;
    invalid["taste_enabled"] = json!(true);
    fixture
        .put(v1::home::LAYOUT)
        .add_header("authorization", bearer.as_str())
        .json(&invalid)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let mut selected = layout.clone();
    selected.mutation_id = Uuid::now_v7();
    selected.expected_revision = 0;
    selected.rows[1].hidden = false;
    fixture
        .put(v1::home::LAYOUT)
        .add_header("authorization", other.as_str())
        .json(&selected)
        .await
        .assert_status_ok();
    // A blocked backing-row write must return a truthful unavailable row within
    // the shared evaluation budget, not fabricate an empty-success result.
    let mut blocked = pool.begin().await?;
    sqlx::query("LOCK TABLE collection_definitions IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocked)
        .await?;
    let timed = tokio::time::timeout(
        std::time::Duration::from_secs(12),
        fixture
            .get(v1::home::ROOT)
            .add_header("authorization", other.as_str()),
    )
    .await?;
    timed.assert_status_ok();
    let timed = timed.json::<ApiResponse<HomeResponse>>().data.unwrap();
    assert_eq!(timed.rows[1].state, HomeRowState::Unavailable);
    assert_eq!(
        timed.rows[1].unavailable_reason.as_deref(),
        Some("home_evaluation_timeout")
    );
    assert!(timed.rows[1].items.is_empty());
    blocked.rollback().await?;
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_http_does_not_expose_foreign_library_metadata_or_art(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let production = server(router.with_state(state.clone()))?;
    let (user, token) =
        common::create_test_account(&production, &state, "restricted-home")
            .await?;
    let bearer = format!("Bearer {token}");
    let permitted = Uuid::now_v7();
    let hidden = Uuid::now_v7();
    let hidden_art = Uuid::now_v7();
    let allowed_art = Uuid::now_v7();
    for (lib, title) in
        [(permitted, "Allowed title"), (hidden, "PRIVATE TITLE")]
    {
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY[$2])").bind(lib).bind(title).execute(&pool).await?;
        let movie = Uuid::now_v7();
        let file = Uuid::now_v7();
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,$4,10)").bind(file).bind(lib).bind(movie).bind(movie.to_string()).execute(&pool).await?;
        sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,$4,$5,1)").bind(movie).bind(lib).bind(file).bind(if lib==permitted{10_i64}else{20}).bind(title).execute(&pool).await?;
        let art = if lib == hidden {
            hidden_art
        } else {
            allowed_art
        };
        let art_path = if lib == hidden {
            "/private-home.jpg"
        } else {
            "/allowed-home.jpg"
        };
        sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster',$2,$3,'movie',100,150,0,0)")
            .bind(art).bind(art_path).bind(movie).execute(&pool).await?;
        sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,primary_poster_image_id) VALUES($1,$2,1,$3,$4,$5)")
            .bind(movie).bind(lib).bind(if lib==permitted{10_i64}else{20}).bind(title).bind(art).execute(&pool).await?;
    }
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(user).execute(&pool).await?;
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(user).bind(permitted).execute(&pool).await?;
    let catalog = Arc::new(HomeCatalog::new(vec![HomeDefinition {
        row_key: "fixture_movies".into(),
        title: "Fixture".into(),
        reason: "Fixture".into(),
        rule: HomeRuleKind::RecentlyAddedMovies,
        requires_taste_consent: false,
    }])?);
    let fixture = server(
        home::routes(catalog)
            .route_layer(middleware::from_fn_with_state(
                state.clone(),
                auth::middleware::auth_middleware,
            ))
            .with_state(state),
    )?;
    let offered = fixture
        .get("/api/v1/home?include_hidden=true")
        .add_header("authorization", bearer.as_str())
        .await
        .json::<ApiResponse<HomeResponse>>()
        .data
        .unwrap();
    let selected = HomeLayoutRequest {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        expected_revision: offered.layout_revision,
        expected_catalog_revision: offered.catalog_revision,
        rows: offered
            .rows
            .iter()
            .map(|r| HomePreference {
                row_key: r.row_key.clone(),
                hidden: false,
                pinned: r.pinned,
                position: r.position,
            })
            .collect(),
        suggestion_action: Some(HomeSuggestionAction::SaveChoices),
    };
    fixture
        .put(v1::home::LAYOUT)
        .add_header("authorization", bearer.as_str())
        .json(&selected)
        .await
        .assert_status_ok();
    let response = fixture
        .get("/api/v1/home?limit=1")
        .add_header("authorization", bearer.as_str())
        .await;
    response.assert_status_ok();
    let body: Value = response.json();
    assert!(!body.to_string().contains("PRIVATE"));
    assert!(!body.to_string().contains(&hidden.to_string()));
    assert!(!body.to_string().contains(&hidden_art.to_string()));
    assert!(!body.to_string().contains("/private-home.jpg"));
    let typed = response.json::<ApiResponse<HomeResponse>>().data.unwrap();
    assert_eq!(typed.rows[1].state, HomeRowState::Ready, "{typed:?}");
    assert_eq!(typed.rows[1].items.len(), 1);
    assert_eq!(typed.rows[1].items[0].title, "Allowed title");
    assert_eq!(typed.rows[1].items[0].poster_iid, Some(allowed_art));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn production_suggestions_require_explicit_save_and_skip_stays_continue_only(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let server = server(router.with_state(state.clone()))?;
    let (_, token) =
        common::create_test_account(&server, &state, "suggestions-owner")
            .await?;
    let bearer = format!("Bearer {token}");
    let offered = server
        .get("/api/v1/home?include_hidden=true")
        .add_header("authorization", bearer.as_str())
        .await;
    offered.assert_status_ok();
    let offered = offered.json::<ApiResponse<HomeResponse>>().data.unwrap();
    let support = offered.suggestions.as_ref().unwrap().v1().unwrap();
    assert_eq!(support.enrollment, HomeSuggestionEnrollment::Pending);
    assert_eq!(support.recommended_row_keys.len(), 4);
    assert_eq!(offered.rows.len(), 17);
    assert!(
        offered
            .rows
            .iter()
            .skip(1)
            .all(|row| row.state == HomeRowState::Hidden
                && row.items.is_empty()
                && row.collection_id.is_none())
    );
    // Reading picker defaults never seeds or selects any source collection.
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM collection_definitions WHERE stable_key LIKE 'system:native-home:%'").fetch_one(&pool).await?,0);
    let mut request = HomeLayoutRequest {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        expected_revision: offered.layout_revision,
        expected_catalog_revision: offered.catalog_revision.clone(),
        suggestion_action: Some(HomeSuggestionAction::Skip),
        rows: offered
            .rows
            .iter()
            .map(|r| HomePreference {
                row_key: r.row_key.clone(),
                hidden: r.hidden,
                pinned: r.pinned,
                position: r.position,
            })
            .collect(),
    };
    let skipped = server
        .put(v1::home::LAYOUT)
        .add_header("authorization", bearer.as_str())
        .json(&request)
        .await;
    skipped.assert_status_ok();
    let skipped = skipped
        .json::<ApiResponse<HomeLayoutResponse>>()
        .data
        .unwrap();
    assert_eq!(
        skipped.suggestion_enrollment,
        Some(HomeSuggestionEnrollment::Skipped)
    );
    let read = server
        .get(v1::home::ROOT)
        .add_header("authorization", bearer.as_str())
        .await
        .json::<ApiResponse<HomeResponse>>()
        .data
        .unwrap();
    assert_eq!(read.rows.len(), 1);
    assert_eq!(read.rows[0].kind, HomeRowKind::ContinueWatching);
    request.mutation_id = Uuid::now_v7();
    request.expected_revision = skipped.layout_revision;
    request.suggestion_action = Some(HomeSuggestionAction::SaveChoices);
    for row in &mut request.rows {
        if support.recommended_row_keys.contains(&row.row_key) {
            row.hidden = false;
        }
    }
    let saved = server
        .put(v1::home::LAYOUT)
        .add_header("authorization", bearer.as_str())
        .json(&request)
        .await;
    saved.assert_status_ok();
    let saved = saved
        .json::<ApiResponse<HomeLayoutResponse>>()
        .data
        .unwrap();
    let read = server
        .get(v1::home::ROOT)
        .add_header("authorization", bearer.as_str())
        .await
        .json::<ApiResponse<HomeResponse>>()
        .data
        .unwrap();
    assert_eq!(
        read.suggestions.as_ref().unwrap().v1().unwrap().enrollment,
        HomeSuggestionEnrollment::Configured
    );
    assert_eq!(read.rows.len(), 5);
    assert!(
        read.rows
            .iter()
            .skip(1)
            .all(|r| support.recommended_row_keys.contains(&r.row_key)
                && r.state == HomeRowState::Empty)
    );
    // Explicit saved zero remains configured and never reselects the four.
    request.mutation_id = Uuid::now_v7();
    request.expected_revision = saved.layout_revision;
    for row in &mut request.rows {
        if row.row_key != "continue_watching" {
            row.hidden = true;
        }
    }
    server
        .put(v1::home::LAYOUT)
        .add_header("authorization", bearer.as_str())
        .json(&request)
        .await
        .assert_status_ok();
    let read = server
        .get(v1::home::ROOT)
        .add_header("authorization", bearer.as_str())
        .await
        .json::<ApiResponse<HomeResponse>>()
        .data
        .unwrap();
    assert_eq!(read.rows.len(), 1);
    assert_eq!(
        read.suggestions.unwrap().v1().unwrap().enrollment,
        HomeSuggestionEnrollment::Configured
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn attached_collection_routes_preserve_identity_hidden_metadata_and_replay(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::domain::home::collection_row_key;
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let server = server(router.with_state(state.clone()))?;
    let (_, token) =
        common::create_test_account(&server, &state, "source-owner").await?;
    let (_, other) =
        common::create_test_account(&server, &state, "source-other").await?;
    let bearer = format!("Bearer {token}");
    let offered = server
        .get("/api/v1/home?include_hidden=true")
        .add_header("authorization", bearer.as_str())
        .await
        .json::<ApiResponse<HomeResponse>>()
        .data
        .unwrap();
    assert_eq!(offered.row_sources.as_ref().unwrap().max_rows, 33);
    let copied = server
        .post("/api/v1/home/rows/recently_added_movies:copy")
        .add_header("authorization", bearer.as_str())
        .json(&HomeCopyRequest {
            schema_version: 1,
            request_id: Uuid::now_v7(),
            expected_catalog_revision: offered.catalog_revision.clone(),
            title: "My row source".into(),
        })
        .await;
    copied.assert_status_ok();
    let id = copied
        .json::<ApiResponse<HomeCopyResponse>>()
        .data
        .unwrap()
        .collection_id
        .unwrap();
    let mut rows: Vec<_> = offered
        .rows
        .iter()
        .map(|r| HomePreference {
            row_key: r.row_key.clone(),
            hidden: r.hidden,
            pinned: r.pinned,
            position: r.position,
        })
        .collect();
    rows.push(HomePreference {
        row_key: collection_row_key(id),
        hidden: true,
        pinned: false,
        position: rows.len() as u32,
    });
    let request = HomeAttachRequest {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        expected_revision: offered.layout_revision,
        expected_catalog_revision: offered.catalog_revision,
        collection_id: id,
        rows,
    };
    server
        .post(v1::home::ATTACH)
        .json(&request)
        .await
        .assert_status_unauthorized();
    server
        .post(v1::home::ATTACH)
        .add_header("authorization", format!("Bearer {other}"))
        .json(&request)
        .await
        .assert_status_not_found();
    let added = server
        .post(v1::home::ATTACH)
        .add_header("authorization", bearer.as_str())
        .json(&request)
        .await;
    added.assert_status_ok();
    let added = added
        .json::<ApiResponse<HomeSourceMutationResponse>>()
        .data
        .unwrap();
    assert!(added.source_present);
    sqlx::query("UPDATE collection_definitions SET title='Edited source title',revision=revision+1 WHERE id=$1").bind(id.0).execute(&pool).await?;
    let read = server
        .get("/api/v1/home?include_hidden=true")
        .add_header("authorization", bearer.as_str())
        .await;
    read.assert_status_ok();
    let read = read.json::<ApiResponse<HomeResponse>>().data.unwrap();
    let row = read
        .rows
        .iter()
        .find(|r| r.row_key == collection_row_key(id))
        .unwrap();
    assert_eq!(row.title, "Edited source title");
    assert_eq!(row.state, HomeRowState::Hidden);
    assert!(!row.can_copy && row.items.is_empty());
    assert!(matches!(
        &row.source,
        Some(HomeRowSource::Collection {
            window_limit: None,
            membership_fingerprint: None,
            ..
        })
    ));
    assert_eq!(read.catalog_revision, added.layout.catalog_revision);
    sqlx::query("UPDATE collection_definitions SET archived_at=now(),revision=revision+1 WHERE id=$1").bind(id.0).execute(&pool).await?;
    let read = server
        .get("/api/v1/home?include_hidden=true")
        .add_header("authorization", bearer.as_str())
        .await
        .json::<ApiResponse<HomeResponse>>()
        .data
        .unwrap();
    let row = read
        .rows
        .iter()
        .find(|r| r.row_key == collection_row_key(id))
        .unwrap();
    assert_eq!(row.state, HomeRowState::Unavailable);
    assert!(
        row.collection_id.is_none()
            && row.source.is_none()
            && row.items.is_empty()
    );
    assert_eq!(row.title, "Collection unavailable");
    let removed = server
        .post(v1::home::DETACH)
        .add_header("authorization", bearer.as_str())
        .json(&HomeDetachRequest {
            schema_version: 1,
            mutation_id: Uuid::now_v7(),
            expected_revision: read.layout_revision,
            expected_catalog_revision: read.catalog_revision,
            collection_id: id,
        })
        .await;
    removed.assert_status_ok();
    assert!(
        !removed
            .json::<ApiResponse<HomeSourceMutationResponse>>()
            .data
            .unwrap()
            .source_present
    );
    let replay = server
        .post(v1::home::ATTACH)
        .add_header("authorization", bearer.as_str())
        .json(&request)
        .await;
    replay.assert_status_ok();
    let replay = replay
        .json::<ApiResponse<HomeSourceMutationResponse>>()
        .data
        .unwrap();
    assert!(!replay.source_present && replay.layout.replayed);
    assert_eq!(replay.layout.receipt.mutation_id, request.mutation_id);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn optional_resume_projects_episode_without_operational_playback_state(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let server = server(router.with_state(state.clone()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "episode-row-owner")
            .await?;
    let bearer = format!("Bearer {token}");
    let lib = Uuid::now_v7();
    let series = Uuid::now_v7();
    let season = Uuid::now_v7();
    let episode = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Series','tvshows',ARRAY['/fixture'])").bind(lib).execute(&pool).await?;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,500,'Resume series')").bind(series).bind(lib).execute(&pool).await?;
    sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,500,$3)").bind(season).bind(series).bind(lib).execute(&pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,$4,10)").bind(file).bind(lib).bind(episode).bind(file.to_string()).execute(&pool).await?;
    sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,1,500)").bind(episode).bind(series).bind(season).bind(file).execute(&pool).await?;
    sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name) VALUES($1,501,'Episode in progress')").bind(episode).execute(&pool).await?;
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,3,50,100,1234,1234)").bind(owner).bind(episode).execute(&pool).await?;
    let offered = server
        .get("/api/v1/home?include_hidden=true")
        .add_header("authorization", bearer.as_str())
        .await
        .json::<ApiResponse<HomeResponse>>()
        .data
        .unwrap();
    server
        .put(v1::home::LAYOUT)
        .add_header("authorization", bearer.as_str())
        .json(&HomeLayoutRequest {
            schema_version: 1,
            mutation_id: Uuid::now_v7(),
            expected_revision: offered.layout_revision,
            expected_catalog_revision: offered.catalog_revision,
            rows: offered
                .rows
                .iter()
                .map(|r| HomePreference {
                    row_key: r.row_key.clone(),
                    hidden: r.row_key != "resume_progress",
                    pinned: r.pinned,
                    position: r.position,
                })
                .collect(),
            suggestion_action: Some(HomeSuggestionAction::SaveChoices),
        })
        .await
        .assert_status_ok();
    let read = server
        .get(v1::home::ROOT)
        .add_header("authorization", bearer.as_str())
        .await;
    read.assert_status_ok();
    let read = read.json::<ApiResponse<HomeResponse>>().data.unwrap();
    assert_eq!(read.rows.len(), 1);
    assert_eq!(read.rows[0].kind, HomeRowKind::Collection);
    assert_eq!(read.rows[0].state, HomeRowState::Ready, "{read:?}");
    assert_eq!(read.rows[0].items[0].title, "Episode in progress");
    assert_eq!(
        read.rows[0].items[0].media_id,
        ferrex_core::types::MediaID::Episode(ferrex_core::types::EpisodeID(
            episode
        ))
    );
    assert!(read.rows[0].items[0].playback.is_none());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_channels_negotiated_http_keeps_legacy_recovery_and_filters_unavailable_ids(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{api::types::channels::*, domain::home::CHANNELS_ROW};
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let server = server(router.with_state(state.clone()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "home-channels-owner")
            .await?;
    let bearer = format!("Bearer {token}");
    let (foreign, _) =
        common::create_test_account(&server, &state, "home-channels-foreign")
            .await?;
    let mut ids = Vec::new();
    for account in [owner, owner, foreign] {
        let id = Uuid::now_v7();
        let definition = PersonalChannelDefinitionV2 {
            id,
            schema_version: PERSONAL_CHANNEL_SCHEMA_VERSION,
            revision: 1,
            title: "PRIVATE CHANNEL LABEL MUST NOT LEAK".into(),
            archived: false,
            source_order: SourceOrder::Ordered,
            turn_length: TurnLength::OneItem,
            sources: vec![],
            follow_role: None,
        };
        let session = PersonalChannelSessionV2 {
            id: Uuid::now_v7(),
            channel_id: id,
            schema_version: PERSONAL_CHANNEL_SCHEMA_VERSION,
            revision: 0,
            definition_revision: 1,
            scheduler_revision: 0,
            status: PersonalSessionStatus::Paused,
            round: RoundState {
                round_id: Uuid::now_v7(),
                number: 0,
                source_ids: vec![],
                next_index: 0,
                visited_source_ids: vec![],
            },
            current_turn: None,
            item_index: 0,
            position_ms: 0,
            duration_ms: None,
            ticket: None,
            source_states: vec![],
            future: ChannelForecastV2::default(),
        };
        sqlx::query("INSERT INTO channels(id,owner_id,document) VALUES($1,$2,$3)")
            .bind(id).bind(account).bind(json!({"kind":"personal","definition":definition,"session":session})).execute(&pool).await?;
        ids.push(id);
    }
    server
        .get("/api/v1/home?sources_version=2")
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .get("/api/v1/home?sources_version=9")
        .add_header("authorization", &bearer)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let before = server
        .get("/api/v1/home?include_hidden=true")
        .add_header("authorization", &bearer)
        .await;
    before.assert_status_ok();
    let before = before.json::<ApiResponse<HomeResponse>>().data.unwrap();
    assert_eq!(before.schema_version, 1);
    assert!(before.row_sources.as_ref().unwrap().channels.is_some());
    assert!(!before.rows.iter().any(|r| r.row_key == CHANNELS_ROW));
    let opt_in_empty = server
        .get("/api/v1/home?include_hidden=true&sources_version=2")
        .add_header("authorization", &bearer)
        .await;
    opt_in_empty.assert_status_ok();
    assert!(
        !opt_in_empty
            .json::<ApiResponse<HomeResponse>>()
            .data
            .unwrap()
            .rows
            .iter()
            .any(|r| r.row_key == CHANNELS_ROW),
        "negotiation alone must not create a Channels row"
    );
    let legacy = HomeLayoutRequest {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        expected_revision: before.layout_revision,
        expected_catalog_revision: before.catalog_revision.clone(),
        rows: before
            .rows
            .iter()
            .map(|r| HomePreference {
                row_key: r.row_key.clone(),
                hidden: r.hidden,
                pinned: r.pinned,
                position: r.position,
            })
            .collect(),
        suggestion_action: Some(HomeSuggestionAction::Skip),
    };
    let old = server
        .put(v1::home::LAYOUT)
        .add_header("authorization", &bearer)
        .json(&legacy)
        .await;
    old.assert_status_ok();
    let old = old.json::<ApiResponse<HomeLayoutResponse>>().data.unwrap();
    let mut rows = old.rows.clone();
    rows.push(HomePreference {
        row_key: CHANNELS_ROW.into(),
        hidden: false,
        pinned: false,
        position: rows.len() as u32,
    });
    let mut command = HomeLayoutRequestV2 {
        schema_version: 2,
        mutation_id: Uuid::now_v7(),
        expected_revision: old.layout_revision,
        expected_catalog_revision: old.catalog_revision,
        rows,
        suggestion_action: Some(HomeSuggestionAction::SaveChoices),
        channels: HomeChannelsChangeV1::Set {
            channel_ids: vec![ids[0], ids[2]],
        },
    };
    server
        .put(v1::home::LAYOUT)
        .add_header("authorization", &bearer)
        .json(&command)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    command.channels = HomeChannelsChangeV1::Set {
        channel_ids: ids[..2].to_vec(),
    };
    let response = server
        .put(v1::home::LAYOUT)
        .add_header("authorization", &bearer)
        .json(&command)
        .await;
    response.assert_status_ok();
    let changed = response
        .json::<ApiResponse<HomeLayoutResponse>>()
        .data
        .unwrap();
    assert_eq!(changed.schema_version, 2);
    assert!(changed.rows.iter().any(|r| r.row_key == CHANNELS_ROW));
    let sources_before: Value = sqlx::query_scalar(
        "SELECT source_config FROM native_home_preferences WHERE account_id=$1",
    )
    .bind(owner)
    .fetch_one(&pool)
    .await?;
    let read = server
        .get("/api/v1/home?include_hidden=true&limit=20&sources_version=2")
        .add_header("authorization", &bearer)
        .await;
    read.assert_status_ok();
    let read = read.json::<ApiResponse<HomeResponse>>().data.unwrap();
    assert_eq!(read.schema_version, 2);
    let channel_row = read
        .rows
        .iter()
        .find(|r| r.row_key == CHANNELS_ROW)
        .unwrap();
    assert_eq!(channel_row.kind, HomeRowKind::Channels);
    assert_eq!(
        channel_row.state,
        HomeRowState::Ready,
        "empty owned channels remain eligible"
    );
    assert!(
        channel_row.items.is_empty()
            && !channel_row.can_copy
            && channel_row.collection_id.is_none()
    );
    assert!(
        matches!(&channel_row.source,Some(HomeRowSource::Channels { version:1,channel_ids }) if channel_ids==&ids[..2])
    );
    let legacy_read = server
        .get("/api/v1/home?include_hidden=true")
        .add_header("authorization", &bearer)
        .await;
    legacy_read.assert_status_ok();
    let legacy_read = legacy_read
        .json::<ApiResponse<HomeResponse>>()
        .data
        .unwrap();
    assert_eq!(legacy_read.schema_version, 1);
    assert!(!legacy_read.rows.iter().any(|r| r.row_key == CHANNELS_ROW));
    assert_eq!(legacy_read.catalog_revision, before.catalog_revision);
    assert_eq!(
        legacy_read
            .rows
            .iter()
            .map(|r| r.position)
            .collect::<Vec<_>>(),
        (0..legacy_read.rows.len() as u32).collect::<Vec<_>>()
    );
    let replay = server
        .put(v1::home::LAYOUT)
        .add_header("authorization", &bearer)
        .json(&legacy)
        .await;
    replay.assert_status_ok();
    assert!(
        replay
            .json::<ApiResponse<HomeLayoutResponse>>()
            .data
            .unwrap()
            .replayed
    );
    let mut fresh = legacy;
    fresh.mutation_id = Uuid::now_v7();
    let refused = server
        .put(v1::home::LAYOUT)
        .add_header("authorization", &bearer)
        .json(&fresh)
        .await;
    refused.assert_status(StatusCode::CONFLICT);
    assert!(
        refused
            .json::<Value>()
            .to_string()
            .contains("home_source_version_required")
    );
    sqlx::query("UPDATE channels SET owner_id=$2 WHERE id=ANY($1)")
        .bind(&ids[..2])
        .bind(foreign)
        .execute(&pool)
        .await?;
    let filtered = server
        .get("/api/v1/home?sources_version=2")
        .add_header("authorization", &bearer)
        .await;
    filtered.assert_status_ok();
    assert!(
        !filtered
            .json::<Value>()
            .to_string()
            .contains("PRIVATE CHANNEL LABEL")
    );
    let filtered = filtered.json::<ApiResponse<HomeResponse>>().data.unwrap();
    let channel_row = filtered
        .rows
        .iter()
        .find(|r| r.row_key == CHANNELS_ROW)
        .unwrap();
    assert_eq!(channel_row.state, HomeRowState::Unavailable);
    assert!(
        matches!(&channel_row.source,Some(HomeRowSource::Channels { channel_ids,.. }) if channel_ids.is_empty())
    );
    assert_eq!(sqlx::query_scalar::<_,Value>("SELECT source_config FROM native_home_preferences WHERE account_id=$1").bind(owner).fetch_one(&pool).await?,sources_before);
    let keep = HomeLayoutRequestV2 {
        schema_version: 2,
        mutation_id: Uuid::now_v7(),
        expected_revision: changed.layout_revision,
        expected_catalog_revision: changed.catalog_revision,
        rows: changed.rows,
        suggestion_action: None,
        channels: HomeChannelsChangeV1::Keep,
    };
    server
        .put(v1::home::LAYOUT)
        .add_header("authorization", &bearer)
        .json(&keep)
        .await
        .assert_status_ok();
    let mut replay = command.clone();
    replay.channels = HomeChannelsChangeV1::Set {
        channel_ids: vec![ids[0]],
    };
    server
        .put(v1::home::LAYOUT)
        .add_header("authorization", &bearer)
        .json(&replay)
        .await
        .assert_status(StatusCode::CONFLICT);
    server
        .put(v1::home::LAYOUT)
        .add_header("authorization", &bearer)
        .json(&command)
        .await
        .assert_status_ok();
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM channel_modes WHERE owner_id=$1"
        )
        .bind(owner)
        .fetch_one(&pool)
        .await?,
        0
    );
    Ok(())
}

async fn management_retained_channels(
    pool: &PgPool,
    owner: Uuid,
    count: usize,
) -> Result<Vec<Uuid>> {
    use ferrex_core::api::types::channels::*;
    let mut ids = Vec::new();
    for _ in 0..count {
        let id = Uuid::now_v7();
        let definition = PersonalChannelDefinitionV2 {
            id,
            schema_version: PERSONAL_CHANNEL_SCHEMA_VERSION,
            revision: 1,
            title: "PRIVATE MANAGEMENT LABEL".into(),
            archived: false,
            source_order: SourceOrder::Ordered,
            turn_length: TurnLength::OneItem,
            sources: vec![],
            follow_role: None,
        };
        let session = PersonalChannelSessionV2 {
            id: Uuid::now_v7(),
            channel_id: id,
            schema_version: PERSONAL_CHANNEL_SCHEMA_VERSION,
            revision: 0,
            definition_revision: 1,
            scheduler_revision: 0,
            status: PersonalSessionStatus::Paused,
            round: RoundState {
                round_id: Uuid::now_v7(),
                number: 0,
                source_ids: vec![],
                next_index: 0,
                visited_source_ids: vec![],
            },
            current_turn: None,
            item_index: 0,
            position_ms: 0,
            duration_ms: None,
            ticket: None,
            source_states: vec![],
            future: ChannelForecastV2::default(),
        };
        sqlx::query("INSERT INTO channels(id,owner_id,document) VALUES($1,$2,$3)").bind(id).bind(owner)
            .bind(json!({"kind":"personal","definition":definition,"session":session})).execute(pool).await?;
        ids.push(id);
    }
    Ok(ids)
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_management_http_exposes_complete_own_config_and_current_replay_projection(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::domain::home::CHANNELS_ROW;
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let server = server(router.with_state(state.clone()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "management-owner")
            .await?;
    let (foreign, foreign_token) =
        common::create_test_account(&server, &state, "management-foreign")
            .await?;
    let bearer = format!("Bearer {token}");
    let other_bearer = format!("Bearer {foreign_token}");
    let path = "/api/v1/home?include_hidden=true&sources_version=2";
    let initial = server.get(path).add_header("authorization", &bearer).await;
    initial.assert_status_ok();
    let initial = initial.json::<ApiResponse<HomeResponse>>().data.unwrap();
    assert_eq!(
        initial.channels_config_v1,
        Some(HomeChannelsConfigStateV1::NotConfigured)
    );
    let ids = management_retained_channels(&pool, owner, 3).await?;
    let mut rows: Vec<_> = initial
        .rows
        .iter()
        .map(|r| HomePreference {
            row_key: r.row_key.clone(),
            hidden: r.hidden,
            pinned: r.pinned,
            position: r.position,
        })
        .collect();
    rows.push(HomePreference {
        row_key: CHANNELS_ROW.into(),
        hidden: false,
        pinned: false,
        position: rows.len() as u32,
    });
    let original = HomeLayoutRequestV2 {
        schema_version: 2,
        mutation_id: Uuid::now_v7(),
        expected_revision: initial.layout_revision,
        expected_catalog_revision: initial.catalog_revision,
        rows,
        suggestion_action: Some(HomeSuggestionAction::SaveChoices),
        channels: HomeChannelsChangeV1::Set {
            channel_ids: ids[..2].to_vec(),
        },
    };
    let first = server
        .put(v1::home::LAYOUT)
        .add_header("authorization", &bearer)
        .json(&original)
        .await;
    first.assert_status_ok();
    let first = first
        .json::<ApiResponse<HomeLayoutResponse>>()
        .data
        .unwrap();
    assert_eq!(
        first.channels_config_v1,
        Some(HomeChannelsConfigStateV1::Configured {
            config: HomeChannelsConfigV1 {
                version: 1,
                channel_ids: ids[..2].to_vec()
            }
        })
    );
    sqlx::query("UPDATE channels SET owner_id=$2 WHERE id=$1")
        .bind(ids[1])
        .bind(foreign)
        .execute(&pool)
        .await?;
    let read = server.get(path).add_header("authorization", &bearer).await;
    read.assert_status_ok();
    assert!(
        !read
            .json::<Value>()
            .to_string()
            .contains("PRIVATE MANAGEMENT LABEL")
    );
    let read = read.json::<ApiResponse<HomeResponse>>().data.unwrap();
    let row = read
        .rows
        .iter()
        .find(|r| r.row_key == CHANNELS_ROW)
        .unwrap();
    assert!(
        matches!(&row.source,Some(HomeRowSource::Channels {channel_ids,..}) if channel_ids==&vec![ids[0]])
    );
    assert_eq!(read.channels_config_v1, first.channels_config_v1);
    let other = server
        .get(path)
        .add_header("authorization", &other_bearer)
        .await;
    other.assert_status_ok();
    let other = other.json::<ApiResponse<HomeResponse>>().data.unwrap();
    assert_eq!(
        other.channels_config_v1,
        Some(HomeChannelsConfigStateV1::NotConfigured)
    );
    assert!(!serde_json::to_string(&other)?.contains(&ids[1].to_string()));
    let new_order = vec![ids[2], ids[1], ids[0]];
    let changed = HomeLayoutRequestV2 {
        schema_version: 2,
        mutation_id: Uuid::now_v7(),
        expected_revision: read.layout_revision,
        expected_catalog_revision: read.catalog_revision,
        rows: read
            .rows
            .iter()
            .map(|r| HomePreference {
                row_key: r.row_key.clone(),
                hidden: r.hidden,
                pinned: r.pinned,
                position: r.position,
            })
            .collect(),
        suggestion_action: None,
        channels: HomeChannelsChangeV1::Set {
            channel_ids: new_order.clone(),
        },
    };
    let current = server
        .put(v1::home::LAYOUT)
        .add_header("authorization", &bearer)
        .json(&changed)
        .await;
    current.assert_status_ok();
    let current = current
        .json::<ApiResponse<HomeLayoutResponse>>()
        .data
        .unwrap();
    let replay = server
        .put(v1::home::LAYOUT)
        .add_header("authorization", &bearer)
        .json(&original)
        .await;
    replay.assert_status_ok();
    let replay = replay
        .json::<ApiResponse<HomeLayoutResponse>>()
        .data
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.layout_revision, current.layout_revision);
    assert_eq!(replay.receipt.revision, first.receipt.revision);
    assert_eq!(
        replay.channels_config_v1,
        Some(HomeChannelsConfigStateV1::Configured {
            config: HomeChannelsConfigV1 {
                version: 1,
                channel_ids: new_order
            }
        })
    );
    let legacy = server
        .get("/api/v1/home?include_hidden=true")
        .add_header("authorization", &bearer)
        .await;
    legacy.assert_status_ok();
    assert!(
        legacy.json::<Value>()["data"]
            .get("channels_config_v1")
            .is_none()
    );
    let mut rows = current.rows;
    rows.retain(|r| r.row_key != CHANNELS_ROW);
    for (i, r) in rows.iter_mut().enumerate() {
        r.position = i as u32;
    }
    let remove = HomeLayoutRequestV2 {
        schema_version: 2,
        mutation_id: Uuid::now_v7(),
        expected_revision: current.layout_revision,
        expected_catalog_revision: current.catalog_revision,
        rows,
        suggestion_action: None,
        channels: HomeChannelsChangeV1::Remove,
    };
    let removed = server
        .put(v1::home::LAYOUT)
        .add_header("authorization", &bearer)
        .json(&remove)
        .await;
    removed.assert_status_ok();
    assert_eq!(
        removed
            .json::<ApiResponse<HomeLayoutResponse>>()
            .data
            .unwrap()
            .channels_config_v1,
        Some(HomeChannelsConfigStateV1::NotConfigured)
    );
    server
        .get(path)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    Ok(())
}
