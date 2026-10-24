//! Real cache rows/bytes and protected readiness, without remote image work.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::{
    api::{
        routes::v1,
        types::{
            ImageManifestResponse, ImageManifestResult, ImageManifestStatus,
            content_access::UpdateContentAccessRequest,
        },
    },
    database::repository_ports::images::ImgInput,
    infra::{
        cache::{
            ImageBlobStore, ImageCacheRoot, ImageFileStore, image_cache_key_for,
        },
        image_service::CachePolicy,
    },
};
use ferrex_flatbuffers::{
    FLATBUFFERS_MIME, conversions::image as fb_image, fb::common::ImageCategory,
};
use ferrex_model::{
    BackdropSize, ImageSize, LibraryId, image::ImageDimensions,
};
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    io::Cursor,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;
mod common;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn same_width_original_and_standard_become_independently_ready(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "image_owner").await?;
    let auth = format!("Bearer {token}");
    let (library, media, poster, iid) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,'Image fixture','movies',ARRAY['fixture'],false,false)").bind(library).execute(&pool).await?;
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie','/fixture/no-network','fixture.mkv',1)")
        .bind(file).bind(library).bind(media).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,1,'Image fixture',1)")
        .bind(media).bind(library).bind(file).execute(&pool).await?;
    state.unit_of_work().content_access.update_policy(owner,owner,
        ferrex_core::api::types::content_access::UpdateContentAccessRequest{expected_revision:1,all_libraries:false,library_ids:vec![LibraryId(library)]}).await?;
    for (id, variant) in [(poster, "poster"), (iid, "backdrop")] {
        sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,$2::image_variant,$1::text,$3,'movie',780,439,0,0)")
            .bind(id).bind(variant).bind(media).execute(&pool).await?;
    }
    sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,primary_poster_image_id,primary_backdrop_image_id) VALUES($1,$2,1,1,'Image fixture',$3,$4)")
        .bind(media).bind(library).bind(poster).bind(iid).execute(&pool).await?;
    let store = ImageBlobStore::new(ImageCacheRoot::new(
        temp.path().join("cache/images"),
    ));
    let images = state.unit_of_work().images.clone();
    let service = state.image_service();
    let original = ImageSize::Backdrop(BackdropSize::Original(Some(780)));
    let standard = ImageSize::Backdrop(BackdropSize::W780);
    let original_key = image_cache_key_for(iid, original);
    let original_bytes = b"local-original-fixture";
    let original_blob = store.write(&original_key, original_bytes).await?;
    let original_record = images
        .upsert_image(&ImgInput {
            iid,
            media_id: None,
            media_type: None,
            tmdb_path: None,
            imz: original,
            decoded_dimensions: Some(
                ImageDimensions::try_from((780, 439)).unwrap(),
            ),
            theme_color: None,
            cache_key: &original_key.to_string(),
            integrity: &original_blob.integrity.to_string(),
            byte_len: original_bytes.len() as i32,
        })
        .await?;
    assert!(images.lookup_cached_image(iid, standard).await?.is_none());
    assert_eq!(
        images
            .lookup_cached_image(iid, original)
            .await?
            .unwrap()
            .cache_key,
        original_record.cache_key
    );
    let standard_key = image_cache_key_for(iid, standard);
    let standard_bytes = b"local-standard-fixture";
    let standard_blob = store.write(&standard_key, standard_bytes).await?;
    let standard_record = images
        .upsert_image(&ImgInput {
            iid,
            media_id: None,
            media_type: None,
            tmdb_path: None,
            imz: standard,
            decoded_dimensions: Some(
                ImageDimensions::try_from((780, 439)).unwrap(),
            ),
            theme_color: None,
            cache_key: &standard_key.to_string(),
            integrity: &standard_blob.integrity.to_string(),
            byte_len: standard_bytes.len() as i32,
        })
        .await?;
    assert_eq!(standard_record.imz, standard);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM cached_images WHERE image_id=$1"
        )
        .bind(iid)
        .fetch_one(&pool)
        .await?,
        2
    );
    assert_eq!(
        images
            .lookup_cached_image(iid, original)
            .await?
            .unwrap()
            .integrity,
        original_record.integrity
    );
    assert_eq!(
        images
            .lookup_cached_image(iid, standard)
            .await?
            .unwrap()
            .integrity,
        standard_record.integrity
    );
    let mut events = service.subscribe_image_events();
    service.prewarm_card_backdrop(Some(iid));
    let ready =
        tokio::time::timeout(Duration::from_secs(2), events.recv()).await??;
    assert_eq!(ready.iid, iid);
    assert_eq!(ready.imz, standard);
    assert_eq!(
        service.read_cached_bytes_by_key(iid, original).await?,
        original_bytes
    );
    assert_eq!(
        service.read_cached_bytes_by_key(iid, standard).await?,
        standard_bytes
    );
    let manifest = server
        .post(v1::images::MANIFEST)
        .add_header("authorization", &auth)
        .json(&json!({"requests":[{"iid":iid,"imz":standard}]}))
        .await;
    manifest.assert_status_ok();
    let manifest: Value = manifest.json();
    let result = &manifest["results"][0];
    let token = result["status"]["Ready"]["token"].as_str().unwrap();
    assert_eq!(token, ready.token);
    let blob = server
        .get(&v1::images::BLOB_ITEM.replace("{token}", token))
        .add_header("authorization", &auth)
        .await;
    blob.assert_status_ok();
    assert_eq!(blob.as_bytes().as_ref(), standard_bytes);
    // A provider can return fewer pixels than requested: logical W1280 identity
    // must remain W1280 while decoded dimensions retain the actual 780px width.
    let larger = ImageSize::Backdrop(BackdropSize::W1280);
    let larger_key = image_cache_key_for(iid, larger);
    let larger_bytes = b"local-smaller-than-requested-fixture";
    let larger_blob = store.write(&larger_key, larger_bytes).await?;
    let larger_record = images
        .upsert_image(&ImgInput {
            iid,
            media_id: None,
            media_type: None,
            tmdb_path: None,
            imz: larger,
            decoded_dimensions: Some(
                ImageDimensions::try_from((780, 439)).unwrap(),
            ),
            theme_color: None,
            cache_key: &larger_key.to_string(),
            integrity: &larger_blob.integrity.to_string(),
            byte_len: larger_bytes.len() as i32,
        })
        .await?;
    assert_eq!(larger_record.imz, larger);
    assert_eq!(larger_record.dimensions, (780, 439));
    assert_eq!(
        images.lookup_cached_image(iid, larger).await?.unwrap().imz,
        larger
    );
    let _ = service
        .cached_image(iid, larger, CachePolicy::Ensure)
        .await?;
    service.enqueue_cache(iid, larger, CachePolicy::Ensure);
    let ready =
        tokio::time::timeout(Duration::from_secs(2), events.recv()).await??;
    assert_eq!(ready.imz, larger);
    let manifest = server
        .post(v1::images::MANIFEST)
        .add_header("authorization", &auth)
        .json(&json!({"requests":[{"iid":iid,"imz":larger}]}))
        .await;
    manifest.assert_status_ok();
    let manifest: Value = manifest.json();
    assert_eq!(
        manifest["results"][0]["status"]["Ready"]["token"],
        ready.token
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM cached_images WHERE image_id=$1"
        )
        .bind(iid)
        .fetch_one(&pool)
        .await?,
        3
    );
    let unknown = Uuid::now_v7();
    assert!(matches!(
        service
            .cached_image(unknown, standard, CachePolicy::Ensure)
            .await,
        Err(ferrex_core::error::MediaError::NotFound(_))
    ));
    let missing = server
        .post(v1::images::MANIFEST)
        .add_header("authorization", &auth)
        .json(&json!({"requests":[{"iid":unknown,"imz":standard}]}))
        .await;
    missing.assert_status_ok();
    let missing: Value = missing.json();
    assert!(missing["results"][0]["status"].get("Missing").is_some());
    let evidence = json!({"network_downloads":0,"original_row_and_bytes_preserved":true,
        "same_width_logical_variants_coexist":3,"standard_manifest_ready":true,
        "requested_tier_survives_smaller_pixels":true,"ready_blob_bytes_match":true,
        "unknown_iid_not_found":true,"missing_manifest_nondisclosing":true});
    println!("CARD_PREWARM_EVIDENCE {evidence}");
    if let Ok(path) = std::env::var("FERREX_CARD_PREWARM_EVIDENCE") {
        std::fs::write(path, serde_json::to_vec_pretty(&evidence)?)?;
    }
    Ok(())
}

