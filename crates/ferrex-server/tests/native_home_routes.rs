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
fn server(router: Router) -> Result<TestServer> {
    TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))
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
    assert!(matches!(
        response.catalog_status,
        HomeCatalogStatus::Unconfigured
    ));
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
        .get(v1::home::ROOT)
        .add_header("authorization", bearer.as_str())
        .await;
    response.assert_status_ok();
    let response = response.json::<ApiResponse<HomeResponse>>().data.unwrap();
    assert_eq!(response.rows[1].state, HomeRowState::Empty);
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
            .get(v1::home::ROOT)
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
