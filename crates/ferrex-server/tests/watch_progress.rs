use anyhow::Result;
use axum::Router;
use axum::http::StatusCode;
use axum_test::TestServer;
use ferrex_core::api::routes::{utils as route_utils, v1};
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use serde_json::json;
use sqlx::PgPool;
use std::net::SocketAddr;
use tempfile::TempDir;
use uuid::Uuid;

mod common;
use common::build_test_app_with_hooks;

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

fn extract_token_field<'a>(body: &'a serde_json::Value, key: &str) -> &'a str {
    body["data"][key]
        .as_str()
        .unwrap_or_else(|| panic!("{key} missing"))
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

async fn seed_library(pool: &PgPool, id: Uuid, library_type: &str) {
    sqlx::query(
        r#"
        INSERT INTO libraries (id, name, library_type, paths)
        VALUES ($1, $2, $3, ARRAY['/tmp'])
        "#,
    )
    .bind(id)
    .bind(format!("test-{library_type}-{id}"))
    .bind(library_type)
    .execute(pool)
    .await
    .expect("insert library");
}

async fn seed_movie(
    pool: &PgPool,
    library_id: Uuid,
    movie_id: Uuid,
    file_id: Uuid,
    tmdb_id: i64,
    title: &str,
) {
    sqlx::query(
        r#"
        INSERT INTO media_files (
            id, library_id, media_id, media_type, file_path, filename, file_size
        ) VALUES ($1, $2, $3, 'movie', $4, $5, 123)
        "#,
    )
    .bind(file_id)
    .bind(library_id)
    .bind(movie_id)
    .bind(format!("/tmp/{file_id}.mkv"))
    .bind(format!("{file_id}.mkv"))
    .execute(pool)
    .await
    .expect("insert movie media_file");

    sqlx::query(
        r#"
        INSERT INTO movie_references (
            id, library_id, file_id, tmdb_id, title, batch_id
        ) VALUES ($1, $2, $3, $4, $5, 1)
        "#,
    )
    .bind(movie_id)
    .bind(library_id)
    .bind(file_id)
    .bind(tmdb_id)
    .bind(title)
    .execute(pool)
    .await
    .expect("insert movie_reference");
}

async fn seed_series(
    pool: &PgPool,
    library_id: Uuid,
    series_id: Uuid,
    tmdb_id: i64,
    title: &str,
) {
    sqlx::query(
        r#"
        INSERT INTO series (id, library_id, tmdb_id, title)
        VALUES ($1, $2, $3, $4)
        "#,
    )
    .bind(series_id)
    .bind(library_id)
    .bind(tmdb_id)
    .bind(title)
    .execute(pool)
    .await
    .expect("insert series");
}

async fn seed_season(
    pool: &PgPool,
    library_id: Uuid,
    series_id: Uuid,
    season_id: Uuid,
    tmdb_series_id: i64,
    season_number: i16,
) {
    sqlx::query(
        r#"
        INSERT INTO season_references (
            id, series_id, season_number, tmdb_series_id, library_id
        ) VALUES ($1, $2, $3, $4, $5)
        "#,
    )
    .bind(season_id)
    .bind(series_id)
    .bind(season_number)
    .bind(tmdb_series_id)
    .bind(library_id)
    .execute(pool)
    .await
    .expect("insert season_reference");
}

async fn seed_episode(
    pool: &PgPool,
    library_id: Uuid,
    series_id: Uuid,
    season_id: Uuid,
    episode_id: Uuid,
    file_id: Uuid,
    tmdb_series_id: i64,
    season_number: i16,
    episode_number: i16,
    title: &str,
) {
    sqlx::query(
        r#"
        INSERT INTO media_files (
            id, library_id, media_id, media_type, file_path, filename, file_size
        ) VALUES ($1, $2, $3, 'episode', $4, $5, 456)
        "#,
    )
    .bind(file_id)
    .bind(library_id)
    .bind(episode_id)
    .bind(format!("/tmp/{file_id}.mkv"))
    .bind(format!("{file_id}.mkv"))
    .execute(pool)
    .await
    .expect("insert episode media_file");

    sqlx::query(
        r#"
        INSERT INTO episode_references (
            id, series_id, season_id, file_id,
            season_number, episode_number, tmdb_series_id
        ) VALUES ($1, $2, $3, $4, $5, $6, $7)
        "#,
    )
    .bind(episode_id)
    .bind(series_id)
    .bind(season_id)
    .bind(file_id)
    .bind(season_number)
    .bind(episode_number)
    .bind(tmdb_series_id)
    .execute(pool)
    .await
    .expect("insert episode_reference");

    sqlx::query(
        r#"
        INSERT INTO episode_metadata (
            episode_id, tmdb_id, series_tmdb_id,
            season_number, episode_number, name
        ) VALUES ($1, $2, $3, $4, $5, $6)
        "#,
    )
    .bind(episode_id)
    .bind(
        tmdb_series_id * 10_000
            + i64::from(season_number) * 100
            + i64::from(episode_number),
    )
    .bind(tmdb_series_id)
    .bind(i32::from(season_number))
    .bind(i32::from(episode_number))
    .bind(title)
    .execute(pool)
    .await
    .expect("insert episode_metadata");
}