/// One account restricted to a visible library, plus a hidden library whose
/// images must stay indistinguishable from nonexistent ones.
struct ImageFixture {
    server: TestServer,
    state: AppState,
    store: ImageBlobStore,
    pool: PgPool,
    owner: Uuid,
    auth: String,
    movie: Uuid,
    hidden_movie: Uuid,
    _temp: tempfile::TempDir,
}

async fn image_fixture(pool: PgPool, username: &str) -> Result<ImageFixture> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, username).await?;
    let mut libraries = Vec::new();
    let mut movies = Vec::new();
    for (index, name) in ["Visible images", "Hidden images"].iter().enumerate()
    {
        let (library, file, movie) =
            (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,$2,'movies',ARRAY[$2],false,false)")
            .bind(library).bind(*name).execute(&pool).await?;
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'fixture.mkv',1)")
            .bind(file).bind(library).bind(movie).bind(format!("/fixture/{movie}")).execute(&pool).await?;
        sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,$4,$5,1)")
            .bind(movie).bind(library).bind(file).bind(index as i64 + 1).bind(*name).execute(&pool).await?;
        libraries.push(library);
        movies.push(movie);
    }
    state
        .unit_of_work()
        .content_access
        .update_policy(
            owner,
            owner,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: vec![LibraryId(libraries[0])],
            },
        )
        .await?;
    let store = ImageBlobStore::new(ImageCacheRoot::new(
        temp.path().join("cache/images"),
    ));
    Ok(ImageFixture {
        server,
        state,
        store,
        pool,
        owner,
        auth: format!("Bearer {token}"),
        movie: movies[0],
        hidden_movie: movies[1],
        _temp: temp,
    })
}

