use axum::Extension;
use axum::{
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response, Sse},
};
use base64::{
    Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD,
};
use ferrex_core::database::{
    repositories::artwork::PostgresArtworkRepository,
    repository_ports::content_access::BlobAuthorization,
};
use ferrex_core::domain::content_access::AuthorizedCorpus;
use ferrex_core::{
    api::{
        routes::v1,
        types::{
            ImageManifestItem, ImageManifestRequest, ImageManifestResponse,
            ImageManifestResult, ImageManifestStatus,
        },
    },
    infra::{cache::ImageFileStore, image_service::CachePolicy},
};
use ferrex_flatbuffers::{
    FLATBUFFERS_MIME, conversions::image as fb_image,
    fb::common::ImageCategory as FbImageCategory,
};
use ferrex_model::events::ImageSseEventType;
use ferrex_model::{ImageSize, image::BackdropSize};
use httpdate::{fmt_http_date, parse_http_date};
use rkyv::util::AlignedVec;
use rkyv::{from_bytes, rancor::Error as RkyvError, to_bytes};
use serde::Deserialize;
use std::{convert::Infallible, time::Duration};
use tokio_stream::{StreamExt, wrappers::BroadcastStream};

use tracing::{error, warn};
use uuid::Uuid;

use crate::{
    handlers::media::image_validation::validate_magic_bytes,
    infra::{
        app_state::AppState,
        content_negotiation::{
            AcceptedFormat, RKYV_OCTET_STREAM_MIME, RequestBodyFormat,
            WireFormat,
        },
    },
};

const BLOB_CACHE_CONTROL: &str = "private, no-store";
/// Read size for streamed image blobs (`ReaderStream` defaults to 4 KiB).
const IMAGE_BLOB_STREAM_CHUNK: usize = 64 * 1024;
/// Concurrent read-only cache probes per manifest request.
const MANIFEST_PROBE_CONCURRENCY: usize = 8;