async fn count_rows(
    pool: &PgPool,
    table: &str,
    user_id: Uuid,
    media_ids: Vec<Uuid>,
) -> Result<i64> {
    let sql = format!(
        r#"
        SELECT COUNT(*)
        FROM {table}
        WHERE user_id = $1 AND media_uuid = ANY($2::uuid[])
        "#
    );
    Ok(sqlx::query_scalar::<_, i64>(&sql)
        .bind(user_id)
        .bind(media_ids)
        .fetch_one(pool)
        .await?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn json_watch_routes_resolve_file_ids_and_synchronize_state_canonical_authorization(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _tempdir) = build_server(pool.clone()).await?;
    let (user_id, access_token) =
        common::create_test_account(&server, &state, "watch_recovery_user")
            .await?;

    let movie_library_id = Uuid::new_v4();
    seed_library(&pool, movie_library_id, "movies").await;

    let movie_id = Uuid::new_v4();
    let movie_file_id = Uuid::new_v4();
    seed_movie(
        &pool,
        movie_library_id,
        movie_id,
        movie_file_id,
        101,
        "Recovered Movie",
    )
    .await;

    let progress_response = server
        .post(v1::watch::UPDATE_PROGRESS)
        .add_header("Authorization", bearer(&access_token))
        .json(&json!({
            "media_id": movie_file_id,
            "position": 42.0,
            "duration": 120.0
        }))
        .await;
    progress_response.assert_status(StatusCode::NO_CONTENT);

    let stored = sqlx::query_as::<_, (Uuid, i16, f32, f32)>(
        r#"
        SELECT media_uuid, media_type, position, duration
        FROM user_watch_progress
        WHERE user_id = $1
        "#,
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(stored.0, movie_id);
    assert_eq!(stored.1, 0);
    assert_eq!(stored.2, 42.0);
    assert_eq!(stored.3, 120.0);

    let clear_path = route_utils::replace_param(
        v1::watch::CLEAR_PROGRESS,
        "{media_id}",
        movie_file_id.to_string(),
    );
    let clear_response = server
        .delete(&clear_path)
        .add_header("Authorization", bearer(&access_token))
        .await;
    clear_response.assert_status(StatusCode::NO_CONTENT);
    assert_eq!(
        count_rows(&pool, "user_watch_progress", user_id, vec![movie_id])
            .await?,
        0
    );

    let stream_progress_path = route_utils::replace_param(
        v1::stream::REPORT_PROGRESS,
        "{media_type}",
        "Movie",
    );
    let stream_progress_path = route_utils::replace_param(
        &stream_progress_path,
        "{id}",
        movie_file_id.to_string(),
    );
    let stream_progress_response = server
        .post(&stream_progress_path)
        .add_header("Authorization", bearer(&access_token))
        .json(&json!({
            "position": 50.0,
            "duration": 200.0
        }))
        .await;
    stream_progress_response.assert_status(StatusCode::NO_CONTENT);
    assert_eq!(
        count_rows(&pool, "user_watch_progress", user_id, vec![movie_id])
            .await?,
        1,
        "stream progress handler should resolve file ids to logical movie ids"
    );

    let clear_response = server
        .delete(&clear_path)
        .add_header("Authorization", bearer(&access_token))
        .await;
    clear_response.assert_status(StatusCode::NO_CONTENT);

    let exact_response = server
        .post(v1::watch::UPDATE_PROGRESS)
        .add_header("Authorization", bearer(&access_token))
        .json(&json!({
            "media_id": movie_file_id,
            "position": 95.0,
            "duration": 100.0
        }))
        .await;
    exact_response.assert_status(StatusCode::NO_CONTENT);
    assert_eq!(
        count_rows(&pool, "user_completed_media", user_id, vec![movie_id])
            .await?,
        1,
        "exactly 95% should be completed"
    );
    assert_eq!(
        count_rows(&pool, "user_watch_progress", user_id, vec![movie_id])
            .await?,
        0,
        "completed media should not remain in progress"
    );

    let complete_movie_id = Uuid::new_v4();
    let complete_movie_file_id = Uuid::new_v4();
    seed_movie(
        &pool,
        movie_library_id,
        complete_movie_id,
        complete_movie_file_id,
        102,
        "Complete Route Movie",
    )
    .await;
    let complete_path = route_utils::replace_param(
        v1::media::item::COMPLETE,
        "{id}",
        complete_movie_file_id.to_string(),
    );
    let complete_response = server
        .post(&complete_path)
        .add_header("Authorization", bearer(&access_token))
        .await;
    complete_response.assert_status(StatusCode::NO_CONTENT);
    assert_eq!(
        count_rows(
            &pool,
            "user_completed_media",
            user_id,
            vec![complete_movie_id]
        )
        .await?,
        1,
        "complete handler should resolve file ids to logical movie ids"
    );

    let watched_path = route_utils::replace_param(
        v1::watch::MOVIE_WATCHED,
        "{media_id}",
        complete_movie_file_id.to_string(),
    );
    let watched_response = server
        .post(&watched_path)
        .add_header("Authorization", bearer(&access_token))
        .await;
    watched_response.assert_status(StatusCode::NO_CONTENT);
    let unwatched_response = server
        .delete(&watched_path)
        .add_header("Authorization", bearer(&access_token))
        .await;
    unwatched_response.assert_status(StatusCode::NO_CONTENT);
    assert_eq!(
        count_rows(
            &pool,
            "user_completed_media",
            user_id,
            vec![complete_movie_id]
        )
        .await?,
        0,
        "movie unwatched route should clear completed state"
    );

    let tv_library_id = Uuid::new_v4();
    let series_id = Uuid::new_v4();
    let season_id = Uuid::new_v4();
    let episode_one_id = Uuid::new_v4();
    let episode_one_file_id = Uuid::new_v4();
    let episode_two_id = Uuid::new_v4();
    let episode_two_file_id = Uuid::new_v4();
    seed_library(&pool, tv_library_id, "tvshows").await;
    seed_series(&pool, tv_library_id, series_id, 2020, "Recovery Series").await;
    seed_season(&pool, tv_library_id, series_id, season_id, 2020, 1).await;
    seed_episode(
        &pool,
        tv_library_id,
        series_id,
        season_id,
        episode_one_id,
        episode_one_file_id,
        2020,
        1,
        1,
        "Pilot",
    )
    .await;
    seed_episode(
        &pool,
        tv_library_id,
        series_id,
        season_id,
        episode_two_id,
        episode_two_file_id,
        2020,
        1,
        2,
        "Second",
    )
    .await;

    let episode_progress = server
        .post(v1::watch::UPDATE_PROGRESS)
        .add_header("Authorization", bearer(&access_token))
        .json(&json!({
            "media_id": episode_one_file_id,
            "position": 120.0,
            "duration": 300.0
        }))
        .await;
    episode_progress.assert_status(StatusCode::NO_CONTENT);

    let identity = sqlx::query_as::<_, (Uuid, bool)>(
        r#"
        SELECT last_media_uuid, is_completed
        FROM user_episode_state
        WHERE user_id = $1
          AND tmdb_series_id = $2
          AND season_number = $3
          AND episode_number = $4
        "#,
    )
    .bind(user_id)
    .bind(2020_i64)
    .bind(1_i16)
    .bind(1_i16)
    .fetch_one(&pool)
    .await?;
    assert_eq!(identity.0, episode_one_file_id);
    assert!(!identity.1);
    assert_eq!(
        count_rows(&pool, "user_watch_progress", user_id, vec![episode_one_id])
            .await?,
        1,
        "episode progress should be stored on the logical episode id"
    );

    let episode_watched_path = route_utils::replace_param(
        v1::watch::EPISODE_WATCHED,
        "{media_id}",
        episode_one_file_id.to_string(),
    );
    let episode_watched_response = server
        .post(&episode_watched_path)
        .add_header("Authorization", bearer(&access_token))
        .await;
    episode_watched_response.assert_status(StatusCode::NO_CONTENT);
    assert_eq!(
        count_rows(
            &pool,
            "user_completed_media",
            user_id,
            vec![episode_one_id]
        )
        .await?,
        1,
        "episode watched route should mark logical episode completed"
    );
    let identity_completed = sqlx::query_scalar::<_, bool>(
        r#"
        SELECT is_completed
        FROM user_episode_state
        WHERE user_id = $1 AND tmdb_series_id = $2
          AND season_number = $3 AND episode_number = $4
        "#,
    )
    .bind(user_id)
    .bind(2020_i64)
    .bind(1_i16)
    .bind(1_i16)
    .fetch_one(&pool)
    .await?;
    assert!(identity_completed);

    let episode_unwatched_response = server
        .delete(&episode_watched_path)
        .add_header("Authorization", bearer(&access_token))
        .await;
    episode_unwatched_response.assert_status(StatusCode::NO_CONTENT);
    let identity_rows = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT COUNT(*)
        FROM user_episode_state
        WHERE user_id = $1 AND tmdb_series_id = $2
        "#,
    )
    .bind(user_id)
    .bind(2020_i64)
    .fetch_one(&pool)
    .await?;
    assert_eq!(identity_rows, 0);

    let series_watched_path = route_utils::replace_param(
        v1::watch::SERIES_WATCHED,
        "{tmdb_series_id}",
        "2020",
    );
    let series_watched_response = server
        .post(&series_watched_path)
        .add_header("Authorization", bearer(&access_token))
        .await;
    series_watched_response.assert_status(StatusCode::NO_CONTENT);
    assert_eq!(
        count_rows(
            &pool,
            "user_completed_media",
            user_id,
            vec![episode_one_id, episode_two_id]
        )
        .await?,
        2,
        "series watched should mark every known episode completed"
    );
    let series_identity_completed = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT COUNT(*)
        FROM user_episode_state
        WHERE user_id = $1 AND tmdb_series_id = $2 AND is_completed = true
        "#,
    )
    .bind(user_id)
    .bind(2020_i64)
    .fetch_one(&pool)
    .await?;
    assert_eq!(series_identity_completed, 2);

    let series_unwatched_response = server
        .delete(&series_watched_path)
        .add_header("Authorization", bearer(&access_token))
        .await;
    series_unwatched_response.assert_status(StatusCode::NO_CONTENT);
    assert_eq!(
        count_rows(
            &pool,
            "user_completed_media",
            user_id,
            vec![episode_one_id, episode_two_id]
        )
        .await?,
        0,
        "series unwatched should clear completed rows"
    );
    let series_identity_rows = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT COUNT(*)
        FROM user_episode_state
        WHERE user_id = $1 AND tmdb_series_id = $2
        "#,
    )
    .bind(user_id)
    .bind(2020_i64)
    .fetch_one(&pool)
    .await?;
    assert_eq!(series_identity_rows, 0);

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn continue_watching_returns_display_action_ready_rows_provisioned(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _tempdir) = build_server(pool.clone()).await?;
    let (user_id, access_token) =
        common::create_test_account(&server, &state, "continue_contract_user")
            .await?;

    let movie_library_id = Uuid::new_v4();
    let movie_id = Uuid::new_v4();
    let movie_file_id = Uuid::new_v4();
    seed_library(&pool, movie_library_id, "movies").await;
    seed_movie(
        &pool,
        movie_library_id,
        movie_id,
        movie_file_id,
        3030,
        "Continue Movie",
    )
    .await;

    let tv_library_id = Uuid::new_v4();
    let series_id = Uuid::new_v4();
    let season_id = Uuid::new_v4();
    let episode_one_id = Uuid::new_v4();
    let episode_one_file_id = Uuid::new_v4();
    let episode_two_id = Uuid::new_v4();
    let episode_two_file_id = Uuid::new_v4();
    seed_library(&pool, tv_library_id, "tvshows").await;
    seed_series(&pool, tv_library_id, series_id, 4040, "Continue Series").await;
    seed_season(&pool, tv_library_id, series_id, season_id, 4040, 1).await;
    seed_episode(
        &pool,
        tv_library_id,
        series_id,
        season_id,
        episode_one_id,
        episode_one_file_id,
        4040,
        1,
        1,
        "Episode One",
    )
    .await;
    seed_episode(
        &pool,
        tv_library_id,
        series_id,
        season_id,
        episode_two_id,
        episode_two_file_id,
        4040,
        1,
        2,
        "Episode Two",
    )
    .await;

    let movie_progress = server
        .post(v1::watch::UPDATE_PROGRESS)
        .add_header("Authorization", bearer(&access_token))
        .json(&json!({
            "media_id": movie_file_id,
            "position": 60.0,
            "duration": 600.0
        }))
        .await;
    movie_progress.assert_status(StatusCode::NO_CONTENT);

    let episode_progress = server
        .post(v1::watch::UPDATE_PROGRESS)
        .add_header("Authorization", bearer(&access_token))
        .json(&json!({
            "media_id": episode_one_file_id,
            "position": 180.0,
            "duration": 600.0
        }))
        .await;
    episode_progress.assert_status(StatusCode::NO_CONTENT);

    sqlx::query(
        r#"
        UPDATE user_watch_progress
        SET last_watched = CASE WHEN media_uuid = $2 THEN 1000 ELSE 2000 END
        WHERE user_id = $1 AND media_uuid = ANY($3::uuid[])
        "#,
    )
    .bind(user_id)
    .bind(movie_id)
    .bind(vec![movie_id, episode_one_id])
    .execute(&pool)
    .await?;
    sqlx::query(
        r#"
        UPDATE user_episode_state
        SET last_watched = 2000
        WHERE user_id = $1 AND tmdb_series_id = $2
        "#,
    )
    .bind(user_id)
    .bind(4040_i64)
    .execute(&pool)
    .await?;

    let continue_json = server
        .get(v1::watch::CONTINUE)
        .add_header("Authorization", bearer(&access_token))
        .await;
    continue_json.assert_status_ok();
    let body: serde_json::Value = continue_json.json();
    let items = body["data"]
        .as_array()
        .expect("continue-watching data array");
    assert_eq!(items.len(), 2);

    let series_item = &items[0];
    assert_eq!(series_item["title"], json!("Continue Series"));
    assert_eq!(series_item["media_id"], json!(episode_one_id.to_string()));
    assert_eq!(series_item["media_type"], json!("Series"));
    assert_eq!(series_item["card_media_id"], json!(series_id.to_string()));
    assert_eq!(series_item["action_hint"], json!("resume"));
    assert_eq!(
        series_item["action_target"]["media_id"],
        json!(episode_one_id.to_string())
    );
    assert_eq!(series_item["action_target"]["media_type"], json!("Episode"));
    assert!(
        series_item["subtitle"]
            .as_str()
            .expect("series subtitle")
            .contains("S01E01")
    );
    assert!(series_item["poster_iid"].is_null());

    let movie_item = &items[1];
    assert_eq!(movie_item["title"], json!("Continue Movie"));
    assert_eq!(movie_item["media_id"], json!(movie_id.to_string()));
    assert_eq!(movie_item["media_type"], json!("Movie"));
    assert_eq!(movie_item["card_media_id"], json!(movie_id.to_string()));
    assert_eq!(movie_item["action_hint"], json!("resume"));
    assert_eq!(
        movie_item["action_target"],
        json!({"media_id": movie_id, "media_type": "Movie"})
    );
    assert!(movie_item["subtitle"].as_str().unwrap().contains("left"));

    let complete_episode = server
        .post(v1::watch::UPDATE_PROGRESS)
        .add_header("Authorization", bearer(&access_token))
        .json(&json!({
            "media_id": episode_one_file_id,
            "position": 570.0,
            "duration": 600.0
        }))
        .await;
    complete_episode.assert_status(StatusCode::NO_CONTENT);
    sqlx::query(
        r#"
        UPDATE user_episode_state
        SET last_watched = 3000
        WHERE user_id = $1 AND tmdb_series_id = $2
        "#,
    )
    .bind(user_id)
    .bind(4040_i64)
    .execute(&pool)
    .await?;

    let continue_json = server
        .get(v1::watch::CONTINUE)
        .add_header("Authorization", bearer(&access_token))
        .await;
    continue_json.assert_status_ok();
    let body: serde_json::Value = continue_json.json();
    let items = body["data"]
        .as_array()
        .expect("continue-watching data array after completion");
    let series_item = items
        .iter()
        .find(|item| item["media_type"] == json!("Series"))
        .expect("series continue row");
    assert_eq!(series_item["media_id"], json!(episode_two_id.to_string()));
    assert_eq!(series_item["action_hint"], json!("next_episode"));
    assert_eq!(
        series_item["action_target"]["media_id"],
        json!(episode_two_id.to_string())
    );
    assert_eq!(series_item["position"], json!(0.0));
    assert_eq!(series_item["duration"], json!(0.0));

    Ok(())
}