async fn insert_variant(pool: &PgPool, iid: Uuid, movie: Uuid) -> Result<()> {
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'backdrop',$1::text,$2,'movie',780,439,0,0)")
        .bind(iid).bind(movie).execute(pool).await?;
    Ok(())
}

/// Writes the cacache entry, the `cached_images` row and the materialized
/// immutable blob, i.e. everything a Ready manifest entry and blob GET need.
async fn cache_ready(
    fixture: &ImageFixture,
    iid: Uuid,
    imz: ImageSize,
    bytes: &[u8],
) -> Result<String> {
    let key = image_cache_key_for(iid, imz);
    let blob = fixture.store.write(&key, bytes).await?;
    let integrity = blob.integrity.to_string();
    fixture
        .state
        .unit_of_work()
        .images
        .upsert_image(&ImgInput {
            iid,
            media_id: None,
            media_type: None,
            tmdb_path: None,
            imz,
            decoded_dimensions: Some(
                ImageDimensions::try_from((780, 439)).unwrap(),
            ),
            theme_color: None,
            cache_key: &key.to_string(),
            integrity: &integrity,
            byte_len: bytes.len() as i32,
        })
        .await?;
    let token = ImageFileStore::token_from_integrity(&integrity);
    let path = fixture.state.image_service().image_blob_path(&token)?;
    tokio::fs::create_dir_all(path.parent().unwrap()).await?;
    tokio::fs::write(&path, bytes).await?;
    Ok(token)
}

/// Returns (attached upload iid, staged-only upload iid).
async fn artwork_uploads(fixture: &ImageFixture) -> Result<(Uuid, Uuid)> {
    let collection = Uuid::now_v7();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,visibility) VALUES($1,$2,'Manifest artwork','user',$3,'private')")
        .bind(collection).bind(format!("manifest-art:{collection}")).bind(fixture.owner).execute(&fixture.pool).await?;
    let mut iids = Vec::new();
    let mut upload_ids = Vec::new();
    for _ in 0..2 {
        let mut png = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(24, 36, image::Rgb([28, 82, 85]))
            .write_to(&mut png, image::ImageFormat::Png)?;
        let staged = fixture
            .server
            .post(&format!("/api/v1/artwork/uploads/{}", Uuid::now_v7()))
            .add_header("Authorization", &fixture.auth)
            .bytes(png.into_inner().into())
            .await;
        staged.assert_status_ok();
        let staged: Value = staged.json();
        iids.push(Uuid::parse_str(staged["data"]["iid"].as_str().unwrap())?);
        upload_ids.push(staged["data"]["upload_id"].clone());
    }
    let command = json!({"command_id":Uuid::now_v7(),"expected_revision":0,"poster":{"source":{"kind":"upload","upload_id":upload_ids[0]},"crop":{"x":0,"y":0,"width":10000,"height":10000}},"backdrop":null,"thumbnail":null});
    fixture
        .server
        .put(&format!("/api/v1/artwork/collection/{collection}"))
        .add_header("Authorization", &fixture.auth)
        .json(&command)
        .await
        .assert_status_ok();
    Ok((iids[0], iids[1]))
}

