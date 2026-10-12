use axum::Extension;
use ferrex_core::domain::content_access::AuthorizedCorpus;

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Json, Response},
};
use ferrex_core::{
    api::types::{
        ApiResponse, SeriesBundleFetchRequest, SeriesBundleSyncRequest,
        SeriesBundleSyncResponse, SeriesBundleVersionManifestEntry,
    },
    types::{LibraryId, SeriesID},
};
use ferrex_flatbuffers::{
    FLATBUFFERS_MIME, conversions::batch_sync as fb_batch_sync,
};
use tracing::{info, warn};
use uuid::Uuid;

use crate::infra::{
    app_state::AppState,
    cache::SeriesBundleWireFormat,
    content_negotiation::{AcceptedFormat, RKYV_OCTET_STREAM_MIME, WireFormat},
    demo_mode,
    fb_request_parsing::parse_json_or_flatbuffers,
};

pub async fn get_series_bundle_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    AcceptedFormat(response_format): AcceptedFormat,
    Path((library_id, series_id)): Path<(Uuid, Uuid)>,
) -> Result<Response, StatusCode> {
    if !corpus.permits_library(LibraryId(library_id)) {
        return Err(StatusCode::NOT_FOUND);
    }

    if demo_mode::is_demo_mode(&state)
        && !demo_mode::is_demo_library(&LibraryId(library_id))
    {
        return Err(StatusCode::NOT_FOUND);
    }

    let format = binary_series_bundle_format(response_format);
    let bytes = state
        .series_bundles_cache
        .get_series_bundle_with_format(
            state.unit_of_work(),
            LibraryId(library_id),
            SeriesID(series_id),
            format,
        )
        .await?;
    Ok(binary_response(format, bytes))
}

pub async fn get_series_bundle_bundle_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    AcceptedFormat(response_format): AcceptedFormat,
    Path(library_id): Path<Uuid>,
) -> Result<Response, StatusCode> {
    if !corpus.permits_library(LibraryId(library_id)) {
        return Err(StatusCode::NOT_FOUND);
    }

    if demo_mode::is_demo_mode(&state)
        && !demo_mode::is_demo_library(&LibraryId(library_id))
    {
        return Err(StatusCode::NOT_FOUND);
    }

    let library_id = LibraryId(library_id);
    let uow = state.unit_of_work();

    info!(
        "Fetching series bundle bundle for library {} as {:?}",
        library_id, response_format
    );

    let format = binary_series_bundle_format(response_format);
    let bytes = state
        .series_bundles_cache
        .get_library_bundle_with_format(uow, library_id, format)
        .await?;
    Ok(binary_response(format, bytes))
}

pub async fn post_series_bundle_sync_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    AcceptedFormat(response_format): AcceptedFormat,
    Path(library_id): Path<Uuid>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, StatusCode> {
    if !corpus.permits_library(LibraryId(library_id)) {
        return Err(StatusCode::NOT_FOUND);
    }

    if demo_mode::is_demo_mode(&state)
        && !demo_mode::is_demo_library(&LibraryId(library_id))
    {
        return Err(StatusCode::NOT_FOUND);
    }

    let request = parse_series_bundle_sync_request(&headers, body)?;

    let library_id = LibraryId(library_id);
    let uow = state.unit_of_work();

    let server_versions =
        state.series_bundles_cache.manifest(uow, library_id).await?;
    let server_ids = server_versions
        .iter()
        .map(|s| s.series_id)
        .collect::<std::collections::HashSet<_>>();

    let mut client_versions = std::collections::HashMap::new();
    for entry in request.bundles {
        client_versions.insert(entry.series_id, entry.version);
    }

    let mut updates = Vec::new();
    for record in server_versions {
        if !server_ids.contains(&record.series_id) {
            continue;
        }

        if client_versions.get(&record.series_id).copied()
            != Some(record.version)
        {
            updates.push(SeriesBundleVersionManifestEntry {
                series_id: record.series_id,
                version: record.version,
            });
        }
    }
    updates.sort_by_key(|e| e.series_id.to_uuid());

    let mut removals = Vec::new();
    for series_id in client_versions.keys() {
        if !server_ids.contains(series_id) {
            removals.push(*series_id);
        }
    }
    removals.sort_by_key(|id| id.to_uuid());

    let response = SeriesBundleSyncResponse {
        library_id,
        updates,
        removals,
    };

    Ok(series_bundle_sync_response(response_format, response))
}

