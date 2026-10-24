//! Route-scoped gzip for large structured API bodies.
//!
//! Only JSON and FlatBuffers responses of at least [`MIN_COMPRESSED_BYTES`]
//! are compressed, and only for clients that send `Accept-Encoding: gzip`.
//! The layer is attached to the protected and libraries route groups only;
//! stream PLAY, image routes (including the manifest, kept identity for
//! BREACH hygiene) and public auth routes never see it. Responses that are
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
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .is_some_and(|mime| {
            mime.eq_ignore_ascii_case("application/json")
                || mime.eq_ignore_ascii_case(FLATBUFFERS_MIME)
        })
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
