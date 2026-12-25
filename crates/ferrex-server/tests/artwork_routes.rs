//! Exercise artwork through the mounted API and ordinary image delivery.
use anyhow::Result;
use axum::http::StatusCode;
use axum_test::TestServer;
use ferrex_core::api::types::{
    ImageManifestItem, ImageManifestRequest, ImageManifestResponse,
    ImageManifestStatus,
};
use ferrex_model::ImageSize;
use ferrex_server::infra::startup::NoopStartupHooks;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{io::Cursor, net::SocketAddr};
use uuid::Uuid;
mod common;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn upload_attachment_and_reset_enforce_http_image_authority(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool, &NoopStartupHooks).await?;
    let (router, state, _tempdir) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, owner_token) =
        common::create_test_account(&server, &state, "cover_owner").await?;
    let (other, other_token) =
        common::create_test_account(&server, &state, "cover_other").await?;
    let auth = format!("Bearer {owner_token}");
    let other_auth = format!("Bearer {other_token}");
    let collection = Uuid::now_v7();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,visibility) VALUES($1,$2,'HTTP artwork','user',$3,'private')")
        .bind(collection).bind(format!("http-art:{collection}")).bind(owner).execute(state.postgres().pool()).await?;
    let entity = format!("/api/v1/artwork/collection/{collection}");
    let upload = format!("/api/v1/artwork/uploads/{}", Uuid::now_v7());
    server
        .get(&entity)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .get(&entity)
        .add_header("Authorization", &other_auth)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .post(&upload)
        .add_header("Authorization", &auth)
        .bytes(vec![0; 8 * 1024 * 1024 + 1].into())
        .await
        .assert_status(StatusCode::PAYLOAD_TOO_LARGE);
    let mut png = Cursor::new(Vec::new());
    image::RgbImage::from_pixel(24, 36, image::Rgb([28, 82, 85]))
        .write_to(&mut png, image::ImageFormat::Png)?;
    let staged = server
        .post(&upload)
        .add_header("Authorization", &auth)
        .bytes(png.into_inner().into())
        .await;
    staged.assert_status_ok();
    staged.assert_header("cache-control", "private, no-store");
    let staged: Value = staged.json();
    let iid = Uuid::parse_str(staged["data"]["iid"].as_str().unwrap())?;
    let manifest_request = ImageManifestRequest {
        requests: vec![ImageManifestItem {
            iid,
            imz: ImageSize::poster(),
        }],
    };
    let before: ImageManifestResponse = server
        .post("/api/v1/images/manifest")
        .add_header("Authorization", &auth)
        .json(&manifest_request)
        .await
        .json();
    assert!(matches!(
        before.results[0].status,
        ImageManifestStatus::Missing { .. }
    ));
    let command = json!({"command_id":Uuid::now_v7(),"expected_revision":0,"poster":{"source":{"kind":"upload","upload_id":staged["data"]["upload_id"]},"crop":{"x":0,"y":0,"width":10000,"height":10000}},"backdrop":null,"thumbnail":null});
    let attached = server
        .put(&entity)
        .add_header("Authorization", &auth)
        .json(&command)
        .await;
    attached.assert_status_ok();
    let attached: Value = attached.json();
    assert_eq!(attached["data"]["revision"], 1);
    assert_eq!(
        attached["data"]["poster"]["image_source"],
        json!({"kind":"attached_blob"})
    );
    let replay: Value = server
        .put(&entity)
        .add_header("Authorization", &auth)
        .json(&command)
        .await
        .json();
    assert_eq!(replay["data"]["revision"], 1);
    let caps: Value = server
        .get("/api/v1/native-capabilities")
        .add_header("Authorization", &auth)
        .await
        .json();
    assert_eq!(
        caps["data"]["artwork"],
        json!({"version":1,"source_metadata_version":1})
    );
    let cross_slot = json!({"command_id":Uuid::now_v7(),"expected_revision":1,"poster":null,"backdrop":null,
        "thumbnail":{"source":{"kind":"existing","iid":iid},"crop":{"x":1000,"y":2000,"width":5000,"height":6000}}});
    let selected: Value = server
        .put(&entity)
        .add_header("Authorization", &auth)
        .json(&cross_slot)
        .await
        .json();
    let cold: Value = server
        .get(&entity)
        .add_header("Authorization", &auth)
        .await
        .json();
    assert_eq!(selected, cold);
    assert_eq!(
        cold["data"]["thumbnail"]["image_source"],
        json!({"kind":"attached_blob"})
    );
    assert_eq!(
        cold["data"]["thumbnail"]["crop"],
        cross_slot["thumbnail"]["crop"]
    );
    assert!(cold["data"]["poster"].is_null());

    server
        .delete(&upload)
        .add_header("Authorization", &auth)
        .await
        .assert_status(StatusCode::CONFLICT);
    let manifest: ImageManifestResponse = server
        .post("/api/v1/images/manifest")
        .add_header("Authorization", &auth)
        .json(&manifest_request)
        .await
        .json();
    let ImageManifestStatus::Ready { token, .. } = &manifest.results[0].status
    else {
        panic!("attached image not ready")
    };
    let blob = format!("/api/v1/images/blob/{token}");
    server
        .get(&blob)
        .add_header("Authorization", &other_auth)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let bytes = server.get(&blob).add_header("Authorization", &auth).await;
    bytes.assert_status_ok();
    bytes.assert_header("cache-control", "private, no-store");
    assert_eq!(image::load_from_memory(bytes.as_bytes())?.width(), 24);
    bytes.assert_header("content-type", "image/jpeg");
    // Custom artwork is answered before any catalog validator handling.
    let validated = server
        .get(&blob)
        .add_header("Authorization", &auth)
        .add_header("if-none-match", format!("\"{token}\""))
        .await;
    validated.assert_status_ok();
    validated.assert_header("content-type", "image/jpeg");
    validated.assert_header("cache-control", "private, no-store");
    assert_eq!(validated.as_bytes(), bytes.as_bytes());
    // Somebody the collection is shared with can read its cover without acquiring
    // permission to any underlying catalog media; reset immediately revokes it.
    sqlx::query(
        "UPDATE collection_definitions SET visibility='shared' WHERE id=$1",
    )
    .bind(collection)
    .execute(state.postgres().pool())
    .await?;
    sqlx::query(
        "INSERT INTO collection_recipients(collection_id,user_id) VALUES($1,$2)",
    )
    .bind(collection)
    .bind(other)
    .execute(state.postgres().pool())
    .await?;
    server
        .get(&blob)
        .add_header("Authorization", &other_auth)
        .await
        .assert_status_ok();
    server.put(&entity).add_header("Authorization",&auth).json(&json!({"command_id":Uuid::now_v7(),"expected_revision":2,"poster":null,"backdrop":null,"thumbnail":null})).await.assert_status_ok();
    server
        .get(&blob)
        .add_header("Authorization", &auth)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .get(&blob)
        .add_header("Authorization", &other_auth)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    Ok(())
}