pub async fn post_series_bundle_fetch_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    AcceptedFormat(response_format): AcceptedFormat,
    Path(library_id): Path<Uuid>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, StatusCode> {
    if !corpus.permits_library(LibraryId(library_id)) {
        return Err(StatusCode::NOT_FOUND);
    }

    if demo_mode::is_demo_mode(&state)
        && !demo_mode::is_demo_library(&LibraryId(library_id))
    {
        return Err(StatusCode::NOT_FOUND);
    }

    let request = parse_series_bundle_fetch_request(&headers, body)?;

    let library_id = LibraryId(library_id);
    let uow = state.unit_of_work();

    let mut series_ids = request.series_ids;
    series_ids.sort_by_key(|id| id.to_uuid());
    series_ids.dedup();

    if series_ids.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }

    let format = binary_series_bundle_format(response_format);
    let bytes = state
        .series_bundles_cache
        .get_series_bundle_subset_with_format(
            uow, library_id, series_ids, format,
        )
        .await?;
    Ok(binary_response(format, bytes))
}

fn binary_response(format: SeriesBundleWireFormat, bytes: Bytes) -> Response {
    let mime = match format {
        SeriesBundleWireFormat::Rkyv => RKYV_OCTET_STREAM_MIME,
        SeriesBundleWireFormat::FlatBuffers => FLATBUFFERS_MIME,
    };
    ([(header::CONTENT_TYPE, mime)], bytes).into_response()
}

fn binary_series_bundle_format(format: WireFormat) -> SeriesBundleWireFormat {
    match format {
        WireFormat::FlatBuffers => SeriesBundleWireFormat::FlatBuffers,
        WireFormat::Json | WireFormat::RkyvOctetStream => {
            SeriesBundleWireFormat::Rkyv
        }
    }
}

fn series_bundle_sync_response(
    format: WireFormat,
    response: SeriesBundleSyncResponse,
) -> Response {
    match format {
        WireFormat::FlatBuffers => {
            let stale_series_ids = response
                .updates
                .iter()
                .map(|entry| entry.series_id.to_uuid())
                .collect::<Vec<_>>();
            let deleted_series_ids = response
                .removals
                .iter()
                .map(|id| id.to_uuid())
                .collect::<Vec<_>>();
            let server_versions = response
                .updates
                .iter()
                .map(|entry| fb_batch_sync::SeriesBundleVersion {
                    series_id: entry.series_id.to_uuid(),
                    version: entry.version,
                })
                .collect::<Vec<_>>();
            let bytes = fb_batch_sync::serialize_series_bundle_sync_response(
                &stale_series_ids,
                &deleted_series_ids,
                &server_versions,
            );
            (
                [(header::CONTENT_TYPE, FLATBUFFERS_MIME)],
                Bytes::from(bytes),
            )
                .into_response()
        }
        WireFormat::Json | WireFormat::RkyvOctetStream => {
            Json(ApiResponse::success(response)).into_response()
        }
    }
}

fn parse_series_bundle_sync_request(
    headers: &HeaderMap,
    body: Bytes,
) -> Result<SeriesBundleSyncRequest, StatusCode> {
    parse_json_or_flatbuffers(headers, body, |bytes| {
        fb_batch_sync::parse_series_bundle_sync_request(bytes)
            .map_err(|err| err.to_string())
            .map(|versions| SeriesBundleSyncRequest {
                bundles: versions
                    .into_iter()
                    .map(|entry| SeriesBundleVersionManifestEntry {
                        series_id: SeriesID(entry.series_id),
                        version: entry.version,
                    })
                    .collect(),
            })
    })
    .map_err(|err| {
        warn!("invalid series bundle sync request: {}", err);
        StatusCode::BAD_REQUEST
    })
}

fn parse_series_bundle_fetch_request(
    headers: &HeaderMap,
    body: Bytes,
) -> Result<SeriesBundleFetchRequest, StatusCode> {
    parse_json_or_flatbuffers(headers, body, |bytes| {
        fb_batch_sync::parse_series_bundle_fetch_request(bytes)
            .map_err(|err| err.to_string())
            .map(|series_ids| SeriesBundleFetchRequest {
                series_ids: series_ids.into_iter().map(SeriesID).collect(),
            })
    })
    .map_err(|err| {
        warn!("invalid series bundle fetch request: {}", err);
        StatusCode::BAD_REQUEST
    })
}
