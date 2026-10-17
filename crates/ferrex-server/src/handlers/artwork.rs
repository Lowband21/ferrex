//! Staged artwork authoring. Decoding finishes before any attachment transaction.
use crate::infra::{app_state::AppState, errors::AppError};
use axum::{
    Extension, Json,
    body::Bytes,
    extract::{Path, State},
};
use ferrex_core::{
    api::{ApiResponse, types::artwork::*},
    database::repositories::artwork::PostgresArtworkRepository,
    domain::content_access::AuthorizedCorpus,
};
use image::{ImageDecoder, ImageFormat, ImageReader, Limits};
use sha2::{Digest, Sha256};
use std::io::Cursor;
use uuid::Uuid;

type PrivateJson<T> = (
    [(axum::http::HeaderName, &'static str); 1],
    Json<ApiResponse<T>>,
);
fn private_json<T>(value: T) -> PrivateJson<T> {
    (
        [(axum::http::header::CACHE_CONTROL, "private, no-store")],
        Json(ApiResponse::success(value)),
    )
}

fn repository(state: &AppState) -> PostgresArtworkRepository {
    PostgresArtworkRepository::new(state.postgres().pool().clone())
}
pub async fn get(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path((kind, id)): Path<(ArtworkEntity, Uuid)>,
) -> Result<PrivateJson<ArtworkPresentation>, AppError> {
    Ok(private_json(
        repository(&state)
            .get(corpus.account_id(), kind, id)
            .await?,
    ))
}
pub async fn put(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path((kind, id)): Path<(ArtworkEntity, Uuid)>,
    Json(request): Json<UpdateArtworkRequest>,
) -> Result<PrivateJson<ArtworkPresentation>, AppError> {
    let result = repository(&state)
        .update(corpus.account_id(), kind, id, request)
        .await?;
    for variant in [&result.poster, &result.backdrop, &result.thumbnail]
        .into_iter()
        .flatten()
        .filter(|v| v.origin == ArtworkOrigin::Uploaded)
    {
        if let Ok(Some((token, _))) =
            repository(&state).manifest(variant.iid).await
        {
            state
                .image_service()
                .announce_entity_artwork(variant.iid, token);
        }
    }
    Ok(private_json(result))
}
pub async fn upload(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> Result<PrivateJson<ArtworkUpload>, AppError> {
    if body.is_empty() || body.len() > ARTWORK_MAX_UPLOAD_BYTES {
        return Err(AppError::bad_request("artwork_upload_size"));
    }
    // Bound simultaneous allocations; no decoder ever runs on the async executor.
    static DECODERS: tokio::sync::Semaphore =
        tokio::sync::Semaphore::const_new(2);
    let permit = DECODERS
        .try_acquire()
        .map_err(|_| AppError::rate_limited("artwork_processing_busy"))?;
    let input_hash = format!("{:x}", Sha256::digest(&body));
    let (jpeg, width, height) = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        decode(&body)
    })
    .await
    .map_err(|_| AppError::internal("artwork_processing_failed"))??;
    let token = format!("{:x}", Sha256::digest(&jpeg));
    let result = repository(&state)
        .stage(
            corpus.account_id(),
            id,
            &input_hash,
            &token,
            jpeg,
            width,
            height,
        )
        .await?;
    Ok(private_json(result))
}
pub async fn cancel(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
) -> Result<PrivateJson<()>, AppError> {
    repository(&state).cancel(corpus.account_id(), id).await?;
    Ok(private_json(()))
}
fn decode(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), AppError> {
    let format = image::guess_format(bytes)
        .map_err(|_| AppError::bad_request("artwork_invalid_image"))?;
    if !matches!(
        format,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
    ) {
        return Err(AppError::bad_request("artwork_unsupported_image"));
    }
    let dimensions = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|_| AppError::bad_request("artwork_invalid_image"))?;
    if dimensions.0 == 0
        || dimensions.1 == 0
        || dimensions.0 > 8192
        || dimensions.1 > 8192
        || u64::from(dimensions.0) * u64::from(dimensions.1) > 20_000_000
    {
        return Err(AppError::bad_request("artwork_image_dimensions"));
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(160 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .map_err(|_| AppError::bad_request("artwork_invalid_image"))?;
    let orientation = decoder
        .orientation()
        .map_err(|_| AppError::bad_request("artwork_invalid_image"))?;
    let mut decoded = image::DynamicImage::from_decoder(decoder)
        .map_err(|_| AppError::bad_request("artwork_invalid_image"))?;
    decoded.apply_orientation(orientation);
    let normalized = if decoded.width() > 2048 || decoded.height() > 2048 {
        decoded.thumbnail(2048, 2048)
    } else {
        decoded
    }
    .to_rgb8();
    let (width, height) = normalized.dimensions();
    let mut output = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, 88)
        .encode_image(&normalized)
        .map_err(|_| AppError::internal("artwork_processing_failed"))?;
    if output.len() > ARTWORK_MAX_UPLOAD_BYTES {
        return Err(AppError::bad_request("artwork_processed_size"));
    }
    Ok((output, width, height))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decode_rejects_malformed_and_normalizes_uploaded_bytes() {
        assert!(decode(b"not an image").is_err());
        let image =
            image::RgbImage::from_pixel(2400, 60, image::Rgb([20, 80, 140]));
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, ImageFormat::Png).unwrap();
        let (jpeg, width, height) = decode(png.get_ref()).unwrap();
        assert_eq!(width, 2048);
        assert!(height > 0 && height < 60);
        assert_eq!(image::guess_format(&jpeg).unwrap(), ImageFormat::Jpeg);
        assert_eq!(image::load_from_memory(&jpeg).unwrap().width(), width);
    }
    #[test]
    fn decode_rejects_decompression_bomb_dimensions_before_decode() {
        let image = image::RgbImage::new(8193, 1);
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, ImageFormat::Png).unwrap();
        assert_eq!(
            decode(png.get_ref()).unwrap_err().message,
            "artwork_image_dimensions"
        );
    }

    #[test]
    fn decode_applies_orientation_and_strips_exif() {
        let source =
            image::RgbImage::from_pixel(12, 24, image::Rgb([20, 80, 140]));
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode_image(&source)
            .unwrap();
        // APP1 EXIF with a little-endian TIFF Orientation=6 (90 degrees CW).
        let exif = b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let mut oriented = jpeg[..2].to_vec();
        oriented.extend_from_slice(&[0xff, 0xe1]);
        oriented.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        oriented.extend_from_slice(exif);
        oriented.extend_from_slice(&jpeg[2..]);
        let (normalized, width, height) = decode(&oriented).unwrap();
        assert_eq!((width, height), (24, 12));
        let mut decoder = ImageReader::with_format(
            Cursor::new(normalized),
            ImageFormat::Jpeg,
        )
        .into_decoder()
        .unwrap();
        assert!(decoder.exif_metadata().unwrap().is_none());
    }
}

/// Start once with the server router; no live-server schema operations.
pub fn start_cleanup(state: &AppState) {
    let repo = repository(state);
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn(async move {
            let mut interval =
                tokio::time::interval(std::time::Duration::from_secs(3600));
            interval.set_missed_tick_behavior(
                tokio::time::MissedTickBehavior::Skip,
            );
            loop {
                interval.tick().await;
                if let Err(error) = repo.maintenance().await {
                    tracing::warn!(%error,"artwork cleanup failed");
                }
            }
        });
    }
}