/// POST /api/v1/images/manifest - Batch image readiness lookup.
pub async fn post_image_manifest_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    AcceptedFormat(response_format): AcceptedFormat,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    let request = match parse_image_manifest_request(&headers, body) {
        Ok(request) => request,
        Err(status) => return status.into_response(),
    };

    // Validate every association before looking at cache state. A guessed IID
    // has the same missing response as nonexistent/unauthorized content.
    let response =
        build_image_manifest_response(&state, &corpus, request).await;

    match response_format {
        WireFormat::FlatBuffers => {
            let entries = response
                .results
                .iter()
                .map(|result| fb_image::ImageManifestEntry {
                    iid: result.iid,
                    category: image_size_to_category(result.imz),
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
            let bytes = fb_image::serialize_image_manifest_response(&entries);
            (
                [(header::CONTENT_TYPE, FLATBUFFERS_MIME)],
                Bytes::from(bytes),
            )
                .into_response()
        }
        WireFormat::RkyvOctetStream => {
            let bytes = match to_bytes::<RkyvError>(&response) {
                Ok(bytes) => bytes,
                Err(err) => {
                    error!("image manifest encode failed: {err}");
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
            };

            (
                [(header::CONTENT_TYPE, RKYV_OCTET_STREAM_MIME)],
                Bytes::from(bytes.into_vec()),
            )
                .into_response()
        }
        WireFormat::Json => axum::Json(response).into_response(),
    }
}

fn parse_image_manifest_request(
    headers: &HeaderMap,
    body: Bytes,
) -> Result<ImageManifestRequest, StatusCode> {
    match RequestBodyFormat::from_headers(headers) {
        RequestBodyFormat::RkyvOctetStream => {
            // rkyv expects aligned bytes; axum's `Bytes` is not guaranteed to be aligned,
            // which can cause intermittent decode failures under load.
            let mut aligned: AlignedVec = AlignedVec::with_capacity(body.len());
            aligned.extend_from_slice(&body);

            from_bytes::<ImageManifestRequest, RkyvError>(&aligned).map_err(
                |err| {
                    warn!(
                        "image manifest rkyv decode failed: {err} (bytes={})",
                        body.len()
                    );
                    StatusCode::BAD_REQUEST
                },
            )
        }
        RequestBodyFormat::FlatBuffers => {
            let queries = fb_image::parse_image_manifest_request(&body)
                .map_err(|err| {
                    warn!(
                        "image manifest FlatBuffers decode failed: {err} (bytes={})",
                        body.len()
                    );
                    StatusCode::BAD_REQUEST
                })?;
            let mut requests = Vec::with_capacity(queries.len());
            for query in queries {
                let imz = image_category_to_size(query.category)
                    .ok_or(StatusCode::BAD_REQUEST)?;
                requests.push(ImageManifestItem {
                    iid: query.iid,
                    imz,
                });
            }
            Ok(ImageManifestRequest { requests })
        }
        RequestBodyFormat::Json => {
            serde_json::from_slice(&body).map_err(|err| {
                warn!(
                    "image manifest JSON decode failed: {err} (bytes={})",
                    body.len()
                );
                StatusCode::BAD_REQUEST
            })
        }
        RequestBodyFormat::Unsupported(content_type) => {
            warn!("unsupported image manifest content type: {content_type}");
            Err(StatusCode::BAD_REQUEST)
        }
    }
}

fn image_category_to_size(category: FbImageCategory) -> Option<ImageSize> {
    if category == FbImageCategory::Poster {
        Some(ImageSize::poster())
    } else if category == FbImageCategory::Backdrop {
        Some(ImageSize::backdrop())
    } else if category == FbImageCategory::Profile {
        Some(ImageSize::profile())
    } else if category == FbImageCategory::Episode {
        Some(ImageSize::thumbnail())
    } else {
        None
    }
}

fn image_size_to_category(size: ImageSize) -> FbImageCategory {
    match size {
        ImageSize::Poster(_) => FbImageCategory::Poster,
        ImageSize::Backdrop(_) => FbImageCategory::Backdrop,
        ImageSize::Profile(_) => FbImageCategory::Profile,
        ImageSize::Thumbnail(_) => FbImageCategory::Episode,
    }
}

/// Equivalent to resolving every item on its own with
/// [`image_manifest_status`], in request order, but with one authority
/// statement and one artwork lookup per request instead of per item.
///
/// Both lookups are keyed by iid alone, so duplicate items and one iid at
/// several sizes resolve exactly as their single-item requests do. The only
/// (stricter) difference is that every item is judged against the same
/// authority snapshot. Cache probes are read-only and run concurrently;
/// fills are enqueued afterwards, sequentially and in request order, so the
/// fill queue order and its drop-on-full behaviour are unchanged.
async fn build_image_manifest_response(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    request: ImageManifestRequest,
) -> ImageManifestResponse {
    let requests = request.requests;
    let mut iids: Vec<Uuid> = requests.iter().map(|item| item.iid).collect();
    iids.sort_unstable();
    iids.dedup();
    // An authority error denies every item, as a per-item error did.
    let authorized = state
        .unit_of_work()
        .content_access
        .ensure_images_access(corpus, &iids)
        .await
        .unwrap_or_default();
    iids.retain(|iid| authorized.contains(iid));
    // Only authorized iids: staging alone grants no delivery.
    let artwork =
        PostgresArtworkRepository::new(state.postgres().pool().clone())
            .manifest_many(&iids)
            .await;

    let mut statuses = Vec::with_capacity(requests.len());
    let mut probes = Vec::new();
    for (index, item) in requests.iter().enumerate() {
        let status = if !authorized.contains(&item.iid) {
            Some(ImageManifestStatus::Missing {
                reason: "Image not found".to_string(),
            })
        } else {
            match &artwork {
                Ok(artwork) => match artwork.get(&item.iid) {
                    Some((token, byte_len)) => {
                        Some(ImageManifestStatus::Ready {
                            token: token.clone(),
                            byte_len: *byte_len,
                        })
                    }
                    None => {
                        probes.push(index);
                        None
                    }
                },
                Err(_) => Some(ImageManifestStatus::Missing {
                    reason: "Image lookup failed".into(),
                }),
            }
        };
        statuses.push(status);
    }

    // `buffered` yields in input order, so probe results stay request-ordered.
    // The futures are built eagerly so the stream holds no borrowing closure
    // (which would not satisfy the handler's higher-ranked `Send` bound).
    let probe_futures: Vec<_> = probes
        .iter()
        .map(|&index| {
            let item = &requests[index];
            probe_cached_image(state, item.iid, item.imz)
        })
        .collect();
    let probed: Vec<CacheProbe> =
        futures::StreamExt::collect(futures::StreamExt::buffered(
            futures::stream::iter(probe_futures),
            MANIFEST_PROBE_CONCURRENCY,
        ))
        .await;
    for (&index, probe) in probes.iter().zip(probed) {
        let item = &requests[index];
        if probe.needs_fill {
            state.image_service().enqueue_cache(
                item.iid,
                item.imz,
                CachePolicy::Ensure,
            );
        }
        statuses[index] = Some(probe.status);
    }

    let results = requests
        .into_iter()
        .zip(statuses)
        .map(|(item, status)| ImageManifestResult {
            iid: item.iid,
            imz: item.imz,
            status: status.expect("every manifest item is resolved or probed"),
        })
        .collect();
    ImageManifestResponse { results }
}

/// Single-item manifest status for an already authorized iid.
async fn image_manifest_status(
    state: &AppState,
    iid: Uuid,
    imz: ImageSize,
) -> ImageManifestStatus {
    match PostgresArtworkRepository::new(state.postgres().pool().clone())
        .manifest(iid)
        .await
    {
        Ok(Some((token, byte_len))) => {
            return ImageManifestStatus::Ready { token, byte_len };
        }
        Ok(None) => {}
        Err(_) => {
            return ImageManifestStatus::Missing {
                reason: "Image lookup failed".into(),
            };
        }
    }
    let probe = probe_cached_image(state, iid, imz).await;
    if probe.needs_fill {
        state
            .image_service()
            .enqueue_cache(iid, imz, CachePolicy::Ensure);
    }
    probe.status
}

/// Cache readiness of an authorized catalog image without side effects; the
/// caller enqueues a fill when `needs_fill` is set.
struct CacheProbe {
    status: ImageManifestStatus,
    needs_fill: bool,
}

async fn probe_cached_image(
    state: &AppState,
    iid: Uuid,
    imz: ImageSize,
) -> CacheProbe {
    #[cfg(feature = "demo")]
    {
        if matches!(
            imz.image_variant(),
            ferrex_model::image::ImageVariant::Thumbnail
        ) {
            return CacheProbe {
                status: ImageManifestStatus::Missing {
                    reason: "thumbnail images are not available in demo mode"
                        .to_string(),
                },
                needs_fill: false,
            };
        }
    }
    let pending = || CacheProbe {
        status: ImageManifestStatus::Pending {
            retry_after_ms: 1_000,
        },
        needs_fill: true,
    };

    let meta = match state
        .image_service()
        .read_cached_meta_by_key(iid, imz)
        .await
    {
        Ok(meta) => meta,
        Err(err) => {
            error!(
                "image manifest meta lookup failed: iid={}, imz={:?}, err={}",
                iid, imz, err
            );
            return pending();
        }
    };

    let Some(meta) = meta else {
        return pending();
    };

    let token =
        ImageFileStore::token_from_integrity(&meta.integrity.to_string());
    let blob_exists = match state.image_service().image_blob_path(&token) {
        Ok(path) => tokio::fs::try_exists(path).await.unwrap_or(false),
        Err(_) => false,
    };

    if blob_exists {
        return CacheProbe {
            status: ImageManifestStatus::Ready {
                token,
                byte_len: meta.byte_len as u64,
            },
            needs_fill: false,
        };
    }

    // Cached in `cacache`, but not yet materialized for the immutable blob path.
    pending()
}

/// The shape of the place that a picture is for.
#[derive(Debug, Default, Deserialize)]
pub struct Shape {
    /// A wide picture for a large place, not a poster.
    #[serde(default)]
    wide: bool,
}

/// GET /api/v1/images/iid/{iid} - Image-instance compatibility redirect.
pub async fn get_image_iid_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(iid): Path<Uuid>,
    Query(shape): Query<Shape>,
) -> Response {
    match state
        .unit_of_work()
        .content_access
        .ensure_image_access(&corpus, iid)
        .await
    {
        Ok(true) => {}
        Ok(false) => return StatusCode::NOT_FOUND.into_response(),
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
    let size = if shape.wide {
        ImageSize::Backdrop(BackdropSize::W1280)
    } else {
        ImageSize::poster()
    };
    match image_manifest_status(&state, iid, size).await {
        ImageManifestStatus::Ready { token, .. } => Response::builder()
            .status(StatusCode::TEMPORARY_REDIRECT)
            .header(
                header::LOCATION,
                v1::images::BLOB_ITEM.replace("{token}", &token),
            )
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::empty())
            .unwrap(),
        ImageManifestStatus::Pending { retry_after_ms } => Response::builder()
            .status(StatusCode::ACCEPTED)
            .header(header::RETRY_AFTER, "1")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(
                serde_json::json!({
                    "status": "pending",
                    "retry_after_ms": retry_after_ms,
                })
                .to_string(),
            ))
            .unwrap(),
        ImageManifestStatus::Missing { .. } => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(
                serde_json::json!({ "status": "missing" }).to_string(),
            ))
            .unwrap(),
    }
}