/// Production auth middleware rejects these writes before the watch handler.
/// This does not make the same claim for 5xx responses after a committed write.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn protected_watch_progress_auth_rejections_preserve_existing_cursor(
    pool: PgPool,
) -> Result<()> {
    async fn cursor(pool: &PgPool, user: Uuid) -> Result<serde_json::Value> {
        Ok(sqlx::query_scalar(
            "SELECT to_jsonb(p) FROM user_watch_progress p WHERE user_id=$1",
        )
        .bind(user)
        .fetch_one(pool)
        .await?)
    }

    let app =
        build_test_app_with_hooks(pool.clone(), &NoopStartupHooks).await?;
    let (router, state, _tempdir) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|err| anyhow::anyhow!(err.to_string()))?;
    let username = "watch_auth_fence";
    let (user_id, access_token) =
        common::create_test_account(&server, &state, username).await?;
    let library_id = Uuid::new_v4();
    let movie_id = Uuid::new_v4();
    let file_id = Uuid::new_v4();
    seed_library(&pool, library_id, "movies").await;
    seed_movie(
        &pool,
        library_id,
        movie_id,
        file_id,
        901,
        "Auth fence movie",
    )
    .await;
    let progress = |position| {
        json!({
            "media_id": file_id,
            "position": position,
            "duration": 300.0,
        })
    };
    server
        .post(v1::watch::UPDATE_PROGRESS)
        .add_header("Authorization", bearer(&access_token))
        .json(&progress(30.0))
        .await
        .assert_status(StatusCode::NO_CONTENT);
    let before = cursor(&pool, user_id).await?;
    assert_eq!(before["media_uuid"], json!(movie_id));
    assert_eq!(before["position"].as_f64(), Some(30.0));

    server
        .post(v1::watch::UPDATE_PROGRESS)
        .add_header("Authorization", bearer("invalid-session-token"))
        .json(&progress(90.0))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    assert_eq!(cursor(&pool, user_id).await?, before);

    // Use a real persisted session and the production session-store lookup.
    // Only fixture scope changes; neither auth nor the protected route is stubbed.
    let restricted = sqlx::query(
        "UPDATE auth_sessions SET scope='playback' WHERE user_id=$1 AND NOT revoked",
    ).bind(user_id).execute(&pool).await?;
    assert_eq!(restricted.rows_affected(), 1);
    server
        .post(v1::watch::UPDATE_PROGRESS)
        .add_header("Authorization", bearer(&access_token))
        .json(&progress(100.0))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    assert_eq!(cursor(&pool, user_id).await?, before);

    let login = server
        .post(v1::auth::LOGIN)
        .json(&json!({"username":username,"password":"Password#123"}))
        .await;
    login.assert_status_ok();
    let body: serde_json::Value = login.json();
    let fresh_token = extract_token_field(&body, "access_token");
    assert_ne!(fresh_token, access_token);
    server
        .post(v1::watch::UPDATE_PROGRESS)
        .add_header("Authorization", bearer(fresh_token))
        .json(&progress(60.0))
        .await
        .assert_status(StatusCode::NO_CONTENT);
    let after = cursor(&pool, user_id).await?;
    assert_eq!(after["media_uuid"], json!(movie_id));
    assert_eq!(after["position"].as_f64(), Some(60.0));
    assert_eq!(after["duration"], before["duration"]);
    assert_eq!(
        count_rows(&pool, "user_watch_progress", user_id, vec![movie_id])
            .await?,
        1
    );
    assert_eq!(
        count_rows(&pool, "user_completed_media", user_id, vec![movie_id])
            .await?,
        0
    );
    Ok(())
}

