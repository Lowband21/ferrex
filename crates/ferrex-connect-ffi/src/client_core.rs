//! UniFFI declarations of ferrex-client-core's projections.
//!
//! client-core has no UniFFI dependency. Each `#[uniffi::remote]` item below
//! restates one of its types field for field (the compiler rejects a
//! mismatch), so the types cross as they are, in this crate's namespace:
//! `FerrexConnectFfi` in Swift and `com.ferrex.connectivity` in Kotlin.
use ferrex_client_core::{
    ResponseError,
    catalog_index::{
        CatalogIndex, CatalogIndexCount, CatalogIndexItem, CatalogIndexStamp,
        CatalogIndexSummary, CatalogIndexWindow, CatalogMediaKind,
    },
};

/// Why a response cannot be used. It never carries the server's message or
/// body. `code` is the server's reason token when it sent one (its
/// `error.code`, or its `error.message` when that is a token); prose never
/// becomes a code. Each decoder documents the codes its endpoint answers.
#[uniffi::remote(Error)]
pub enum ResponseError {
    /// HTTP 409 `catalog_index_preparing`, exactly as the server sends it
    /// (body and `Retry-After`): ask again after `retry_after_seconds`, which
    /// is always 1. Any near miss is a `Conflict` with no code.
    Preparing { retry_after_seconds: u64 },
    /// HTTP 401.
    Unauthorized,
    /// HTTP 403.
    Forbidden,
    /// HTTP 404. With no code, the route itself may be missing (an older
    /// server).
    NotFound { code: Option<String> },
    /// Any other HTTP 409: the server refused because state changed or it
    /// cannot serve this request. Branch on `code`. Retry unchanged only for
    /// a code the endpoint documents as retryable, never for an unknown code
    /// or none.
    Conflict { code: Option<String> },
    /// HTTP 429 or 503. `retry_after_seconds` is the response's `Retry-After`
    /// in seconds, clamped to 1...86,400; nil when the header was absent or
    /// not a number of seconds.
    Busy { retry_after_seconds: Option<u64> },
    /// Any other refusal, or a status no endpoint answers with.
    Rejected { status: u16, code: Option<String> },
    /// HTTP 5xx other than 503.
    ServerFailure { status: u16 },
    /// A success larger than the endpoint's bound.
    TooLarge,
    /// A success whose body is not a valid response of the endpoint.
    Malformed,
}

#[uniffi::remote(Enum)]
pub enum CatalogMediaKind {
    Movie,
    Series,
}

/// One key of the index; join it to a card from the FlatBuffers cache.
#[uniffi::remote(Record)]
pub struct CatalogIndexItem {
    /// Canonical lowercase UUID.
    pub media_id: String,
    pub kind: CatalogMediaKind,
    /// Canonical lowercase UUID.
    pub library_id: String,
}

/// At most 256 items of the index from `offset`.
#[uniffi::remote(Record)]
pub struct CatalogIndexWindow {
    /// Position of the first item: the offset asked for, or `total` when that
    /// was past the end.
    pub offset: u32,
    /// Items in the whole index.
    pub total: u32,
    pub items: Vec<CatalogIndexItem>,
    /// Items remain after this window.
    pub has_more: bool,
}

/// The authority and sequences the index was read at. Send it back as the
/// next request's `expected`.
#[uniffi::remote(Record)]
pub struct CatalogIndexStamp {
    pub account_id: String,
    pub server_id: String,
    pub policy_revision: i64,
    pub corpus_revision: i64,
    pub catalog_sequence: i64,
    pub watch_sequence: i64,
}

/// One partition's library total and the members that matched the query.
#[uniffi::remote(Record)]
pub struct CatalogIndexCount {
    pub total: u64,
    pub matched: u64,
}

/// Everything about the index except its items.
#[uniffi::remote(Record)]
pub struct CatalogIndexSummary {
    /// Canonical lowercase UUID of the request this answers.
    pub request_id: String,
    pub stamp: CatalogIndexStamp,
    /// Items in the index.
    pub total: u32,
    pub movies: CatalogIndexCount,
    pub series: CatalogIndexCount,
}

/// A library catalog index response, decoded and checked in Rust. The keys
/// stay here; hosts read them in windows of at most 256.
///
/// `decode` checks the response on its own:
/// - the success envelope, at most 32 MiB;
/// - schema version 1, `complete`, and at most 100,000 keys;
/// - non-nil request, account and server ids, and non-negative catalog and
///   watch sequences;
/// - movie and series keys only, with non-nil, unique media ids and non-nil
///   library ids;
/// - the movie and series position lists name exactly their kind's keys, in
///   order, and each partition's `matched` is its key count and at most its
///   `total`;
/// - no unknown key in the stamp, `normalized_query` or `observation`, which
///   are strict request types too.
///
/// The caller checks against its request and session, from `summary()` and
/// `window()`:
/// - `request_id` is the request's;
/// - the stamp's account, server, policy and corpus revisions are the
///   session's, and the stamp equals the request's `expected` when it sent
///   one;
/// - `total` is at most what it asked for, a query that does not narrow
///   membership has `total == matched` in each partition it asked for, and a
///   query for one kind leaves the other partition empty;
/// - every key's `library_id` is a library the session may read (window by
///   window).
///
/// Nobody can check the rest yet. `normalized_query` and `observation` are
/// decoded and then dropped, and neither is exposed, so these go unchecked:
/// - the normalized query equals the one the request implies;
/// - the observation proof: its authority is the stamp's, `query_hash` is the
///   canonical hash of the normalized query, `member_count` is `total`, and
///   `ordered_membership_hash` is the canonical hash of the media ids in
///   order;
/// - both are absent exactly when the session may read no library.
///
/// Android's `validateAllForCollection` checks all of these. This handle does
/// not replace it until decoding takes the request.
#[derive(Debug, uniffi::Object)]
pub struct CatalogIndexHandle(CatalogIndex);