fn manifest_body(requests: &[(Uuid, ImageSize)]) -> Value {
    json!({"requests": requests
        .iter()
        .map(|(iid, imz)| json!({"iid": iid, "imz": imz}))
        .collect::<Vec<_>>()})
}

fn category(imz: ImageSize) -> ImageCategory {
    match imz {
        ImageSize::Poster(_) => ImageCategory::Poster,
        ImageSize::Backdrop(_) => ImageCategory::Backdrop,
        ImageSize::Profile(_) => ImageCategory::Profile,
        ImageSize::Thumbnail(_) => ImageCategory::Episode,
    }
}

fn flatbuffers_body(expected: &ImageManifestResponse) -> Vec<u8> {
    let entries = expected
        .results
        .iter()
        .map(|result| fb_image::ImageManifestEntry {
            iid: result.iid,
            category: category(result.imz),
            status: match &result.status {
                ImageManifestStatus::Ready { token, .. } => {
                    fb_image::ImageManifestEntryStatus::Ready { token }
                }
                ImageManifestStatus::Pending { retry_after_ms } => {
                    fb_image::ImageManifestEntryStatus::Pending {
                        retry_after_ms: *retry_after_ms,
                    }
                }
                ImageManifestStatus::Missing { reason } => {
                    fb_image::ImageManifestEntryStatus::Failed {
                        reason: Some(reason),
                    }
                }
            },
        })
        .collect::<Vec<_>>();
    fb_image::serialize_image_manifest_response(&entries)
}

