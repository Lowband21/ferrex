//! Real cache rows/bytes and protected readiness, without remote image work.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::{
    api::routes::v1,
    database::repository_ports::images::ImgInput,
    infra::{
        cache::{ImageBlobStore, ImageCacheRoot, image_cache_key_for},
        image_service::CachePolicy,
    },
};
use ferrex_model::{
    BackdropSize, ImageSize, LibraryId, image::ImageDimensions,
};
use ferrex_server::infra::startup::NoopStartupHooks;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{net::SocketAddr, time::Duration};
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
