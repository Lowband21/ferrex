//! Route-scoped gzip for large structured API bodies.
//!
//! Only JSON and FlatBuffers responses of at least [`MIN_COMPRESSED_BYTES`]
//! are compressed, and only for clients that send `Accept-Encoding: gzip`.
//! The layer is attached to the protected and libraries route groups only;
//! image routes (including the manifest, kept identity for BREACH hygiene)
//! and public auth routes never see it. Stream PLAY has a layer of its own,
//! which compresses the playlists of converted streams. Responses that are
//! not compressed keep their body, `Content-Length` and `Accept-Ranges`.
//! Intended header delta: identity replies that pass the predicate (allowed
//! type, above the threshold) still carry `Vary: accept-encoding`, because
//! tower-http adds it whenever the response is compressible, regardless of
//! the encoding negotiated for this request. Caches need it; bodies are
//! unchanged.
use axum::http::{HeaderMap, StatusCode, Version, header};
use ferrex_flatbuffers::FLATBUFFERS_MIME;
use tower_http::compression::{
    CompressionLayer, CompressionLevel,
    predicate::{Predicate, SizeAbove},
};

/// Below this, gzip framing and CPU cost outweigh the saved bytes.
pub const MIN_COMPRESSED_BYTES: u16 = 1024;

/// Compress only the structured content types the API produces in bulk.
/// Media, images, rkyv octet-streams and SSE are excluded by omission.
fn is_compressible_content_type(
    _: StatusCode,
    _: Version,
    headers: &HeaderMap,
    _: &axum::http::Extensions,
) -> bool {
    has_type(headers, "application/json") || has_type(headers, FLATBUFFERS_MIME)
}

/// What the playlists of converted streams are sent as.
pub const PLAYLIST_TYPE: &str = "application/vnd.apple.mpegurl";

fn is_playlist(
    _: StatusCode,
    _: Version,
    headers: &HeaderMap,
    _: &axum::http::Extensions,
) -> bool {
    has_type(headers, PLAYLIST_TYPE)
}

fn has_type(headers: &HeaderMap, wanted: &str) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case(wanted))
}

/// gzip for playlists only. One lists every piece of a film, which takes a
/// slow connection a second or more, and a tenth of that compressed.
pub fn playlist_compression_layer()
-> CompressionLayer<impl Predicate + Send + Sync + 'static> {
    CompressionLayer::new()
        .quality(CompressionLevel::Fastest)
        .compress_when(
            SizeAbove::new(MIN_COMPRESSED_BYTES)
                .and(is_playlist as ContentTypeFilter),
        )
}

type ContentTypeFilter =
    fn(StatusCode, Version, &HeaderMap, &axum::http::Extensions) -> bool;

/// gzip at the fastest level for the shared allowlist: these bodies are built
/// per request, so encode latency matters more than the last few percent of
/// ratio. Bodies of unknown length (streamed JSON) count as large.
pub fn api_compression_layer()
-> CompressionLayer<impl Predicate + Send + Sync + 'static> {
    CompressionLayer::new()
        .quality(CompressionLevel::Fastest)
        .compress_when(
            SizeAbove::new(MIN_COMPRESSED_BYTES)
                .and(is_compressible_content_type as ContentTypeFilter),
        )
}