struct ScopedWatchFixture {
    server: TestServer,
    _tempdir: TempDir,
    user_id: Uuid,
    access_token: String,
    movies: Uuid,
    series: Uuid,
    denied_movies: Uuid,
    denied_series: Uuid,
    baseline_movie: Uuid,
    baseline_file: Uuid,
}

async fn scoped_watch_fixture(
    pool: &PgPool,
    username: &str,
) -> Result<ScopedWatchFixture> {
    use ferrex_core::api::types::content_access::UpdateContentAccessRequest;
    use ferrex_core::types::LibraryId;

    let (server, state, tempdir) = build_server(pool.clone()).await?;
    let (user_id, access_token) =
        common::create_test_account(&server, &state, username).await?;
    let movies = Uuid::new_v4();
    let series = Uuid::new_v4();
    let denied_movies = Uuid::new_v4();
    let denied_series = Uuid::new_v4();
    for (id, kind) in [
        (movies, "movies"),
        (series, "tvshows"),
        (denied_movies, "movies"),
        (denied_series, "tvshows"),
    ] {
        seed_library(pool, id, kind).await;
    }
    let policy = state
        .unit_of_work()
        .content_access
        .get_policy(user_id, user_id)
        .await?;
    state
        .unit_of_work()
        .content_access
        .update_policy(
            user_id,
            user_id,
            UpdateContentAccessRequest {
                expected_revision: policy.revision,
                all_libraries: false,
                library_ids: vec![LibraryId(movies), LibraryId(series)],
            },
        )
        .await?;
    let baseline_movie = Uuid::new_v4();
    let baseline_file = Uuid::new_v4();
    seed_movie(
        pool,
        movies,
        baseline_movie,
        baseline_file,
        900,
        "Existing cursor",
    )
    .await;
    server.post(v1::watch::UPDATE_PROGRESS)
        .add_header("Authorization", bearer(&access_token))
        .json(&json!({"media_id":baseline_movie,"media_type":"Movie","position":30.0,"duration":300.0}))
        .await.assert_status(StatusCode::NO_CONTENT);
    Ok(ScopedWatchFixture {
        server,
        _tempdir: tempdir,
        user_id,
        access_token,
        movies,
        series,
        denied_movies,
        denied_series,
        baseline_movie,
        baseline_file,
    })
}

async fn watch_write_snapshot(
    pool: &PgPool,
    user_id: Uuid,
) -> Result<serde_json::Value> {
    // Full rows include timestamps and the account's invalidation epoch. A
    // rejected write must neither clear a cursor, complete media nor bump it.
    Ok(sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
            'progress', COALESCE((SELECT jsonb_agg(to_jsonb(p) ORDER BY p.media_uuid) FROM user_watch_progress p WHERE p.user_id=$1), '[]'::jsonb),
            'completed', COALESCE((SELECT jsonb_agg(to_jsonb(c) ORDER BY c.media_uuid) FROM user_completed_media c WHERE c.user_id=$1), '[]'::jsonb),
            'episodes', COALESCE((SELECT jsonb_agg(to_jsonb(e) ORDER BY e.tmdb_series_id,e.season_number,e.episode_number) FROM user_episode_state e WHERE e.user_id=$1), '[]'::jsonb),
            'watch_epoch', (SELECT to_jsonb(w) FROM catalog_index_watch_sequence w WHERE w.account_id=$1)
        )"#,
    ).bind(user_id).fetch_one(pool).await?)
}

fn stream_progress_path(media_type: &str, id: Uuid) -> String {
    let path = route_utils::replace_param(
        v1::stream::REPORT_PROGRESS,
        "{media_type}",
        media_type,
    );
    route_utils::replace_param(&path, "{id}", id.to_string())
}

async fn assert_progress_rejected_without_write(
    fixture: &ScopedWatchFixture,
    pool: &PgPool,
    id: Uuid,
    media_type: &str,
    status: StatusCode,
) -> Result<()> {
    let before = watch_write_snapshot(pool, fixture.user_id).await?;
    for (position, duration) in [(0.0, 100.0), (95.0, 100.0)] {
        for stream in [false, true] {
            let path = if stream {
                stream_progress_path(media_type, id)
            } else {
                v1::watch::UPDATE_PROGRESS.to_string()
            };
            let body = if stream {
                json!({"position":position,"duration":duration})
            } else {
                json!({"media_id":id,"media_type":media_type,"position":position,"duration":duration})
            };
            fixture
                .server
                .post(&path)
                .add_header("Authorization", bearer(&fixture.access_token))
                .json(&body)
                .await
                .assert_status(status);
            assert_eq!(
                watch_write_snapshot(pool, fixture.user_id).await?,
                before,
                "rejected {media_type}({id}) stream={stream} position={position} mutated watch state"
            );
        }
    }
    Ok(())
}