#[uniffi::export]
impl CatalogIndexHandle {
    /// Decode a response of `POST /api/v1/libraries/indices/all` from its
    /// HTTP status, its `Retry-After` header as received (or nil), and the
    /// whole body.
    ///
    /// The endpoint's refusals, by `ResponseError` and code:
    /// - `Preparing`: ask again, unchanged, after its delay.
    /// - `Conflict` `index_upgrade_required`: the server does not read this
    ///   client's request schema. Do not retry.
    /// - `Conflict` `index_changed`: the request's `expected` stamp is stale.
    ///   Drop it and read again.
    /// - `Conflict` `index_account_changed` or `catalog_authority_changed`:
    ///   the session's authority changed. Refresh it before reading again.
    /// - `Conflict` `catalog_index_changed`, `catalog_index_changed_or_timeout`
    ///   or `catalog_index_timeout`: the catalog moved or the server ran out
    ///   of time. Retry unchanged.
    /// - `NotFound` `index_scope_unavailable`: the session may not read that
    ///   library. `NotFound` with no code: the server has no index route.
    /// - `Rejected` with no code (400, or 415 or 422 when the server cannot
    ///   read the request body): the request is invalid.
    #[uniffi::constructor]
    pub fn decode(
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Self, ResponseError> {
        CatalogIndex::decode(status, retry_after.as_deref(), &body).map(Self)
    }

    /// Everything about the index except its items.
    pub fn summary(&self) -> CatalogIndexSummary {
        self.0.summary()
    }

    /// At most `min(limit, 256)` items from `offset`. An offset past the end
    /// reads an empty window.
    pub fn window(&self, offset: u32, limit: u32) -> CatalogIndexWindow {
        self.0.window(offset, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_api_types::api::types::ApiErrorBody;

    #[test]
    fn the_handle_decodes_windows_and_classifies() {
        let id = |n: u32| format!("00000000-0000-4000-8000-{n:012x}");
        let items: Vec<String> = (0..300)
            .map(|n| {
                format!(
                    r#"{{"media_id":{{"Movie":"{}"}},"library_id":"{}"}}"#,
                    id(n + 1),
                    id(0xa1)
                )
            })
            .collect();
        let positions: Vec<String> = (0..300).map(|n| n.to_string()).collect();
        let body = format!(
            r#"{{"status":"success","data":{{"schema_version":1,"request_id":"{}","stamp":{{"account_id":"{}","server_id":"{}","policy_revision":1,"corpus_revision":2,"catalog_sequence":3,"watch_sequence":4}},"items":[{}],"movies":[{}],"series":[],"counts":{{"movies":{{"total":300,"matched":300}},"series":{{"total":0,"matched":0}}}},"complete":true,"normalized_query":null,"observation":null}}}}"#,
            id(0xbeef),
            id(0xacc),
            id(0x5e),
            items.join(","),
            positions.join(",")
        );
        let handle =
            CatalogIndexHandle::decode(200, None, body.clone().into_bytes())
                .unwrap();
        assert_eq!(handle.summary().total, 300);
        assert_eq!(handle.summary().stamp.watch_sequence, 4);
        let last = handle.window(256, u32::MAX);
        assert_eq!(
            (last.offset, last.items.len(), last.has_more),
            (256, 44, false)
        );
        assert_eq!(last.items[43].media_id, id(300));
        assert_eq!(handle.window(0, 257).items.len(), 256);
        assert!(matches!(
            CatalogIndexHandle::decode(
                200,
                None,
                body.replace("Movie", "Season").into_bytes()
            ),
            Err(ResponseError::Malformed)
        ));
        // client-core's tests classify every refusal of the endpoint; this
        // shows the header and the codes crossing, with the bodies the
        // server's AppError writes.
        let refusal =
            |status, retry_after: Option<&str>, body: ApiErrorBody| {
                CatalogIndexHandle::decode(
                    status,
                    retry_after.map(str::to_owned),
                    serde_json::to_vec(&body).unwrap(),
                )
                .unwrap_err()
            };
        assert_eq!(
            refusal(409, Some("1"), ApiErrorBody::catalog_index_preparing()),
            ResponseError::Preparing {
                retry_after_seconds: 1
            }
        );
        assert_eq!(
            refusal(409, None, ApiErrorBody::catalog_index_preparing()),
            ResponseError::Conflict { code: None }
        );
        assert_eq!(
            refusal(409, None, ApiErrorBody::new(409, "index_changed")),
            ResponseError::Conflict {
                code: Some("index_changed".into())
            }
        );
        assert_eq!(
            refusal(
                404,
                None,
                ApiErrorBody::new(404, "index_scope_unavailable")
            ),
            ResponseError::NotFound {
                code: Some("index_scope_unavailable".into())
            }
        );
        assert_eq!(
            CatalogIndexHandle::decode(429, Some("30".into()), Vec::new())
                .unwrap_err(),
            ResponseError::Busy {
                retry_after_seconds: Some(30)
            }
        );
    }
}
