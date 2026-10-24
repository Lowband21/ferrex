//! Route-scoped gzip on the mounted v1 router.
//!
//! Large JSON groups (indices, Home, protected JSON) are gzip-encoded only for
//! clients that ask; everything else, and every request without
//! `Accept-Encoding`, keeps its exact identity framing.
use anyhow::Result;
use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Request, StatusCode, header},
    response::sse::{Event, Sse},
    routing::get,
};
use axum_test::{TestResponse, TestServer};
use chrono::{Duration, Utc};
use ferrex_core::{
    api::{
        routes::{utils::replace_param, v1},
        types::companion::*,
    },
    infra::cache::ImageFileStore,
};
use ferrex_server::infra::{
    middleware::api_compression_layer, startup::NoopStartupHooks,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{io::Read, net::SocketAddr, time::Instant};
use tower::ServiceExt;
use uuid::Uuid;

#[path = "fixtures/catalog.rs"]
mod catalog_fixture;
mod common;

fn gunzip(bytes: &[u8]) -> Vec<u8> {
    let mut decoded = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_end(&mut decoded)
        .expect("valid gzip body");
    decoded
}

fn header_value(
    headers: &HeaderMap,
    name: header::HeaderName,
) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn varies_on_encoding(headers: &HeaderMap) -> bool {
    headers.get_all(header::VARY).iter().any(|value| {
        value
            .to_str()
            .is_ok_and(|v| v.to_ascii_lowercase().contains("accept-encoding"))
    })
}

/// Identity framing: no encoding and an exact Content-Length. Compressible
/// routes also say `Vary: accept-encoding` on identity replies (correct for
/// caches); routes outside the allowlist must not.
fn assert_identity(response: &TestResponse) {
    let headers = response.headers();
    assert_eq!(header_value(headers, header::CONTENT_ENCODING), None);
    assert_eq!(
        header_value(headers, header::CONTENT_LENGTH),
        Some(response.as_bytes().len().to_string())
    );
}

/// Identity framing on a route the compression layer never touches.
fn assert_untouched(response: &TestResponse) {
    assert_identity(response);
    assert!(!varies_on_encoding(response.headers()));
}

/// Parsed body without per-request wall-clock stamps (`evaluated_at`), which
/// legitimately differ between two otherwise identical home reads.
fn stable_json(bytes: &[u8]) -> Value {
    fn strip(value: &mut Value) {
        match value {
            Value::Object(map) => {
                map.remove("evaluated_at");
                map.values_mut().for_each(strip);
            }
            Value::Array(items) => items.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut value = serde_json::from_slice::<Value>(bytes).unwrap();
    strip(&mut value);
    value
}

/// gzip framing whose decoded body equals the identity response.
fn assert_gzip_of(gzip: &TestResponse, identity: &TestResponse) -> usize {
    let headers = gzip.headers();
    assert_eq!(
        header_value(headers, header::CONTENT_ENCODING).as_deref(),
        Some("gzip")
    );
    assert!(varies_on_encoding(headers));
    assert_eq!(header_value(headers, header::CONTENT_LENGTH), None);
    let decoded = gunzip(gzip.as_bytes());
    assert_eq!(stable_json(&decoded), stable_json(identity.as_bytes()));
    gzip.as_bytes().len()
}

fn evidence(label: &str, identity: &[u8], gzip_bytes: usize) {
    let started = Instant::now();
    let mut encoder =
        flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut encoder, identity).unwrap();
    let local = encoder.finish().unwrap();
    println!(
        "{label}: identity {} B, gzip(Fastest) {} B ({:.1}%), local level-1 encode {} B in {:.2} ms",
        identity.len(),
        gzip_bytes,
        100.0 * gzip_bytes as f64 / identity.len() as f64,
        local.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
}

async fn companion_login(
    pool: &PgPool,
    state: &ferrex_server::infra::app_state::AppState,
    owner: Uuid,
) -> Result<String> {
    let device = Uuid::now_v7();
    let token = Uuid::now_v7().to_string();
    sqlx::query("INSERT INTO auth_device_sessions(id,user_id,device_fingerprint,device_name,status,first_authenticated_by,trusted_until,metadata) VALUES($1,$2,$3,'Compression TV','trusted',$2,now()+interval '1 day',$4)")
        .bind(device).bind(owner).bind(device.simple().to_string().repeat(2)).bind(json!({"device_id":Uuid::now_v7()})).execute(pool).await?;
    sqlx::query("INSERT INTO auth_sessions(id,user_id,device_session_id,session_token_hash,expires_at) VALUES($1,$2,$3,$4,now()+interval '1 hour')")
        .bind(Uuid::now_v7()).bind(owner).bind(device).bind(state.auth_crypto().hash_token(&token)).execute(pool).await?;
    Ok(format!("Bearer {token}"))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn structured_groups_gzip_on_request_and_media_images_stay_identity(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, tempdir) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .clone()
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "compression_owner")
            .await?;
    let auth = format!("Bearer {token}");

    let movies = Uuid::now_v7();
    let series = Uuid::now_v7();
    let hidden = Uuid::now_v7();
    catalog_fixture::seed(&pool, movies, series, hidden).await?;

    // Media and image fixtures in a separately granted library.
    let media_library = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Compression Media','movies',ARRAY['/compression'])").bind(media_library).execute(&pool).await?;
    let compressible = "{\"looks\":\"like json\"}".repeat(4096).into_bytes();
    let mut streams = Vec::new();
    for name in ["clip.mkv", "payload.bin"] {
        let file = Uuid::now_v7();
        let path = tempdir.path().join(name);
        tokio::fs::write(&path, &compressible).await?;
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,'movie',$4,$5,$6,TRUE)")
            .bind(file).bind(media_library).bind(Uuid::now_v7())
            .bind(path.to_string_lossy().to_string()).bind(name)
            .bind(compressible.len() as i64).execute(&pool).await?;
        streams.push(file);
    }
    let movie = Uuid::now_v7();
    let movie_file = Uuid::now_v7();
    let image = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie','/compression/movie.mkv','movie.mkv',100)").bind(movie_file).bind(media_library).bind(movie).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,777,'Compression Poster',1)").bind(movie).bind(media_library).bind(movie_file).execute(&pool).await?;
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster','/compression.jpg',$2,'movie',100,150,0,0)").bind(image).bind(movie).execute(&pool).await?;
    let integrity = "sha256-compression-image";
    let blob = ImageFileStore::token_from_integrity(integrity);
    let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0];
    jpeg.extend(std::iter::repeat_n(b'a', 8192));
    sqlx::query("INSERT INTO cached_images(image_id,image_variant,width,height,size_variant,cache_key,integrity,byte_len) VALUES($1,'poster',100,150,'original','compression-art',$2,$3)").bind(image).bind(integrity).bind(jpeg.len() as i32).execute(&pool).await?;
    let blob_file = state.image_service().image_blob_path(&blob)?;
    tokio::fs::create_dir_all(blob_file.parent().unwrap()).await?;
    tokio::fs::write(&blob_file, &jpeg).await?;

    state
        .unit_of_work()
        .content_access
        .update_policy(
            owner,
            owner,
            ferrex_core::api::types::content_access::UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: vec![
                    ferrex_model::LibraryId(movies),
                    ferrex_model::LibraryId(series),
                    ferrex_model::LibraryId(media_library),
                ],
            },
        )
        .await?;
    catalog_fixture::refresh(&pool).await?;

    // POST indices/all: the large library index.
    let index_request = json!({"schema_version":1,"request_id":Uuid::now_v7(),"filters":{"genres":[],"sort":"title","order":"ascending"},"expected":null});
    let index = |gzip: bool| {
        let request = server
            .post(v1::libraries::ALL_INDICES)
            .add_header("authorization", auth.as_str())
            .json(&index_request);
        if gzip {
            request.add_header("accept-encoding", "gzip")
        } else {
            request
        }
    };
    let identity = index(false).await;
    identity.assert_status_ok();
    assert_identity(&identity);
    let started = Instant::now();
    let gzip = index(true).await;
    let gzip_ms = started.elapsed().as_secs_f64() * 1000.0;
    gzip.assert_status_ok();
    let gzip_bytes = assert_gzip_of(&gzip, &identity);
    evidence("POST indices/all", identity.as_bytes(), gzip_bytes);
    println!("POST indices/all gzip request wall time {gzip_ms:.1} ms");
    assert!(identity.as_bytes().len() > 64 * 1024);
    assert!(gzip_bytes * 4 < identity.as_bytes().len());
    // `identity` (no Accept-Encoding) is still byte-identical on repeat.
    let again = index(false).await;
    assert_eq!(again.as_bytes(), identity.as_bytes());

    // GET /api/v1/home (protected group). `include_hidden` returns the full
    // pending-enrollment picker (17 rows), several KiB on every run, so the
    // gzip path is always exercised instead of hovering near the threshold.
    let home = |gzip: bool| {
        let request = server
            .get(&format!("{}?include_hidden=true", v1::home::ROOT))
            .add_header("authorization", auth.as_str());
        if gzip {
            request.add_header("accept-encoding", "gzip")
        } else {
            request
        }
    };
    let home_identity = home(false).await;
    home_identity.assert_status_ok();
    assert_identity(&home_identity);
    assert!(
        home_identity.as_bytes().len() > 2048,
        "Home fixture must stay well above the gzip threshold: {} B",
        home_identity.as_bytes().len()
    );
    let home_gzip = home(true).await;
    home_gzip.assert_status_ok();
    let home_bytes = assert_gzip_of(&home_gzip, &home_identity);
    evidence("GET home", home_identity.as_bytes(), home_bytes);

    // POST /api/v1/home/rows:read: two populated library windows filling the
    // request-wide HOME_ROWS_MEMBER_LIMIT (50). One request body is sent
    // twice so `request_id` matches.
    let rows_request = json!({
        "schema_version": 1,
        "request_id": Uuid::now_v7(),
        "expected": null,
        "windows": [
            {"row_key": {"kind": "library", "library_id": movies, "media_kind": "movie"}, "query": null, "start": 0, "limit": 25},
            {"row_key": {"kind": "library", "library_id": series, "media_kind": "series"}, "query": null, "start": 0, "limit": 25},
        ],
    });
    let rows = |gzip: bool| {
        let request = server
            .post(v1::home::READ_ROWS)
            .add_header("authorization", auth.as_str())
            .json(&rows_request);
        if gzip {
            request.add_header("accept-encoding", "gzip")
        } else {
            request
        }
    };
    let rows_identity = rows(false).await;
    rows_identity.assert_status_ok();
    assert_identity(&rows_identity);
    assert!(
        rows_identity.as_bytes().len() > 4096,
        "home rows fixture must stay well above the gzip threshold: {} B",
        rows_identity.as_bytes().len()
    );
    let windows = rows_identity.json::<Value>()["data"]["windows"].clone();
    for window in windows.as_array().unwrap() {
        assert_eq!(window["state"], json!("ready"), "{window}");
        assert_eq!(window["members"].as_array().unwrap().len(), 25);
    }
    let rows_gzip = rows(true).await;
    rows_gzip.assert_status_ok();
    let rows_bytes = assert_gzip_of(&rows_gzip, &rows_identity);
    evidence("POST home/rows:read", rows_identity.as_bytes(), rows_bytes);

    // Small protected JSON stays identity even when gzip is offered.
    let small = server
        .get(v1::users::CURRENT)
        .add_header("authorization", auth.as_str())
        .add_header("accept-encoding", "gzip")
        .await;
    small.assert_status_ok();
    assert!(small.as_bytes().len() < 1024);
    assert_untouched(&small);

    // Stream PLAY: video and unknown-extension octet-stream, full and ranged.
    for file in &streams {
        let path = replace_param(v1::stream::PLAY, "{id}", file.to_string());
        let full = server
            .get(&path)
            .add_header("authorization", auth.as_str())
            .add_header("accept-encoding", "gzip")
            .await;
        full.assert_status_ok();
        assert_untouched(&full);
        assert_eq!(full.as_bytes().as_ref(), compressible.as_slice());
        assert_eq!(
            header_value(full.headers(), header::ACCEPT_RANGES).as_deref(),
            Some("bytes")
        );
        let ranged = server
            .get(&path)
            .add_header("authorization", auth.as_str())
            .add_header("accept-encoding", "gzip")
            .add_header("range", "bytes=2-1025")
            .await;
        ranged.assert_status(StatusCode::PARTIAL_CONTENT);
        assert_untouched(&ranged);
        assert_eq!(ranged.as_bytes().as_ref(), &compressible[2..1026]);
        assert!(
            header_value(ranged.headers(), header::CONTENT_RANGE).is_some()
        );
        assert_eq!(
            header_value(ranged.headers(), header::ACCEPT_RANGES).as_deref(),
            Some("bytes")
        );
    }

    // Image blob and manifest stay identity (manifest: BREACH hygiene).
    let blob_response = server
        .get(&replace_param(v1::images::BLOB_ITEM, "{token}", &blob))
        .add_header("authorization", auth.as_str())
        .add_header("accept-encoding", "gzip")
        .await;
    blob_response.assert_status_ok();
    assert_untouched(&blob_response);
    assert_eq!(blob_response.as_bytes().as_ref(), jpeg.as_slice());
    let manifest_items = (0..48)
        .map(|_| json!({"iid": Uuid::now_v7(), "imz": ferrex_model::ImageSize::poster()}))
        .collect::<Vec<_>>();
    let manifest = server
        .post(v1::images::MANIFEST)
        .add_header("authorization", auth.as_str())
        .add_header("accept", "application/json")
        .add_header("accept-encoding", "gzip")
        .json(&json!({"requests": manifest_items}))
        .await;
    manifest.assert_status_ok();
    assert!(manifest.as_bytes().len() > 1024);
    assert_untouched(&manifest);

    // Image SSE: headers only; the event stream never completes.
    let sse = router
        .clone()
        .oneshot(
            Request::get(v1::images::EVENTS)
                .header("authorization", auth.as_str())
                .header("accept-encoding", "gzip")
                .body(Body::empty())?,
        )
        .await?;
    assert_eq!(sse.status(), StatusCode::OK);
    assert!(
        header_value(sse.headers(), header::CONTENT_TYPE)
            .is_some_and(|v| v.starts_with("text/event-stream"))
    );
    assert_eq!(header_value(sse.headers(), header::CONTENT_ENCODING), None);
    drop(sse);

    // Public auth stays identity.
    let login = server
        .post(v1::auth::LOGIN)
        .add_header("accept-encoding", "gzip")
        .json(
            &json!({"username":"compression_owner","password":"Password#123"}),
        )
        .await;
    login.assert_status_ok();
    assert_untouched(&login);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn legacy_companion_json_is_rewritten_before_it_is_compressed(
    pool: PgPool,
) -> Result<()> {
    use connected::*;
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _tempdir) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let owner = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'compression companion')").bind(owner).bind(format!("cc-{owner}")).execute(&pool).await?;
    let tv = companion_login(&pool, &state, owner).await?;
    let registered = server
        .post("/api/v1/companion/receivers")
        .add_header("authorization", &tv)
        .json(&json!({"request_id":Uuid::now_v7(),"issued_at":Utc::now()-Duration::seconds(1),"expected_incarnation":null,"platform":"android_tv","protocol_version":1,"supported_actions":[]}))
        .await;
    registered.assert_status_ok();
    let target: ReceiverPresence =
        serde_json::from_value(registered.json::<Value>()["data"].clone())?;
    let snapshot = ReceiverSnapshot {
        native_observation_revision: Some(7),
        version: 1,
        fence: ReceiverFence {
            incarnation: target.incarnation,
            control_epoch: 0,
            local_generation: 1,
        },
        sequence: 1,
        context: None,
        state: RuntimeState::Idle,
        position: None,
        volume: None,
        // Enough tracks to cross the gzip threshold.
        audio_tracks: (0..48)
            .map(|n| Track {
                id: format!("audio-{n}"),
                label: format!("Fixture audio track number {n}"),
                language: Some("en".into()),
            })
            .collect(),
        subtitle_tracks: vec![],
        selected_audio: None,
        selected_subtitle: None,
        capabilities: ReceiverCapabilities {
            contexts: vec![ContextKind::Ordinary],
            actions: vec![ActionKind::PlaySelected],
        },
    };
    let path = format!(
        "/api/v1/companion/connected/receivers/{}/state",
        target.incarnation
    );
    let modern = server
        .put(&format!("{path}?native_observation_version=1"))
        .add_header("authorization", &tv)
        .add_header("accept-encoding", "gzip")
        .json(&snapshot)
        .await;
    modern.assert_status_ok();
    let modern_body = gunzip(modern.as_bytes());
    assert!(modern_body.len() > 1024);
    assert!(
        String::from_utf8_lossy(&modern_body)
            .contains("native_observation_revision")
    );
    // Exact retry as a legacy client: same receipt, field stripped, then gzip.
    let legacy = server
        .put(&path)
        .add_header("authorization", &tv)
        .add_header("accept-encoding", "gzip")
        .json(&snapshot)
        .await;
    legacy.assert_status_ok();
    assert_eq!(
        header_value(legacy.headers(), header::CONTENT_ENCODING).as_deref(),
        Some("gzip")
    );
    let legacy_body = gunzip(legacy.as_bytes());
    let legacy_json: Value = serde_json::from_slice(&legacy_body)?;
    assert!(
        !String::from_utf8_lossy(&legacy_body)
            .contains("native_observation_revision")
    );
    assert_eq!(
        legacy_json["data"]["audio_tracks"]
            .as_array()
            .unwrap()
            .len(),
        48
    );
    Ok(())
}