async fn seed_watch_episode(
    pool: &PgPool,
    library: Uuid,
    episode_id: Uuid,
    file_id: Uuid,
    tmdb: i64,
) {
    let series = Uuid::new_v4();
    let season = Uuid::new_v4();
    seed_series(pool, library, series, tmdb, "Target series").await;
    seed_season(pool, library, series, season, tmdb, 1).await;
    seed_episode(
        pool,
        library,
        series,
        season,
        episode_id,
        file_id,
        tmdb,
        1,
        1,
        "Target episode",
    )
    .await;
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn watch_progress_authorizes_logical_and_file_targets_with_owned_episode_identity_valid_library_types(
    pool: PgPool,
) -> Result<()> {
    let fixture = scoped_watch_fixture(&pool, "typed_watch_positives").await?;
    let episode_id = Uuid::new_v4();
    let episode_file = Uuid::new_v4();
    seed_watch_episode(&pool, fixture.series, episode_id, episode_file, 950)
        .await;
    for (kind, logical, file) in [
        ("Movie", fixture.baseline_movie, fixture.baseline_file),
        ("Episode", episode_id, episode_file),
    ] {
        for id in [logical, file] {
            fixture.server.post(v1::watch::UPDATE_PROGRESS)
                .add_header("Authorization", bearer(&fixture.access_token))
                .json(&json!({"media_id":id,"media_type":kind,"position":40.0,"duration":300.0,
                    "last_media_uuid":file,
                    "episode":{"tmdb_series_id":999999,"season_number":9,"episode_number":9}}))
                .await.assert_status(StatusCode::NO_CONTENT);
            fixture
                .server
                .post(&stream_progress_path(kind, id))
                .add_header("Authorization", bearer(&fixture.access_token))
                .json(&json!({"position":50.0,"duration":300.0}))
                .await
                .assert_status(StatusCode::NO_CONTENT);
        }
        let stored: (Uuid, i16, f32) = sqlx::query_as(
            "SELECT media_uuid,media_type,position FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2",
        ).bind(fixture.user_id).bind(logical).fetch_one(&pool).await?;
        assert_eq!(
            stored,
            (logical, if kind == "Movie" { 0 } else { 3 }, 50.0)
        );
        assert_eq!(
            count_rows(
                &pool,
                "user_watch_progress",
                fixture.user_id,
                vec![file]
            )
            .await?,
            0
        );
    }
    let episodes: Vec<(i64, i16, i16, Uuid)> = sqlx::query_as(
        "SELECT tmdb_series_id,season_number,episode_number,last_media_uuid FROM user_episode_state WHERE user_id=$1",
    ).bind(fixture.user_id).fetch_all(&pool).await?;
    assert_eq!(
        episodes,
        vec![(950, 1, 1, episode_file)],
        "client episode identity cannot redirect the canonical episode write"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn watch_progress_denied_libraries_and_file_ownership_do_not_write(
    pool: PgPool,
) -> Result<()> {
    let fixture = scoped_watch_fixture(&pool, "typed_watch_denied").await?;
    let denied_movie = Uuid::new_v4();
    let denied_file = Uuid::new_v4();
    seed_movie(
        &pool,
        fixture.denied_movies,
        denied_movie,
        denied_file,
        901,
        "Denied target",
    )
    .await;
    let denied_episode = Uuid::new_v4();
    let denied_episode_file = Uuid::new_v4();
    seed_watch_episode(
        &pool,
        fixture.denied_series,
        denied_episode,
        denied_episode_file,
        951,
    )
    .await;
    // Existing denied-library progress is retained even for a zero-position
    // alias request, which the repository would otherwise interpret as clear.
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,20,200,1000,1000)")
        .bind(fixture.user_id).bind(denied_movie).execute(&pool).await?;
    for (kind, id) in [
        ("Movie", denied_movie),
        ("Movie", denied_file),
        ("Episode", denied_episode),
        ("Episode", denied_episode_file),
    ] {
        assert_progress_rejected_without_write(
            &fixture,
            &pool,
            id,
            kind,
            StatusCode::NOT_FOUND,
        )
        .await?;
    }
    // A permitted canonical movie is not enough if its actual file belongs to
    // a denied library. The reverse mismatch cannot borrow file authority either.
    let mismatched_movie = Uuid::new_v4();
    let mismatched_file = Uuid::new_v4();
    seed_movie(
        &pool,
        fixture.movies,
        mismatched_movie,
        mismatched_file,
        902,
        "Mismatched file",
    )
    .await;
    sqlx::query("UPDATE media_files SET library_id=$2 WHERE id=$1")
        .bind(mismatched_file)
        .bind(fixture.denied_movies)
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE media_files SET library_id=$2 WHERE id=$1")
        .bind(denied_file)
        .bind(fixture.movies)
        .execute(&pool)
        .await?;
    for id in [mismatched_movie, mismatched_file, denied_movie, denied_file] {
        assert_progress_rejected_without_write(
            &fixture,
            &pool,
            id,
            "Movie",
            StatusCode::NOT_FOUND,
        )
        .await?;
    }
    let before = watch_write_snapshot(&pool, fixture.user_id).await?;
    for (last, expected) in [
        (denied_file, StatusCode::NOT_FOUND),
        (mismatched_file, StatusCode::NOT_FOUND),
    ] {
        fixture.server.post(v1::watch::UPDATE_PROGRESS)
            .add_header("Authorization", bearer(&fixture.access_token))
            .json(&json!({"media_id":fixture.baseline_file,"position":95.0,"duration":100.0,"last_media_uuid":last}))
            .await.assert_status(expected);
        assert_eq!(watch_write_snapshot(&pool, fixture.user_id).await?, before);
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn watch_progress_type_and_canonical_uuid_collisions_do_not_write(
    pool: PgPool,
) -> Result<()> {
    let fixture = scoped_watch_fixture(&pool, "typed_watch_collisions").await?;
    let colliding_logical_id = Uuid::new_v4();
    let allowed_episode_file = Uuid::new_v4();
    seed_watch_episode(
        &pool,
        fixture.series,
        colliding_logical_id,
        allowed_episode_file,
        952,
    )
    .await;
    seed_movie(
        &pool,
        fixture.denied_movies,
        colliding_logical_id,
        Uuid::new_v4(),
        903,
        "Denied movie shares episode UUID",
    )
    .await;
    assert_progress_rejected_without_write(
        &fixture,
        &pool,
        colliding_logical_id,
        "Movie",
        StatusCode::NOT_FOUND,
    )
    .await?;
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,20,200,1000,1000)")
        .bind(fixture.user_id).bind(colliding_logical_id).execute(&pool).await?;
    // Even authorized Episode writes must not overwrite the denied Movie's
    // same-UUID watch row: the inherited watch PK has no type discriminator.
    for id in [colliding_logical_id, allowed_episode_file] {
        assert_progress_rejected_without_write(
            &fixture,
            &pool,
            id,
            "Episode",
            StatusCode::NOT_FOUND,
        )
        .await?;
    }
    assert_progress_rejected_without_write(
        &fixture,
        &pool,
        allowed_episode_file,
        "Movie",
        StatusCode::BAD_REQUEST,
    )
    .await?;
    assert_progress_rejected_without_write(
        &fixture,
        &pool,
        fixture.baseline_file,
        "Episode",
        StatusCode::BAD_REQUEST,
    )
    .await?;
    assert_progress_rejected_without_write(
        &fixture,
        &pool,
        fixture.baseline_movie,
        "Episode",
        StatusCode::NOT_FOUND,
    )
    .await?;

    // The authorized logical movie UUID is also a denied movie's file UUID.
    // The inherited repository would resolve that UUID a second time and write
    // the denied target if the shared boundary only checked the first target.
    let allowed_movie = Uuid::new_v4();
    let allowed_file = Uuid::new_v4();
    let redirected_movie = Uuid::new_v4();
    seed_movie(
        &pool,
        fixture.movies,
        allowed_movie,
        allowed_file,
        904,
        "Allowed canonical collision",
    )
    .await;
    seed_movie(
        &pool,
        fixture.denied_movies,
        redirected_movie,
        allowed_movie,
        905,
        "Denied repository redirect",
    )
    .await;
    assert_progress_rejected_without_write(
        &fixture,
        &pool,
        allowed_file,
        "Movie",
        StatusCode::NOT_FOUND,
    )
    .await?;
    assert_progress_rejected_without_write(
        &fixture,
        &pool,
        allowed_movie,
        "Movie",
        StatusCode::NOT_FOUND,
    )
    .await?;

    // Wrong typed canonical IDs and untyped inference cannot borrow the
    // allowed Episode with the same UUID to authorize the denied Movie.
    let before = watch_write_snapshot(&pool, fixture.user_id).await?;
    fixture.server.post(v1::watch::UPDATE_PROGRESS)
        .add_header("Authorization", bearer(&fixture.access_token))
        .json(&json!({"media_id":colliding_logical_id,"position":0.0,"duration":100.0}))
        .await.assert_status(StatusCode::NOT_FOUND);
    assert_eq!(watch_write_snapshot(&pool, fixture.user_id).await?, before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn watch_progress_unavailable_unknown_and_invalid_requests_do_not_write(
    pool: PgPool,
) -> Result<()> {
    let fixture =
        scoped_watch_fixture(&pool, "typed_watch_unavailable").await?;
    let unavailable_movie = Uuid::new_v4();
    let unavailable_file = Uuid::new_v4();
    seed_movie(
        &pool,
        fixture.movies,
        unavailable_movie,
        unavailable_file,
        906,
        "Unavailable target",
    )
    .await;
    sqlx::query("UPDATE media_files SET is_available=false WHERE id=$1")
        .bind(unavailable_file)
        .execute(&pool)
        .await?;
    for id in [unavailable_movie, unavailable_file, Uuid::new_v4()] {
        assert_progress_rejected_without_write(
            &fixture,
            &pool,
            id,
            "Movie",
            StatusCode::NOT_FOUND,
        )
        .await?;
        let before = watch_write_snapshot(&pool, fixture.user_id).await?;
        fixture
            .server
            .post(v1::watch::UPDATE_PROGRESS)
            .add_header("Authorization", bearer(&fixture.access_token))
            .json(&json!({"media_id":id,"position":95.0,"duration":100.0}))
            .await
            .assert_status(StatusCode::NOT_FOUND);
        assert_eq!(watch_write_snapshot(&pool, fixture.user_id).await?, before);
    }
    // An available file without a canonical reference is not authority.
    let orphan = Uuid::new_v4();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'orphan.mkv',100)")
        .bind(orphan).bind(fixture.movies).bind(Uuid::new_v4()).bind(format!("/tmp/{orphan}.mkv")).execute(&pool).await?;
    assert_progress_rejected_without_write(
        &fixture,
        &pool,
        orphan,
        "Movie",
        StatusCode::NOT_FOUND,
    )
    .await?;
    // A file claiming another permitted media_id still does not belong to its
    // reference or to the canonical target it claims as an alias.
    let broken_movie = Uuid::new_v4();
    let broken_file = Uuid::new_v4();
    seed_movie(
        &pool,
        fixture.movies,
        broken_movie,
        broken_file,
        910,
        "Broken alias owner",
    )
    .await;
    sqlx::query("UPDATE media_files SET media_id=$2 WHERE id=$1")
        .bind(broken_file)
        .bind(fixture.baseline_movie)
        .execute(&pool)
        .await?;
    for id in [broken_movie, broken_file] {
        assert_progress_rejected_without_write(
            &fixture,
            &pool,
            id,
            "Movie",
            StatusCode::NOT_FOUND,
        )
        .await?;
    }
    // A same-UUID logical target cannot rescue an unavailable input alias.
    let unavailable_collision = Uuid::new_v4();
    seed_movie(
        &pool,
        fixture.movies,
        unavailable_collision,
        Uuid::new_v4(),
        907,
        "Logical collision",
    )
    .await;
    seed_movie(
        &pool,
        fixture.movies,
        Uuid::new_v4(),
        unavailable_collision,
        908,
        "Unavailable alias collision",
    )
    .await;
    sqlx::query("UPDATE media_files SET is_available=false WHERE id=$1")
        .bind(unavailable_collision)
        .execute(&pool)
        .await?;
    assert_progress_rejected_without_write(
        &fixture,
        &pool,
        unavailable_collision,
        "Movie",
        StatusCode::NOT_FOUND,
    )
    .await?;

    let before = watch_write_snapshot(&pool, fixture.user_id).await?;
    for (position, duration) in [(-1.0, 300.0), (10.0, 0.0), (301.0, 300.0)] {
        fixture.server.post(v1::watch::UPDATE_PROGRESS)
            .add_header("Authorization", bearer(&fixture.access_token))
            .json(&json!({"media_id":fixture.baseline_file,"position":position,"duration":duration}))
            .await.assert_status(StatusCode::BAD_REQUEST);
        assert_eq!(watch_write_snapshot(&pool, fixture.user_id).await?, before);
    }
    // A permitted but different target is also not a valid last-file hint.
    let other_movie = Uuid::new_v4();
    let other_file = Uuid::new_v4();
    seed_movie(
        &pool,
        fixture.movies,
        other_movie,
        other_file,
        909,
        "Other allowed target",
    )
    .await;
    fixture.server.post(v1::watch::UPDATE_PROGRESS)
        .add_header("Authorization", bearer(&fixture.access_token))
        .json(&json!({"media_id":fixture.baseline_file,"position":95.0,"duration":100.0,"last_media_uuid":other_file}))
        .await.assert_status(StatusCode::BAD_REQUEST);
    assert_eq!(watch_write_snapshot(&pool, fixture.user_id).await?, before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn watch_progress_cleanup_alias_collisions_preserve_denied_progress_and_completion(
    pool: PgPool,
) -> Result<()> {
    let fixture =
        scoped_watch_fixture(&pool, "watch_cleanup_footprint").await?;
    // Case 0: permitted A's canonical file F is denied logical B's UUID.
    // Case 1: an additional available alias X of A is denied logical B's UUID.
    // Case 2: that additional alias is unavailable and has mismatched type and
    // library metadata. The repository cleanup still includes it verbatim.
    for case in 0..3 {
        let movie_a = Uuid::new_v4();
        let file_f = Uuid::new_v4();
        seed_movie(
            &pool,
            fixture.movies,
            movie_a,
            file_f,
            920 + case * 2,
            "Permitted cleanup target A",
        )
        .await;
        let denied_b = if case == 0 {
            file_f
        } else {
            let alias = Uuid::new_v4();
            let (library, media_type, available) = if case == 1 {
                (fixture.movies, "movie", true)
            } else {
                (fixture.denied_series, "episode", false)
            };
            sqlx::query(
                "INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,$4::media_type,$5,'cleanup-alias.mkv',100,$6)",
            )
            .bind(alias)
            .bind(library)
            .bind(movie_a)
            .bind(media_type)
            .bind(format!("/tmp/{alias}.mkv"))
            .bind(available)
            .execute(&pool)
            .await?;
            alias
        };

        // Before B exists there is no collision. A/F must remain writable,
        // including when A has an unavailable/noncanonical extra alias. These
        // controls exclude a blanket refusal of all alias-bearing targets.
        for id in [movie_a, file_f] {
            fixture.server.post(v1::watch::UPDATE_PROGRESS)
                .add_header("Authorization", bearer(&fixture.access_token))
                .json(&json!({"media_id":id,"media_type":"Movie","position":40.0,"duration":100.0}))
                .await.assert_status(StatusCode::NO_CONTENT);
            fixture
                .server
                .post(&stream_progress_path("Movie", id))
                .add_header("Authorization", bearer(&fixture.access_token))
                .json(&json!({"position":40.0,"duration":100.0}))
                .await
                .assert_status(StatusCode::NO_CONTENT);
        }
        seed_movie(
            &pool,
            fixture.denied_movies,
            denied_b,
            Uuid::new_v4(),
            921 + case * 2,
            "Denied logical cleanup target B",
        )
        .await;
        // Both denied rows preexist, so zero/completion cannot delete B's
        // progress and active progress cannot delete B's completed state.
        sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,20,200,1000,1000)")
            .bind(fixture.user_id).bind(denied_b).execute(&pool).await?;
        sqlx::query("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,0,1000)")
            .bind(fixture.user_id).bind(denied_b).execute(&pool).await?;
        for table in ["user_watch_progress", "user_completed_media"] {
            assert_eq!(
                count_rows(&pool, table, fixture.user_id, vec![denied_b])
                    .await?,
                1,
                "case {case} must start with existing denied {table}"
            );
        }
        let before = watch_write_snapshot(&pool, fixture.user_id).await?;
        for id in [movie_a, file_f] {
            for position in [0.0, 50.0, 95.0] {
                for stream in [false, true] {
                    let path = if stream {
                        stream_progress_path("Movie", id)
                    } else {
                        v1::watch::UPDATE_PROGRESS.to_string()
                    };
                    let body = if stream {
                        json!({"position":position,"duration":100.0})
                    } else {
                        json!({"media_id":id,"media_type":"Movie","position":position,"duration":100.0})
                    };
                    fixture
                        .server
                        .post(&path)
                        .add_header(
                            "Authorization",
                            bearer(&fixture.access_token),
                        )
                        .json(&body)
                        .await
                        .assert_status(StatusCode::NOT_FOUND);
                    assert_eq!(
                        watch_write_snapshot(&pool, fixture.user_id).await?,
                        before,
                        "case {case}: input {id}, stream={stream}, position={position} changed existing watch rows or epoch"
                    );
                }
            }
        }
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn watch_progress_wrong_type_discloses_only_authorized_file_targets(
    pool: PgPool,
) -> Result<()> {
    let fixture = scoped_watch_fixture(&pool, "watch_type_disclosure").await?;
    let allowed_episode = Uuid::new_v4();
    let allowed_episode_file = Uuid::new_v4();
    seed_watch_episode(
        &pool,
        fixture.series,
        allowed_episode,
        allowed_episode_file,
        960,
    )
    .await;
    let denied_movie = Uuid::new_v4();
    let denied_movie_file = Uuid::new_v4();
    seed_movie(
        &pool,
        fixture.denied_movies,
        denied_movie,
        denied_movie_file,
        930,
        "Denied wrong-type movie",
    )
    .await;
    let denied_episode = Uuid::new_v4();
    let denied_episode_file = Uuid::new_v4();
    seed_watch_episode(
        &pool,
        fixture.denied_series,
        denied_episode,
        denied_episode_file,
        961,
    )
    .await;
    for (kind, id) in [
        ("Movie", fixture.baseline_file),
        ("Episode", allowed_episode_file),
    ] {
        fixture.server.post(v1::watch::UPDATE_PROGRESS)
            .add_header("Authorization", bearer(&fixture.access_token))
            .json(&json!({"media_id":id,"media_type":kind,"position":40.0,"duration":100.0}))
            .await.assert_status(StatusCode::NO_CONTENT);
        fixture
            .server
            .post(&stream_progress_path(kind, id))
            .add_header("Authorization", bearer(&fixture.access_token))
            .json(&json!({"position":40.0,"duration":100.0}))
            .await
            .assert_status(StatusCode::NO_CONTENT);
    }
    // Existing denied progress and completion cannot be affected by any of
    // these rejected writes. Both actual media types are concealed identically
    // to unknown UUIDs, while authorized file mismatches retain HTTP400.
    for (id, kind) in [(denied_movie, 0_i16), (denied_episode, 3_i16)] {
        sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,$3,20,200,1000,1000)")
            .bind(fixture.user_id).bind(id).bind(kind).execute(&pool).await?;
        sqlx::query("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,$3,1000)")
            .bind(fixture.user_id).bind(id).bind(kind).execute(&pool).await?;
    }
    let before = watch_write_snapshot(&pool, fixture.user_id).await?;
    for (id, wrong_type, expected) in [
        (denied_movie_file, "Episode", StatusCode::NOT_FOUND),
        (denied_episode_file, "Movie", StatusCode::NOT_FOUND),
        (denied_movie, "Episode", StatusCode::NOT_FOUND),
        (denied_episode, "Movie", StatusCode::NOT_FOUND),
        (Uuid::new_v4(), "Episode", StatusCode::NOT_FOUND),
        (Uuid::new_v4(), "Movie", StatusCode::NOT_FOUND),
        (fixture.baseline_file, "Episode", StatusCode::BAD_REQUEST),
        (allowed_episode_file, "Movie", StatusCode::BAD_REQUEST),
    ] {
        for position in [0.0, 50.0, 95.0] {
            for stream in [false, true] {
                let path = if stream {
                    stream_progress_path(wrong_type, id)
                } else {
                    v1::watch::UPDATE_PROGRESS.to_string()
                };
                let body = if stream {
                    json!({"position":position,"duration":100.0})
                } else {
                    json!({"media_id":id,"media_type":wrong_type,"position":position,"duration":100.0})
                };
                let response = fixture
                    .server
                    .post(&path)
                    .add_header("Authorization", bearer(&fixture.access_token))
                    .json(&body)
                    .await;
                response.assert_status(expected);
                if expected == StatusCode::NOT_FOUND {
                    assert_eq!(response.text(), "Media not found");
                } else {
                    assert!(
                        response
                            .text()
                            .contains("did not match resolved playback target")
                    );
                }
                assert_eq!(
                    watch_write_snapshot(&pool, fixture.user_id).await?,
                    before,
                    "input {id}, wrong_type={wrong_type}, stream={stream}, position={position} mutated watch state"
                );
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum ProgressRacePhase {
    BeforePreparation,
    PreparedFootprint,
    PreparedIdentity,
}

async fn observed_watch_waiter(
    pool: &PgPool,
    blocker: i32,
    pattern: &str,
) -> Result<i32> {
    let mut last = Vec::<(i32, String, Option<String>, Vec<i32>)>::new();
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            last = sqlx::query_as("SELECT pid,query,wait_event_type,pg_blocking_pids(pid) FROM pg_stat_activity WHERE datname=current_database() AND pid<>pg_backend_pid() AND query LIKE $1 ORDER BY pid")
                .bind(pattern).fetch_all(pool).await?;
            let waiting: Vec<_> = last.iter().filter(|r| r.2.as_deref()==Some("Lock") && r.3.contains(&blocker)).collect();
            if waiting.len()==1 {return Ok::<_,anyhow::Error>(waiting[0].0);}
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }).await;
    // Polling delay is only backoff. The barrier is the observed query, Lock
    // state and exact control-backend blocker PID; no guessed timing admits it.
    println!(
        "WATCH_PROGRESS_BARRIER {}",
        json!({"blocker_pid":blocker,"pattern":pattern,"activity":last,"observed":matches!(&outcome,Ok(Ok(_)))})
    );
    outcome.map_err(|_| {
        anyhow::anyhow!("missing actual watch barrier: {pattern}")
    })?
}

fn watch_collateral(
    snapshot: &serde_json::Value,
    allowed: Uuid,
    allowed_tmdb: Option<i64>,
) -> serde_json::Value {
    let allowed = allowed.to_string();
    let other_rows = |field: &str| {
        snapshot[field]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["media_uuid"].as_str() != Some(allowed.as_str()))
            .cloned()
            .collect::<Vec<_>>()
    };
    let episodes = snapshot["episodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| {
            allowed_tmdb.is_none()
                || r["tmdb_series_id"].as_i64() != allowed_tmdb
        })
        .cloned()
        .collect::<Vec<_>>();
    json!({"progress":other_rows("progress"),"completed":other_rows("completed"),"episodes":episodes})
}

async fn progress_race_cases(
    pool: &PgPool,
    phase: ProgressRacePhase,
) -> Result<()> {
    let fixture = scoped_watch_fixture(
        pool,
        &format!("watch_race_{phase:?}").to_ascii_lowercase(),
    )
    .await?;
    let variants = if matches!(phase, ProgressRacePhase::PreparedIdentity) {
        3
    } else {
        2
    };
    let mut case = 0_i64;
    for variant in 0..variants {
        for stream in [false, true] {
            for use_file in [false, true] {
                for position in [0.0_f32, 50.0, 95.0] {
                    case += 1;
                    let a = Uuid::new_v4();
                    let f = Uuid::new_v4();
                    let b = Uuid::new_v4();
                    let g = Uuid::new_v4();
                    let tmdb = 10_000 + case * 2;
                    let episode =
                        matches!(phase, ProgressRacePhase::PreparedIdentity)
                            && variant == 2;
                    let kind = if episode { "Episode" } else { "Movie" };
                    let media_type = if episode { 3_i16 } else { 0_i16 };
                    if episode {
                        seed_watch_episode(pool, fixture.series, a, f, tmdb)
                            .await;
                        seed_watch_episode(
                            pool,
                            fixture.denied_series,
                            b,
                            g,
                            tmdb + 1,
                        )
                        .await;
                        sqlx::query("INSERT INTO user_episode_state(user_id,tmdb_series_id,season_number,episode_number,position,duration,last_watched,is_completed,last_media_uuid) VALUES($1,$2,1,1,20,200,1000,false,$3)")
                            .bind(fixture.user_id).bind(tmdb+1).bind(g).execute(pool).await?;
                    } else {
                        seed_movie(
                            pool,
                            fixture.movies,
                            a,
                            f,
                            tmdb,
                            "Permitted atomic A",
                        )
                        .await;
                        seed_movie(
                            pool,
                            fixture.denied_movies,
                            b,
                            g,
                            tmdb + 1,
                            "Denied atomic B",
                        )
                        .await;
                    }
                    for id in [a, b] {
                        sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,$3,20,200,1000,1000)")
                            .bind(fixture.user_id).bind(id).bind(media_type).execute(pool).await?;
                    }
                    sqlx::query("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,$3,1000)")
                        .bind(fixture.user_id).bind(b).bind(media_type).execute(pool).await?;
                    let before =
                        watch_write_snapshot(pool, fixture.user_id).await?;
                    let mut control = pool.begin().await?;
                    let control_pid: i32 =
                        sqlx::query_scalar("SELECT pg_backend_pid()")
                            .fetch_one(&mut *control)
                            .await?;
                    let before_preparation =
                        matches!(phase, ProgressRacePhase::BeforePreparation);
                    if before_preparation {
                        sqlx::query("SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1 FOR UPDATE")
                            .bind(fixture.user_id).execute(&mut *control).await?;
                    } else {
                        // This control takes only the A tuple, never mutating an
                        // epoch or attempting the account gate in reverse order.
                        sqlx::query("SELECT media_uuid FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2 FOR UPDATE")
                            .bind(fixture.user_id).bind(a).execute(&mut *control).await?;
                    }
                    let id = if use_file { f } else { a };
                    let path = if stream {
                        stream_progress_path(kind, id)
                    } else {
                        v1::watch::UPDATE_PROGRESS.to_string()
                    };
                    let body = if stream {
                        json!({"position":position,"duration":100.0})
                    } else {
                        json!({"media_id":id,"media_type":kind,"position":position,"duration":100.0,"last_media_uuid":f,
                            "episode":{"tmdb_series_id":999999,"season_number":9,"episode_number":9}})
                    };
                    let request = fixture
                        .server
                        .post(&path)
                        .add_header(
                            "Authorization",
                            bearer(&fixture.access_token),
                        )
                        .json(&body);
                    let pattern = if before_preparation {
                        "%SELECT sequence FROM catalog_index_watch_sequence%FOR UPDATE%"
                    } else if position == 50.0 {
                        "%INSERT INTO user_watch_progress%"
                    } else {
                        // Reset and completion both delete the locked pending
                        // row. Completion writes its final state directly.
                        "%DELETE FROM user_watch_progress%"
                    };
                    let mutation = async {
                        let writer_pid =
                            observed_watch_waiter(pool, control_pid, pattern)
                                .await?;
                        // Source mutation must commit while the request is still
                        // stopped at the witnessed barrier, on a separate backend.
                        tokio::time::timeout(std::time::Duration::from_secs(2),async {
                            if matches!(phase,ProgressRacePhase::PreparedIdentity) {
                                match variant {
                                    0=>{sqlx::query("UPDATE media_files SET media_id=$2 WHERE id=$1").bind(f).bind(b).execute(pool).await?;},
                                    1=>{sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'canonical-redirect.mkv',100)")
                                        .bind(a).bind(fixture.denied_movies).bind(b).bind(format!("/tmp/{a}.mkv")).execute(pool).await?;},
                                    _=>{sqlx::query("UPDATE episode_references SET tmdb_series_id=$2,episode_number=2 WHERE id=$1")
                                        .bind(a).bind(tmdb+100_000).execute(pool).await?;},
                                }
                            } else {
                                let (library,alias_type,available)=if variant==0 {(fixture.movies,"movie",true)}
                                    else {(fixture.denied_series,"episode",false)};
                                sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,$4::media_type,$5,'concurrent-alias.mkv',100,$6)")
                                    .bind(b).bind(library).bind(a).bind(alias_type).bind(format!("/tmp/{b}.mkv")).bind(available).execute(pool).await?;
                            }
                            Ok::<_,anyhow::Error>(())
                        }).await.map_err(|_|anyhow::anyhow!("source mutation blocked behind prepared watch write"))??;
                        println!(
                            "WATCH_PROGRESS_INTERLEAVING {}",
                            json!({"phase":format!("{phase:?}"),"case":case,"writer_pid":writer_pid,"blocker_pid":control_pid,"source_committed_before_release":true,"stream":stream,"file_input":use_file,"position":position,"variant":variant})
                        );
                        control.commit().await?;
                        Ok::<_, anyhow::Error>(())
                    };
                    let (response,mutation_result)=tokio::time::timeout(std::time::Duration::from_secs(8),async {
                        tokio::join!(async {request.await},mutation)
                    }).await.map_err(|_|anyhow::anyhow!("progress interleaving failed to finish after release"))?;
                    mutation_result?;
                    let after =
                        watch_write_snapshot(pool, fixture.user_id).await?;
                    if before_preparation {
                        response.assert_status(StatusCode::NOT_FOUND);
                        assert_eq!(
                            after, before,
                            "new alias must be rejected after account admission"
                        );
                    } else {
                        response.assert_status(StatusCode::NO_CONTENT);
                        assert_eq!(
                            watch_collateral(
                                &after,
                                a,
                                episode.then_some(tmdb)
                            ),
                            watch_collateral(
                                &before,
                                a,
                                episode.then_some(tmdb)
                            ),
                            "prepared write changed denied/unrelated state"
                        );
                        assert!(
                            after["watch_epoch"]["sequence"].as_i64().unwrap()
                                > before["watch_epoch"]["sequence"]
                                    .as_i64()
                                    .unwrap()
                        );
                        assert_eq!(
                            count_rows(
                                pool,
                                "user_watch_progress",
                                fixture.user_id,
                                vec![a]
                            )
                            .await?,
                            if position == 50.0 { 1 } else { 0 }
                        );
                        assert_eq!(
                            count_rows(
                                pool,
                                "user_completed_media",
                                fixture.user_id,
                                vec![a]
                            )
                            .await?,
                            if position == 95.0 { 1 } else { 0 }
                        );
                        if position == 50.0 {
                            let stored:(f32,f32)=sqlx::query_as("SELECT position,duration FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2")
                                .bind(fixture.user_id).bind(a).fetch_one(pool).await?;
                            assert_eq!(stored, (50.0, 100.0));
                        }
                        if episode {
                            let rows:Vec<(i64,i16,i16,f32,bool,Uuid)>=sqlx::query_as("SELECT tmdb_series_id,season_number,episode_number,position,is_completed,last_media_uuid FROM user_episode_state WHERE user_id=$1 AND tmdb_series_id<>$2 ORDER BY tmdb_series_id,season_number,episode_number")
                                .bind(fixture.user_id).bind(tmdb+1).fetch_all(pool).await?;
                            let expected = if position == 0.0 {
                                vec![]
                            } else {
                                vec![(
                                    tmdb,
                                    1_i16,
                                    1_i16,
                                    position,
                                    position == 95.0,
                                    if stream { id } else { f },
                                )]
                            };
                            // Earlier cases are movies; only this episode case's
                            // prepared key can be newly inserted in this cohort.
                            let current: Vec<_> = rows
                                .into_iter()
                                .filter(|r| {
                                    r.0 == tmdb
                                        || r.0 == tmdb + 100_000
                                        || r.0 == 999999
                                })
                                .collect();
                            assert_eq!(
                                current, expected,
                                "episode identity/hint must be the prepared value"
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

async fn run_progress_race(
    options: sqlx::postgres::PgPoolOptions,
    connect: sqlx::postgres::PgConnectOptions,
    phase: ProgressRacePhase,
) -> Result<()> {
    use futures_util::FutureExt;
    let pool = options
        .max_connections(8)
        .connect_with(
            connect.application_name(&format!("watch-race-{phase:?}")),
        )
        .await?;
    let result =
        std::panic::AssertUnwindSafe(progress_race_cases(&pool, phase))
            .catch_unwind()
            .await;
    pool.close().await;
    match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn watch_progress_waiting_for_account_revalidates_concurrent_cleanup_aliases_lowercase_account(
    pool_options: sqlx::postgres::PgPoolOptions,
    connect_options: sqlx::postgres::PgConnectOptions,
) -> Result<()> {
    run_progress_race(
        pool_options,
        connect_options,
        ProgressRacePhase::BeforePreparation,
    )
    .await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn watch_progress_prepared_footprint_excludes_aliases_committed_while_write_waits(
    pool_options: sqlx::postgres::PgPoolOptions,
    connect_options: sqlx::postgres::PgConnectOptions,
) -> Result<()> {
    run_progress_race(
        pool_options,
        connect_options,
        ProgressRacePhase::PreparedFootprint,
    )
    .await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn watch_progress_prepared_target_resists_concurrent_alias_retarget(
    pool_options: sqlx::postgres::PgPoolOptions,
    connect_options: sqlx::postgres::PgConnectOptions,
) -> Result<()> {
    run_progress_race(
        pool_options,
        connect_options,
        ProgressRacePhase::PreparedIdentity,
    )
    .await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn watch_progress_cleanup_transport_limit_refuses_overflow_without_truncation(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::domain::watch::MAX_WATCH_PROGRESS_CLEANUP_UUIDS;
    let fixture = scoped_watch_fixture(&pool, "watch_alias_limit").await?;
    // Canonical UUID + canonical file + these extras exactly fill the bound.
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) SELECT x.id,$1,$2,'movie','/tmp/'||x.id::text,'alias-limit.mkv',100 FROM (SELECT gen_random_uuid() id FROM generate_series(1,$3::bigint)) x")
        .bind(fixture.movies).bind(fixture.baseline_movie).bind((MAX_WATCH_PROGRESS_CLEANUP_UUIDS-2) as i64).execute(&pool).await?;
    for id in [fixture.baseline_movie, fixture.baseline_file] {
        fixture.server.post(v1::watch::UPDATE_PROGRESS).add_header("Authorization",bearer(&fixture.access_token))
            .json(&json!({"media_id":id,"media_type":"Movie","position":50.0,"duration":100.0})).await.assert_status(StatusCode::NO_CONTENT);
        fixture
            .server
            .post(&stream_progress_path("Movie", id))
            .add_header("Authorization", bearer(&fixture.access_token))
            .json(&json!({"position":50.0,"duration":100.0}))
            .await
            .assert_status(StatusCode::NO_CONTENT);
    }
    let extra = Uuid::new_v4();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'overflow.mkv',100)")
        .bind(extra).bind(fixture.movies).bind(fixture.baseline_movie).bind(format!("/tmp/{extra}.mkv")).execute(&pool).await?;
    let before = watch_write_snapshot(&pool, fixture.user_id).await?;
    for id in [fixture.baseline_movie, fixture.baseline_file] {
        for position in [0.0, 50.0, 95.0] {
            for stream in [false, true] {
                let path = if stream {
                    stream_progress_path("Movie", id)
                } else {
                    v1::watch::UPDATE_PROGRESS.to_string()
                };
                let body = if stream {
                    json!({"position":position,"duration":100.0})
                } else {
                    json!({"media_id":id,"media_type":"Movie","position":position,"duration":100.0})
                };
                let response = fixture
                    .server
                    .post(&path)
                    .add_header("Authorization", bearer(&fixture.access_token))
                    .json(&body)
                    .await;
                response.assert_status(StatusCode::CONFLICT);
                assert_eq!(
                    response.text(),
                    "watch_cleanup_alias_limit_exceeded"
                );
                assert_eq!(
                    watch_write_snapshot(&pool, fixture.user_id).await?,
                    before,
                    "overflow must not truncate or mutate watch state"
                );
            }
        }
    }
    Ok(())
}