/// GET /api/v1/images/blob/{token} - Content-addressed immutable image blob.
pub async fn get_image_blob_handler(
    headers: HeaderMap,
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(token): Path<String>,
) -> impl IntoResponse {
    if !ImageFileStore::is_valid_token(&token) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    // One authority statement decides denial, custom artwork or catalog file.
    match state
        .unit_of_work()
        .content_access
        .authorize_blob(&corpus, &token)
        .await
    {
        Ok(BlobAuthorization::Catalog) => {}
        Ok(BlobAuthorization::Artwork(bytes)) => {
            return (
                [
                    (header::CONTENT_TYPE, "image/jpeg"),
                    (header::CACHE_CONTROL, BLOB_CACHE_CONTROL),
                ],
                bytes,
            )
                .into_response();
        }
        Ok(BlobAuthorization::Denied) => {
            return StatusCode::NOT_FOUND.into_response();
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
    let etag = format!("\"{token}\"");

    if let Some(if_none_match) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        && if_none_match.split(',').any(|t| t.trim() == etag)
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, BLOB_CACHE_CONTROL)
            .body(Body::empty())
            .unwrap();
    }

    let path = match state.image_service().image_blob_path(&token) {
        Ok(path) => path,
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };

    // One handle supplies the metadata, the sniffed head and the body, so all
    // three describe the same file.
    let mut file = match tokio::fs::File::open(&path).await {
        Ok(file) => file,
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };
    let meta = match file.metadata().await {
        Ok(m) => m,
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };

    let modified = meta.modified().unwrap_or(std::time::SystemTime::now());
    let last_modified = fmt_http_date(modified);

    if let Some(if_modified_since) = headers
        .get(header::IF_MODIFIED_SINCE)
        .and_then(|v| v.to_str().ok())
        && let Ok(since_time) = parse_http_date(if_modified_since)
        && modified <= since_time
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::LAST_MODIFIED, last_modified)
            .header(header::CACHE_CONTROL, BLOB_CACHE_CONTROL)
            .body(Body::empty())
            .unwrap();
    }

    // Sniff content type via magic bytes (small read), then rewind and stream
    // the same handle.
    let content_type = {
        use tokio::io::AsyncReadExt;
        let mut head = [0u8; 16];
        let n = file.read(&mut head).await.unwrap_or(0);
        validate_magic_bytes(&head[..n]).unwrap_or("application/octet-stream")
    };
    // A failed rewind is treated like the reopen failure it replaces.
    if tokio::io::AsyncSeekExt::rewind(&mut file).await.is_err() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let body = crate::infra::lifecycle::stream_body_with_capacity(
        file,
        state.context().shutdown_token(),
        IMAGE_BLOB_STREAM_CHUNK,
    );

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, meta.len().to_string())
        .header(header::ETAG, etag)
        .header(header::LAST_MODIFIED, last_modified)
        .header(header::CACHE_CONTROL, BLOB_CACHE_CONTROL)
        .body(body)
        .unwrap()
}

