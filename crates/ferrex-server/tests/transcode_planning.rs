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
        cache: temp.path().join("transcode-only-cache"),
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
    assert!(!temp.path().join("transcode-only-cache").exists());
    Ok(())
}

/// Uses real TLS and the actual direct-QUIC bridge, not a router-only stand-in.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "explicit media/transport acceptance with FFmpeg"]
async fn segmented_playback_over_https_and_direct_quic(
    pool: PgPool,
) -> Result<()> {
    use anyhow::ensure;
    use ferrex_connect::Bridge;
    use ferrex_server::infra::direct_connect::DirectListener;
    use serde_json::Value;
    let (_, state, temp) = common::build_test_app_with_transport_security(
        pool.clone(),
        &NoopStartupHooks,
    )
    .await?
    .into_parts();
    let native_qa =
        std::env::var("FERREX_TRANSCODE_NATIVE_QA").as_deref() == Ok("1");
    let state = state.with_transcoding_config(Some(WorkerConfig {
        ffmpeg: "ffmpeg".into(),
        ffprobe: "ffprobe".into(),
        device: std::env::var_os("FERREX_TEST_GPU")
            .map(Into::into)
            .unwrap_or_else(|| "/missing/gpu".into()),
        cache: temp.path().join("jobs"),
    }));
    let router =
        ferrex_server::infra::http_app::create_app(state.clone(), true);
    let setup = TestServer::new(router.clone())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&setup, &state, "transcode_owner").await?;
    let (_, other_token) =
        common::create_test_account(&setup, &state, "transcode_other").await?;
    let library = Uuid::new_v4();
    let file = Uuid::new_v4();
    let source = temp.path().join("sample.mkv");
    let output = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=24:duration=18",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=18:sample_rate=48000",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880:duration=18:sample_rate=48000",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
            "-c:v",
            "libx264",
            "-profile:v",
            "high",
            "-g",
            "48",
            "-c:a",
            "flac",
        ])
        .arg(&source)
        .output()?;
    ensure!(
        output.status.success(),
        "fixture generation failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Transcode test','movies',ARRAY['/tmp'])").bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,'movie',$4,'sample.mkv',$5,true)")
        .bind(file).bind(library).bind(Uuid::new_v4()).bind(source.to_string_lossy().as_ref()).bind(source.metadata()?.len() as i64).execute(&pool).await?;
    let server_id: Uuid = sqlx::query_scalar(
        "SELECT server_id FROM content_access_server WHERE singleton=true",
    )
    .fetch_one(&pool)
    .await?;
    let key = ferrex_server::infra::direct_identity::load_or_create(
        &temp.path().join("identity.json"),
        server_id,
    )?;
    let listener = DirectListener::bind(
        key,
        "127.0.0.1:0".parse()?,
        false,
        None,
        router.clone(),
        server_id,
    )
    .await?;
    let bridge = Bridge::start(listener.descriptor()).await?;
    let cert = rcgen::generate_simple_self_signed(vec![
        "localhost".into(),
        "127.0.0.1".into(),
    ])?;
    let pem = cert.cert.pem();
    let tls = axum_server::tls_rustls::RustlsConfig::from_pem(
        pem.clone().into_bytes(),
        cert.signing_key.serialize_pem().into_bytes(),
    )
    .await?;
    let socket = std::net::TcpListener::bind(if native_qa {
        "127.0.0.1:39130"
    } else {
        "127.0.0.1:0"
    })?;
    socket.set_nonblocking(true)?;
    let address = socket.local_addr()?;
    let handle = axum_server::Handle::new();
    let server = axum_server::from_tcp_rustls(socket, tls)?
        .handle(handle.clone())
        .serve(router.into_make_service());
    let serving = tokio::spawn(server);
    let client = reqwest::Client::builder()
        .add_root_certificate(reqwest::Certificate::from_pem(pem.as_bytes())?)
        .timeout(std::time::Duration::from_secs(90))
        .build()?;
    let caps = json!({"version":1,"containers":["mkv"],"video":[{"codec":"h264","profiles":["High"],"max_width":1920,"max_height":1080,"max_bit_depth":8,"hdr":false}],"audio":["aac"],"max_audio_channels":2,"subtitles":[],"hls_fmp4":true});
    for origin in [
        format!("https://localhost:{}", address.port()),
        bridge.base_url().to_owned(),
    ] {
        let start_url = format!("{origin}/api/v1/stream/{file}/transcode");
        // Select the second audio track, then repeat with the first track.
        for audio in [2, 1] {
            let response = client
                .post(&start_url)
                .bearer_auth(&token)
                .json(&json!({"capabilities":caps,"tracks":{"audio":audio}}))
                .send()
                .await?;
            ensure!(
                response.status().is_success(),
                "start returned {}",
                response.status()
            );
            let started: Value = response.json().await?;
            assert_eq!(started["data"]["plan"]["video"], "copy");
            assert_eq!(started["data"]["plan"]["audio"], "aac");
            assert_eq!(started["data"]["source"]["audio_index"], audio);
            let session = started["data"]["session_id"].as_str().unwrap();
            let ticket: Value = client
                .get(format!("{origin}/api/v1/stream/{file}/ticket"))
                .bearer_auth(&token)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            let bearer = ticket["data"]["access_token"].as_str().unwrap();
            let manifest_url = reqwest::Url::parse(&format!(
                "{origin}/api/v1/stream/{file}?transcode_session={session}&asset=index.m3u8"
            ))?;
            let manifest = client
                .get(manifest_url.clone())
                .bearer_auth(bearer)
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?;
            assert_eq!(
                manifest
                    .lines()
                    .filter(|s| s.starts_with("#EXT-X-MEDIA:TYPE=AUDIO"))
                    .count(),
                2
            );
            let video_reference = manifest
                .lines()
                .find(|s| !s.starts_with('#') && !s.is_empty())
                .unwrap();
            let manifest = client
                .get(manifest_url.join(video_reference)?)
                .bearer_auth(bearer)
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?;
            assert!(manifest.contains("#EXT-X-ENDLIST"));
            assert!(!manifest.contains(bearer));
            // Request a future segment first; then rewind. Init and media URIs
            // must retain both HTTPS origin and the bridge's opaque path prefix.
            for index in [2usize, 0] {
                let init = manifest
                    .lines()
                    .filter_map(|s| s.strip_prefix("#EXT-X-MAP:URI=\""))
                    .next()
                    .unwrap()
                    .trim_end_matches('"');
                let segment = manifest
                    .lines()
                    .filter(|s| !s.starts_with('#'))
                    .nth(index)
                    .unwrap();
                let mut bytes = Vec::new();
                for reference in [init, segment] {
                    let url = manifest_url.join(reference)?;
                    assert!(url.as_str().starts_with(&origin));
                    let denied = client
                        .get(url.clone())
                        .bearer_auth(&other_token)
                        .send()
                        .await?;
                    assert_eq!(denied.status(), 404);
                    let response = client
                        .get(url)
                        .bearer_auth(bearer)
                        .send()
                        .await?
                        .error_for_status()?;
                    bytes.extend_from_slice(&response.bytes().await?);
                }
                let decoded = temp.path().join("decoded.mp4");
                tokio::fs::write(&decoded, bytes).await?;
                let probe = std::process::Command::new("ffprobe")
                    .args([
                        "-v",
                        "error",
                        "-select_streams",
                        "v:0",
                        "-count_frames",
                        "-show_streams",
                        "-of",
                        "json",
                    ])
                    .arg(&decoded)
                    .output()?;
                ensure!(probe.status.success(), "segment inspection failed");
                let info: Value = serde_json::from_slice(&probe.stdout)?;
                assert_eq!(info["streams"][0]["nb_read_frames"], "144");
                let start: f64 = info["streams"][0]["start_time"]
                    .as_str()
                    .unwrap()
                    .parse()?;
                ensure!(
                    (start - index as f64 * 6.0).abs() < 0.05,
                    "video segment starts late: {start}"
                );
                let result = std::process::Command::new("ffmpeg")
                    .args(["-v", "error", "-xerror", "-i"])
                    .arg(decoded)
                    .args(["-f", "null", "-"])
                    .output()?;
                ensure!(
                    result.status.success(),
                    "segment failed decode: {}",
                    String::from_utf8_lossy(&result.stderr)
                );
            }
            // Both alternate audio renditions are independently decodable.
            for track in [1, 2] {
                let base = format!(
                    "{origin}/api/v1/stream/{file}?transcode_session={session}&asset=audio-{track:06}-"
                );
                let mut bytes = client
                    .get(format!("{base}init-000000.mp4"))
                    .bearer_auth(bearer)
                    .send()
                    .await?
                    .error_for_status()?
                    .bytes()
                    .await?
                    .to_vec();
                bytes.extend_from_slice(
                    &client
                        .get(format!("{base}segment-000000.m4s"))
                        .bearer_auth(bearer)
                        .send()
                        .await?
                        .error_for_status()?
                        .bytes()
                        .await?,
                );
                let output = temp.path().join("audio.mp4");
                tokio::fs::write(&output, bytes).await?;
                let decoded = std::process::Command::new("ffmpeg")
                    .args(["-v", "error", "-xerror", "-i"])
                    .arg(output)
                    .args(["-f", "null", "-"])
                    .output()?;
                ensure!(
                    decoded.status.success(),
                    "audio rendition decode failed"
                );
            }
            let stop = client
                .delete(format!("{start_url}/{session}"))
                .bearer_auth(&token)
                .send()
                .await?;
            assert_eq!(stop.status(), 204);
            assert_eq!(
                client
                    .get(manifest_url)
                    .bearer_auth(bearer)
                    .send()
                    .await?
                    .status(),
                404
            );
        }
    }
    if native_qa {
        ensure!(
            std::env::var_os("FERREX_TEST_GPU").is_some(),
            "native acceptance requires explicit GPU check"
        );
        let native_source = temp.path().join("native-ffv1.mkv");
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&source)
            .args(["-map", "0", "-c:v", "ffv1", "-c:a", "copy"])
            .arg(&native_source)
            .output()?;
        ensure!(made.status.success(), "native fixture generation failed");
        let native_file = Uuid::new_v4();
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,'movie',$4,'native-ffv1.mkv',$5,true)")
            .bind(native_file).bind(library).bind(Uuid::new_v4()).bind(native_source.to_string_lossy().as_ref()).bind(native_source.metadata()?.len() as i64).execute(&pool).await?;
        let info = json!({"https":format!("https://localhost:{}",address.port()),"direct":bridge.base_url(),"certificate":pem,"token":token,"file":native_file,"capabilities":caps});
        let done = std::sync::Arc::new(tokio::sync::Notify::new());
        let signal = done.clone();
        let control = axum::Router::new()
            .route(
                "/info",
                axum::routing::get(move || {
                    let info = info.clone();
                    async move { axum::Json(info) }
                }),
            )
            .route(
                "/done",
                axum::routing::post(move || {
                    let signal = signal.clone();
                    async move {
                        signal.notify_one();
                        axum::http::StatusCode::NO_CONTENT
                    }
                }),
            );
        let control_socket =
            tokio::net::TcpListener::bind("127.0.0.1:39131").await?;
        let stop = tokio_util::sync::CancellationToken::new();
        let stopped = stop.clone();
        let control_task = tokio::spawn(async move {
            axum::serve(control_socket, control)
                .with_graceful_shutdown(stopped.cancelled_owned())
                .await
        });
        println!(
            "Native QA fixture ready on loopback control port 39131 (credentials omitted)"
        );
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1200),
            done.notified(),
        )
        .await;
        stop.cancel();
        control_task.await??;
        result?;
    }
    let _ = owner;
    bridge.close().await;
    listener.close().await;
    handle.graceful_shutdown(Some(std::time::Duration::from_secs(1)));
    serving.await??;
    state.context().shutdown_token().cancel();
    Ok(())
}