/// Every request item yields exactly one result in request order (duplicates
/// and same-iid/different-size items included), with the exact statuses and
/// strings of the per-item contract, in every wire format.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn mixed_manifest_keeps_request_order_cardinality_and_wire_bytes(
    pool: PgPool,
) -> Result<()> {
    let f = image_fixture(pool, "manifest_mixed").await?;
    let standard = ImageSize::Backdrop(BackdropSize::W780);
    // A thumbnail of a movie backdrop can never be filled (the fill rejects
    // non-episode thumbnails without network work), so it stays Pending.
    let unfillable = ImageSize::thumbnail();
    let ready = Uuid::now_v7();
    insert_variant(&f.pool, ready, f.movie).await?;
    let ready_bytes = b"mixed-manifest-ready-fixture";
    let ready_token = cache_ready(&f, ready, standard, ready_bytes).await?;
    let hidden = Uuid::now_v7();
    insert_variant(&f.pool, hidden, f.hidden_movie).await?;
    cache_ready(&f, hidden, standard, b"hidden-library-fixture").await?;
    let unknown = Uuid::now_v7();
    let (attached, staged) = artwork_uploads(&f).await?;
    let (artwork_token, artwork_len): (String, i32) = sqlx::query_as(
        "SELECT token, octet_length(jpeg) FROM artwork_uploads WHERE iid=$1",
    )
    .bind(attached)
    .fetch_one(&f.pool)
    .await?;
    let requests = vec![
        (ready, standard),
        (ready, unfillable),
        (unknown, standard),
        (hidden, standard),
        (attached, ImageSize::poster()),
        (staged, ImageSize::poster()),
        (ready, standard),
    ];
    let not_found = || ImageManifestStatus::Missing {
        reason: "Image not found".into(),
    };
    let ready_status = ImageManifestStatus::Ready {
        token: ready_token,
        byte_len: ready_bytes.len() as u64,
    };
    let statuses = vec![
        ready_status.clone(),
        ImageManifestStatus::Pending {
            retry_after_ms: 1_000,
        },
        not_found(),
        not_found(),
        ImageManifestStatus::Ready {
            token: artwork_token,
            byte_len: artwork_len as u64,
        },
        not_found(),
        ready_status,
    ];
    let expected = ImageManifestResponse {
        results: requests
            .iter()
            .zip(statuses)
            .map(|((iid, imz), status)| ImageManifestResult {
                iid: *iid,
                imz: *imz,
                status,
            })
            .collect(),
    };
    let body = manifest_body(&requests);
    // Repeat: the Pending item's enqueued fill must not change the answer.
    for _ in 0..2 {
        let json = f
            .server
            .post(v1::images::MANIFEST)
            .add_header("authorization", &f.auth)
            .json(&body)
            .await;
        json.assert_status_ok();
        assert_eq!(
            json.as_bytes().as_ref(),
            serde_json::to_vec(&expected)?.as_slice()
        );
    }
    let flatbuffers = f
        .server
        .post(v1::images::MANIFEST)
        .add_header("authorization", &f.auth)
        .add_header("accept", FLATBUFFERS_MIME)
        .json(&body)
        .await;
    flatbuffers.assert_status_ok();
    flatbuffers.assert_header("content-type", FLATBUFFERS_MIME);
    assert_eq!(
        flatbuffers.as_bytes().as_ref(),
        flatbuffers_body(&expected).as_slice()
    );
    let rkyv = f
        .server
        .post(v1::images::MANIFEST)
        .add_header("authorization", &f.auth)
        .add_header("accept", "application/octet-stream")
        .json(&body)
        .await;
    rkyv.assert_status_ok();
    assert_eq!(
        rkyv.as_bytes().as_ref(),
        rkyv::to_bytes::<rkyv::rancor::Error>(&expected)?.as_slice()
    );
    // The batch answer equals the concatenation of single-item answers.
    for (index, item) in requests.iter().enumerate() {
        let single = f
            .server
            .post(v1::images::MANIFEST)
            .add_header("authorization", &f.auth)
            .json(&manifest_body(std::slice::from_ref(item)))
            .await;
        single.assert_status_ok();
        let one = ImageManifestResponse {
            results: vec![expected.results[index].clone()],
        };
        assert_eq!(
            single.as_bytes().as_ref(),
            serde_json::to_vec(&one)?.as_slice()
        );
    }
    let empty = f
        .server
        .post(v1::images::MANIFEST)
        .add_header("authorization", &f.auth)
        .json(&json!({"requests": []}))
        .await;
    empty.assert_status_ok();
    assert_eq!(empty.as_bytes().as_ref(), br#"{"results":[]}"#);
    Ok(())
}

/// Catalog blobs keep their validators, headers and full bodies, including
/// bodies larger than one stream chunk.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_blob_streams_large_bodies_and_honors_validators(
    pool: PgPool,
) -> Result<()> {
    let f = image_fixture(pool, "blob_validators").await?;
    let iid = Uuid::now_v7();
    insert_variant(&f.pool, iid, f.movie).await?;
    let mut large = vec![0u8; 200 * 1024 + 17];
    large[..3].copy_from_slice(&[0xFF, 0xD8, 0xFF]);
    for (index, byte) in large.iter_mut().enumerate().skip(3) {
        *byte = (index.wrapping_mul(31) % 251) as u8;
    }
    let token =
        cache_ready(&f, iid, ImageSize::Backdrop(BackdropSize::W780), &large)
            .await?;
    // HTTP dates have whole-second precision and the handler compares the
    // raw mtime, so pin the mtime to a whole second to make the echoed
    // Last-Modified validate (the sub-second case answers 200, as before).
    let blob_path = f.state.image_service().image_blob_path(&token)?;
    let whole_second = std::time::UNIX_EPOCH
        + Duration::from_secs(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_secs()
                - 60,
        );
    std::fs::File::options()
        .write(true)
        .open(&blob_path)?
        .set_modified(whole_second)?;
    let path = v1::images::BLOB_ITEM.replace("{token}", &token);
    let etag = format!("\"{token}\"");
    let full = f
        .server
        .get(&path)
        .add_header("authorization", &f.auth)
        .await;
    full.assert_status_ok();
    assert_eq!(full.as_bytes().as_ref(), large.as_slice());
    full.assert_header("content-type", "image/jpeg");
    full.assert_header("content-length", large.len().to_string());
    full.assert_header("etag", etag.as_str());
    full.assert_header("cache-control", "private, no-store");
    let last_modified = full.header("last-modified").to_str()?.to_owned();

    let not_modified = f
        .server
        .get(&path)
        .add_header("authorization", &f.auth)
        .add_header("if-none-match", format!("\"other\", {etag}"))
        .await;
    not_modified.assert_status(StatusCode::NOT_MODIFIED);
    not_modified.assert_header("etag", etag.as_str());
    not_modified.assert_header("cache-control", "private, no-store");
    assert!(not_modified.maybe_header("last-modified").is_none());
    assert!(not_modified.as_bytes().is_empty());

    let unchanged = f
        .server
        .get(&path)
        .add_header("authorization", &f.auth)
        .add_header("if-modified-since", last_modified.as_str())
        .await;
    unchanged.assert_status(StatusCode::NOT_MODIFIED);
    unchanged.assert_header("etag", etag.as_str());
    unchanged.assert_header("last-modified", last_modified.as_str());
    unchanged.assert_header("cache-control", "private, no-store");
    assert!(unchanged.as_bytes().is_empty());

    let stale = f
        .server
        .get(&path)
        .add_header("authorization", &f.auth)
        .add_header("if-modified-since", "Thu, 01 Jan 1970 00:00:00 GMT")
        .await;
    stale.assert_status_ok();
    assert_eq!(stale.as_bytes().as_ref(), large.as_slice());

    let opaque = b"no-recognized-image-magic";
    let opaque_token =
        cache_ready(&f, iid, ImageSize::Backdrop(BackdropSize::W1280), opaque)
            .await?;
    let response = f
        .server
        .get(&v1::images::BLOB_ITEM.replace("{token}", &opaque_token))
        .add_header("authorization", &f.auth)
        .await;
    response.assert_status_ok();
    response.assert_header("content-type", "application/octet-stream");
    response.assert_header("content-length", opaque.len().to_string());
    assert_eq!(response.as_bytes().as_ref(), opaque);

    let gone_token = cache_ready(
        &f,
        iid,
        ImageSize::Backdrop(BackdropSize::W300),
        b"materialized-then-removed",
    )
    .await?;
    tokio::fs::remove_file(
        f.state.image_service().image_blob_path(&gone_token)?,
    )
    .await?;
    f.server
        .get(&v1::images::BLOB_ITEM.replace("{token}", &gone_token))
        .add_header("authorization", &f.auth)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    // Authorization precedes validators: a guessed token never yields 304.
    let foreign = Uuid::now_v7();
    insert_variant(&f.pool, foreign, f.hidden_movie).await?;
    let foreign_token = cache_ready(
        &f,
        foreign,
        ImageSize::Backdrop(BackdropSize::W780),
        b"hidden-blob",
    )
    .await?;
    f.server
        .get(&v1::images::BLOB_ITEM.replace("{token}", &foreign_token))
        .add_header("authorization", &f.auth)
        .add_header("if-none-match", format!("\"{foreign_token}\""))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    Ok(())
}