/// GET /api/v1/images/events - SSE stream for image readiness notifications.
pub async fn image_events_sse_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
) -> Sse<
    impl tokio_stream::Stream<Item = Result<axum::response::sse::Event, Infallible>>,
> {
    use axum::response::sse::{Event, KeepAlive};

    let receiver = state.image_service().subscribe_image_events();
    let shutdown = state.context().shutdown_token();

    let stream = async_stream::stream! {
        let mut live = BroadcastStream::new(receiver);
        while let Some(item) = live.next().await {
            match item {
                Ok(evt) => {
                    // Refresh on every event so long-lived streams cannot retain
                    // a grant after an administrator revokes it.
                    let Ok(current) = state.unit_of_work().content_access.resolve_corpus(corpus.account_id()).await else { break; };
                    if !state.unit_of_work().content_access.ensure_image_access(&current, evt.iid).await.unwrap_or(false) { continue; }
                    let Ok(bytes) = to_bytes::<RkyvError>(&evt) else {
                        continue;
                    };
                    let data = BASE64_STANDARD.encode(bytes.as_slice());
                    yield Ok::<Event, Infallible>(
                        Event::default()
                            .event(ImageSseEventType::Ready.event_name())
                            .data(data),
                    );
                }
                Err(err) => {
                    warn!("image SSE broadcast error: {err}");
                }
            }
        }
    };

    let stream =
        futures::StreamExt::take_until(stream, shutdown.cancelled_owned());
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    )
}
