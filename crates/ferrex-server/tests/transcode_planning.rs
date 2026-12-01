//! Real authorization and feature-gate checks for experimental playback planning.
use anyhow::Result;
use axum_test::TestServer;
use ferrex_server::infra::{
    startup::NoopStartupHooks, transcoding::WorkerConfig,
};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;
mod common;
fn capabilities() -> serde_json::Value {
    json!({"version":1,"containers":["mkv"],"video":[],"audio":["aac"],"max_audio_channels":2,"subtitles":[],"hls_fmp4":true})
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn disabled_planning_and_inaccessible_sources_never_run_probe(
    pool: PgPool,
) -> Result<()> {
    let (_, state, temp) =
        common::build_test_app_with_hooks(pool, &NoopStartupHooks)
            .await?
            .into_parts();
    let disabled = state.clone().with_transcoding_config(None);
    let server = TestServer::new(ferrex_server::infra::http_app::create_app(
        disabled.clone(),
        true,
    ))
    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (_, token) =
        common::create_test_account(&server, &state, "transcode_test").await?;
    let path = format!("/api/v1/stream/{}/plan", Uuid::new_v4());
    let body = json!({"capabilities":capabilities()});
    server
        .post(&path)
        .add_header("Authorization", format!("Bearer {token}"))
        .json(&body)
        .await
        .assert_status_not_found();
    let enabled = state.with_transcoding_config(Some(WorkerConfig {
        ffmpeg: "/missing/ffmpeg".into(),
        ffprobe: "/missing/ffprobe".into(),
        device: "/missing/gpu".into(),
        cache: temp.path().join("cache"),
    }));
    let server = TestServer::new(ferrex_server::infra::http_app::create_app(
        enabled, true,
    ))
    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    server
        .post(&path)
        .json(&body)
        .await
        .assert_status_unauthorized();
    server
        .post(&path)
        .add_header("Authorization", format!("Bearer {token}"))
        .json(&body)
        .await
        .assert_status_not_found();
    assert!(!temp.path().join("cache").exists());
    Ok(())
}