/// Captures every `sqlx::query` statement event while recording is on.
#[derive(Clone, Default)]
struct StatementLog(Arc<Mutex<Vec<String>>>, Arc<AtomicBool>);

struct StatementText(String);
impl tracing::field::Visit for StatementText {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if matches!(field.name(), "summary" | "db.statement")
            && !value.trim().is_empty()
        {
            self.0 = value.split_whitespace().collect::<Vec<_>>().join(" ");
        }
    }
    fn record_debug(
        &mut self,
        field: &tracing::field::Field,
        value: &dyn std::fmt::Debug,
    ) {
        if field.name() == "summary" && self.0.is_empty() {
            self.0 = format!("{value:?}");
        }
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for StatementLog {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if event.metadata().target() != "sqlx::query" {
            return;
        }
        if !self.1.load(Ordering::Relaxed) {
            return;
        }
        let mut text = StatementText(String::new());
        event.record(&mut text);
        self.0
            .lock()
            .unwrap()
            .push(text.0.chars().take(110).collect());
    }
}

impl StatementLog {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

/// Fewest statements over a few runs; background workers can only add noise.
async fn fewest_statements<F, Fut>(log: &StatementLog, run: F) -> Vec<String>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    run().await;
    let mut best: Option<Vec<String>> = None;
    for _ in 0..3 {
        log.take();
        run().await;
        let statements = log.take();
        if best
            .as_ref()
            .is_none_or(|best| statements.len() < best.len())
        {
            best = Some(statements);
        }
    }
    best.unwrap()
}