/// The predicate on its own: JSON/FlatBuffers above 1 KiB only.
#[tokio::test]
async fn compression_allowlist_excludes_sse_octet_stream_and_small_bodies() {
    let big_json = "[".to_owned() + &"1,".repeat(4096) + "1]";
    let big = big_json.clone();
    let app: Router =
        Router::new()
            .route(
                "/json",
                get(move || {
                    let body = big.clone();
                    async move {
                        ([(header::CONTENT_TYPE, "application/json")], body)
                    }
                }),
            )
            .route(
                "/flatbuffers",
                get(|| async {
                    (
                        [(
                            header::CONTENT_TYPE,
                            ferrex_flatbuffers::FLATBUFFERS_MIME,
                        )],
                        vec![7u8; 4096],
                    )
                }),
            )
            .route(
                "/octet",
                get(|| async {
                    (
                        [
                            (header::CONTENT_TYPE, "application/octet-stream"),
                            (header::ACCEPT_RANGES, "bytes"),
                        ],
                        vec![0u8; 4096],
                    )
                }),
            )
            .route(
                "/small",
                get(|| async {
                    ([(header::CONTENT_TYPE, "application/json")], "[1]")
                }),
            )
            .route(
                "/sse",
                get(|| async {
                    Sse::new(tokio_stream::iter((0..64).map(|n| {
                        Ok::<_, std::convert::Infallible>(
                            Event::default().data("x".repeat(64 + n)),
                        )
                    })))
                }),
            )
            .layer(api_compression_layer());
    let call = |path: &'static str, gzip: bool| {
        let app = app.clone();
        async move {
            let mut request = Request::get(path);
            if gzip {
                request = request.header("accept-encoding", "gzip");
            }
            app.oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap()
        }
    };
    for (path, compressed) in [
        ("/json", true),
        ("/flatbuffers", true),
        ("/octet", false),
        ("/small", false),
        ("/sse", false),
    ] {
        let response = call(path, true).await;
        assert_eq!(
            header_value(response.headers(), header::CONTENT_ENCODING)
                .as_deref(),
            compressed.then_some("gzip"),
            "{path}"
        );
        if !compressed {
            assert!(!varies_on_encoding(response.headers()), "{path}");
        }
        if path == "/octet" {
            assert_eq!(
                header_value(response.headers(), header::ACCEPT_RANGES)
                    .as_deref(),
                Some("bytes")
            );
        }
        let plain = call(path, false).await;
        assert_eq!(
            header_value(plain.headers(), header::CONTENT_ENCODING),
            None,
            "{path}"
        );
    }
    let json = call("/json", false).await;
    let body = axum::body::to_bytes(json.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(body.as_ref(), big_json.as_bytes());
    let gz = call("/json", true).await;
    let body = axum::body::to_bytes(gz.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(gunzip(&body), big_json.as_bytes());
}