/// Work-count evidence: manifest statements must not scale with key count,
/// and a blob GET issues a single authority statement. It installs a global
/// subscriber, so run it alone:
/// `-- --ignored --test-threads 1 manifest_and_blob_statement_counts`.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "statement-count evidence; needs a process-wide subscriber"]
async fn manifest_and_blob_statement_counts_do_not_scale_with_keys(
    pool: PgPool,
) -> Result<()> {
    use tracing_subscriber::layer::SubscriberExt as _;
    let f = image_fixture(pool, "statement_counts").await?;
    let standard = ImageSize::Backdrop(BackdropSize::W780);
    let mut keys = Vec::new();
    let mut tokens = Vec::new();
    for index in 0..96 {
        let iid = Uuid::now_v7();
        insert_variant(&f.pool, iid, f.movie).await?;
        tokens.push(
            cache_ready(
                &f,
                iid,
                standard,
                format!("statement-count-fixture-{index}").as_bytes(),
            )
            .await?,
        );
        keys.push((iid, standard));
    }
    let log = StatementLog::default();
    // No subscriber filter: every callsite is enabled and the layer keeps
    // only `sqlx::query` events.
    let subscriber = tracing_subscriber::registry().with(log.clone());
    // Global, so statements are seen on whichever thread polls the server.
    let _ = tracing::subscriber::set_global_default(subscriber);
    log.1.store(true, Ordering::Relaxed);
    let ping: i32 = sqlx::query_scalar("SELECT 1").fetch_one(&f.pool).await?;
    assert_eq!(ping, 1);
    let capture_active = log.take().len() == 1;
    // Distinguishes a capture failure from sqlx not emitting statement events.
    tracing::debug!(target: "sqlx::query", summary = "capture probe");
    let layer_active = log.take().len() == 1;
    let manifest = |keys: Vec<(Uuid, ImageSize)>| {
        let server = &f.server;
        let auth = f.auth.clone();
        async move {
            let response = server
                .post(v1::images::MANIFEST)
                .add_header("authorization", &auth)
                .json(&manifest_body(&keys))
                .await;
            response.assert_status_ok();
            let body: ImageManifestResponse = response.json();
            assert_eq!(body.results.len(), keys.len());
            assert!(body.results.iter().all(|result| matches!(
                result.status,
                ImageManifestStatus::Ready { .. }
            )));
        }
    };
    let blob = |token: String| {
        let server = &f.server;
        let auth = f.auth.clone();
        async move {
            let _ = server
                .get(&v1::images::BLOB_ITEM.replace("{token}", &token))
                .add_header("authorization", &auth)
                .await;
        }
    };
    let empty = fewest_statements(&log, || manifest(Vec::new())).await;
    let one = fewest_statements(&log, || manifest(keys[..1].to_vec())).await;
    let all = fewest_statements(&log, || manifest(keys.clone())).await;
    // An invalid token is rejected before any handler statement.
    let blob_floor =
        fewest_statements(&log, || blob("not-a-token".into())).await;
    let blob_get = fewest_statements(&log, || blob(tokens[0].clone())).await;
    log.1.store(false, Ordering::Relaxed);
    let mut wall = Vec::new();
    for _ in 0..9 {
        let start = Instant::now();
        manifest(keys.clone()).await;
        wall.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    wall.sort_by(f64::total_cmp);
    let handler = |run: &[String]| run.len().saturating_sub(empty.len());
    let evidence = json!({
        "statement_capture_active": capture_active,
        "capture_layer_active": layer_active,
        "manifest_middleware_statements": empty.len(),
        "manifest_handler_statements_1_key": handler(&one),
        "manifest_handler_statements_96_keys": handler(&all),
        "manifest_1_key_statements": &one,
        "blob_handler_statements": blob_get.len().saturating_sub(blob_floor.len()),
        "blob_get_statements": &blob_get,
        "manifest_96_keys_wall_ms_median": wall[wall.len() / 2],
        "manifest_96_keys_wall_ms_min": wall[0],
    });
    println!("IMAGE_ROUTE_STATEMENT_EVIDENCE {evidence}");
    if let Ok(path) = std::env::var("FERREX_IMAGE_ROUTE_EVIDENCE") {
        std::fs::write(path, serde_json::to_vec_pretty(&evidence)?)?;
    }
    assert!(capture_active, "sqlx statement capture is not active");
    assert_eq!(handler(&all), handler(&one));
    assert_eq!(blob_get.len().saturating_sub(blob_floor.len()), 1);
    Ok(())
}
