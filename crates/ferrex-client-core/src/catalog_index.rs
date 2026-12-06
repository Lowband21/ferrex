//! The library catalog index (`POST /api/v1/libraries/indices/all`): up to
//! 100,000 `(media, library)` keys in the server's order.
//!
//! The whole index stays in Rust. Hosts read it in windows of at most
//! [`WINDOW_MAX`] items and join each key to the cards of their own
//! FlatBuffers cache.
use crate::{
    WINDOW_MAX,
    response::{self, ResponseError},
};
use ferrex_api_types::{
    api::types::catalog_indices::{
        ALL_LIBRARY_INDEX_LIMIT, ALL_LIBRARY_INDEX_VERSION,
        AllLibraryIndicesResponse, CatalogPartitionCount,
    },
    types::MediaID,
};
use std::collections::HashSet;
use uuid::Uuid;

/// The most bytes an index response may have, as the desktop and Android
/// read it.
pub const CATALOG_INDEX_MAX_BYTES: usize = 32 * 1024 * 1024;

/// The kinds of media an index lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CatalogMediaKind {
    /// A movie.
    Movie,
    /// A series.
    Series,
}

/// One key of the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogIndexItem {
    /// Canonical lowercase UUID.
    pub media_id: String,
    /// Whether `media_id` names a movie or a series.
    pub kind: CatalogMediaKind,
    /// Canonical lowercase UUID.
    pub library_id: String,
}

/// One window of the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogIndexWindow {
    /// Position of the first item: the offset asked for, or `total` when that
    /// was past the end.
    pub offset: u32,
    /// Items in the whole index.
    pub total: u32,
    /// At most [`WINDOW_MAX`] items, in the server's order.
    pub items: Vec<CatalogIndexItem>,
    /// Items remain after this window.
    pub has_more: bool,
}

/// The authority and sequences the index was read at. A host sends it back
/// as the next request's `expected`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogIndexStamp {
    /// Canonical lowercase UUID.
    pub account_id: String,
    /// Canonical lowercase UUID.
    pub server_id: String,
    /// The account's content-access policy revision.
    pub policy_revision: i64,
    /// The revision of the media the account may read.
    pub corpus_revision: i64,
    /// The catalog's change sequence.
    pub catalog_sequence: i64,
    /// The account's watch-state change sequence.
    pub watch_sequence: i64,
}

/// One partition's library total and the members that matched the query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogIndexCount {
    /// Members of the partition in the scope, before the query's filters.
    pub total: u64,
    /// Members the query matched: the partition's items in the index.
    pub matched: u64,
}

/// Everything about the index except its items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogIndexSummary {
    /// Canonical lowercase UUID of the request this answers.
    pub request_id: String,
    /// What the index was read at.
    pub stamp: CatalogIndexStamp,
    /// Items in the index.
    pub total: u32,
    /// The movie partition's counts.
    pub movies: CatalogIndexCount,
    /// The series partition's counts.
    pub series: CatalogIndexCount,
}

#[derive(Debug, Clone, Copy)]
struct Key {
    media: Uuid,
    kind: CatalogMediaKind,
    library: Uuid,
}

/// A decoded index whose keys and partitions agree with each other.
///
/// [`CatalogIndex::decode`] checks the response on its own:
/// - the success envelope, at most [`CATALOG_INDEX_MAX_BYTES`];
/// - schema version [`ALL_LIBRARY_INDEX_VERSION`], `complete`, and at most
///   [`ALL_LIBRARY_INDEX_LIMIT`] keys;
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
/// The caller checks against its request and session, from
/// [`CatalogIndex::summary`] and [`CatalogIndex::window`]:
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
/// Android's `validateAllForCollection` checks all of these. This type does
/// not replace it until decoding takes the request.
#[derive(Debug)]
pub struct CatalogIndex {
    summary: CatalogIndexSummary,
    keys: Vec<Key>,
}

impl CatalogIndex {
    /// Decode a response of the index endpoint from its HTTP status, its
    /// `Retry-After` header as received (or None), and its body.
    ///
    /// The endpoint's refusals, by [`ResponseError`] and code:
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
    pub fn decode(
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Self, ResponseError> {
        let response = response::decode::<AllLibraryIndicesResponse>(
            status,
            retry_after,
            body,
            CATALOG_INDEX_MAX_BYTES,
        )?;
        Self::validated(response).ok_or(ResponseError::Malformed)
    }

    fn validated(response: AllLibraryIndicesResponse) -> Option<Self> {
        let stamp = &response.stamp;
        if response.schema_version != ALL_LIBRARY_INDEX_VERSION
            || !response.complete
            || response.items.len() > ALL_LIBRARY_INDEX_LIMIT
            || response.request_id.is_nil()
            || stamp.account_id.is_nil()
            || stamp.server_id.is_nil()
            || stamp.catalog_sequence < 0
            || stamp.watch_sequence < 0
        {
            return None;
        }
        // Each partition lists, in order, the positions of its kind's items.
        let mut movies = response.movies.iter();
        let mut series = response.series.iter();
        let mut seen = HashSet::with_capacity(response.items.len());
        let mut keys = Vec::with_capacity(response.items.len());
        for (position, entry) in response.items.iter().enumerate() {
            let (kind, partition) = match entry.media_id {
                MediaID::Movie(_) => (CatalogMediaKind::Movie, &mut movies),
                MediaID::Series(_) => (CatalogMediaKind::Series, &mut series),
                MediaID::Season(_) | MediaID::Episode(_) => return None,
            };
            let media = *entry.media_id.as_uuid();
            if partition.next().is_none_or(|&p| p as usize != position)
                || media.is_nil()
                || entry.library_id.0.is_nil()
                || !seen.insert(entry.media_id)
            {
                return None;
            }
            keys.push(Key {
                media,
                kind,
                library: entry.library_id.0,
            });
        }
        let counted = |count: &CatalogPartitionCount, listed: usize| {
            count.matched == listed && count.total >= count.matched
        };
        if movies.next().is_some()
            || series.next().is_some()
            || !counted(&response.counts.movies, response.movies.len())
            || !counted(&response.counts.series, response.series.len())
        {
            return None;
        }
        let count = |count: &CatalogPartitionCount| CatalogIndexCount {
            total: count.total as u64,
            matched: count.matched as u64,
        };
        Some(Self {
            summary: CatalogIndexSummary {
                request_id: response.request_id.to_string(),
                stamp: CatalogIndexStamp {
                    account_id: stamp.account_id.to_string(),
                    server_id: stamp.server_id.to_string(),
                    policy_revision: stamp.policy_revision,
                    corpus_revision: stamp.corpus_revision,
                    catalog_sequence: stamp.catalog_sequence,
                    watch_sequence: stamp.watch_sequence,
                },
                // At most ALL_LIBRARY_INDEX_LIMIT.
                total: keys.len() as u32,
                movies: count(&response.counts.movies),
                series: count(&response.counts.series),
            },
            keys,
        })
    }

    /// Everything about the index except its items.
    pub fn summary(&self) -> CatalogIndexSummary {
        self.summary.clone()
    }

    /// At most `min(limit, WINDOW_MAX)` items from `offset`.
    pub fn window(&self, offset: u32, limit: u32) -> CatalogIndexWindow {
        let total = self.keys.len();
        let start = (offset as usize).min(total);
        let end = start + (limit as usize).min(WINDOW_MAX).min(total - start);
        CatalogIndexWindow {
            offset: start as u32,
            total: self.summary.total,
            items: self.keys[start..end]
                .iter()
                .map(|key| CatalogIndexItem {
                    media_id: key.media.to_string(),
                    kind: key.kind,
                    library_id: key.library.to_string(),
                })
                .collect(),
            has_more: end < total,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::app_error;
    use ferrex_api_types::{
        api::types::{
            ApiResponse,
            catalog_indices::{
                AllLibraryIndexStamp, CATALOG_INDEX_PREPARING,
                CatalogIndexEntry, CatalogPartitionCounts,
            },
            collection_authoring::{
                BrowseCollectionObservation, CollectionAuthoringAuthority,
                CollectionBrowseQuery,
            },
        },
        query::types::{MediaFilters, SortCriteria},
        types::{LibraryId, MovieID, SeasonID, SeriesID},
    };

    const LIBRARY: Uuid = Uuid::from_u128(0xA1);

    /// `movies` movies, then `series` series, from one library.
    fn index(movies: usize, series: usize) -> AllLibraryIndicesResponse {
        let id = |n: usize| Uuid::from_u128(0x1000_0000 + n as u128);
        let items: Vec<_> = (0..movies + series)
            .map(|n| CatalogIndexEntry {
                media_id: if n < movies {
                    MediaID::Movie(MovieID(id(n)))
                } else {
                    MediaID::Series(SeriesID(id(n)))
                },
                library_id: LibraryId(LIBRARY),
            })
            .collect();
        let count = |n| CatalogPartitionCount {
            total: n + 3,
            matched: n,
        };
        AllLibraryIndicesResponse {
            schema_version: ALL_LIBRARY_INDEX_VERSION,
            request_id: Uuid::from_u128(0xBEEF),
            stamp: AllLibraryIndexStamp {
                account_id: Uuid::from_u128(0xACC),
                server_id: Uuid::from_u128(0x5E),
                policy_revision: i64::MAX,
                corpus_revision: -4,
                catalog_sequence: 5,
                watch_sequence: 6,
            },
            items,
            movies: (0..movies as u32).collect(),
            series: (movies as u32..(movies + series) as u32).collect(),
            counts: CatalogPartitionCounts {
                movies: count(movies),
                series: count(series),
            },
            complete: true,
            normalized_query: None,
            observation: None,
        }
    }

    fn body(response: &AllLibraryIndicesResponse) -> Vec<u8> {
        serde_json::to_vec(&ApiResponse::success(response)).unwrap()
    }

    fn decode(response: &AllLibraryIndicesResponse) -> CatalogIndex {
        CatalogIndex::decode(200, None, &body(response)).unwrap()
    }

    #[test]
    fn projects_the_servers_bytes() {
        let response = index(1, 1);
        // Any UUID form serde accepts is projected in canonical form.
        let mut wire: serde_json::Value =
            serde_json::from_slice(&body(&response)).unwrap();
        wire["data"]["items"][0]["media_id"]["Movie"] =
            "6F9619FF-8B86-D011-B42D-00C04FC964FF".into();
        let index = CatalogIndex::decode(
            200,
            None,
            &serde_json::to_vec(&wire).unwrap(),
        )
        .unwrap();
        assert_eq!(
            index.summary(),
            CatalogIndexSummary {
                request_id: "00000000-0000-0000-0000-00000000beef".into(),
                stamp: CatalogIndexStamp {
                    account_id: "00000000-0000-0000-0000-000000000acc".into(),
                    server_id: "00000000-0000-0000-0000-00000000005e".into(),
                    policy_revision: i64::MAX,
                    corpus_revision: -4,
                    catalog_sequence: 5,
                    watch_sequence: 6,
                },
                total: 2,
                movies: CatalogIndexCount {
                    total: 4,
                    matched: 1
                },
                series: CatalogIndexCount {
                    total: 4,
                    matched: 1
                },
            }
        );
        let library = "00000000-0000-0000-0000-0000000000a1".to_string();
        assert_eq!(
            index.window(0, 10),
            CatalogIndexWindow {
                offset: 0,
                total: 2,
                items: vec![
                    CatalogIndexItem {
                        media_id: "6f9619ff-8b86-d011-b42d-00c04fc964ff".into(),
                        kind: CatalogMediaKind::Movie,
                        library_id: library.clone(),
                    },
                    CatalogIndexItem {
                        media_id: "00000000-0000-0000-0000-000010000001".into(),
                        kind: CatalogMediaKind::Series,
                        library_id: library,
                    },
                ],
                has_more: false,
            }
        );
        // A response type ignores fields a newer server adds.
        wire["data"]["added_later"] = serde_json::json!({"x": 1});
        wire["data"]["items"][0]["rank"] = 1.into();
        let newer = serde_json::to_vec(&wire).unwrap();
        assert_eq!(
            CatalogIndex::decode(200, None, &newer)
                .unwrap()
                .summary()
                .total,
            2
        );
    }

    #[test]
    fn a_response_with_its_query_and_observation_decodes() {
        let mut response = index(2, 1);
        response.normalized_query = Some(CollectionBrowseQuery {
            filters: MediaFilters {
                library_ids: vec![LIBRARY],
                ..Default::default()
            },
            search: None,
            expression: None,
            sort: SortCriteria::default(),
        });
        response.observation = Some(BrowseCollectionObservation {
            query_hash: "lab-v1:query".into(),
            authority: CollectionAuthoringAuthority {
                server_id: response.stamp.server_id,
                policy_revision: response.stamp.policy_revision,
                corpus_revision: response.stamp.corpus_revision,
            },
            ordered_membership_hash: "lab-v1:members".into(),
            member_count: 3,
        });
        assert_eq!(decode(&response).summary().total, 3);
        // Both are strict request types too (refutation B1): an unknown key
        // anywhere in them fails the whole response.
        for path in ["normalized_query", "observation"] {
            let mut wire: serde_json::Value =
                serde_json::from_slice(&body(&response)).unwrap();
            wire["data"][path]["added_later"] = 1.into();
            assert_eq!(
                CatalogIndex::decode(
                    200,
                    None,
                    &serde_json::to_vec(&wire).unwrap(),
                )
                .unwrap_err(),
                ResponseError::Malformed,
                "{path}"
            );
        }
    }

    #[test]
    fn windows_are_bounded() {
        let decoded = decode(&index(400, 200));
        let shape = |offset, limit| {
            let window = decoded.window(offset, limit);
            assert!(window.items.len() <= WINDOW_MAX);
            assert_eq!(window.total, 600);
            (window.offset, window.items.len(), window.has_more)
        };
        assert_eq!(shape(0, 0), (0, 0, true));
        assert_eq!(shape(0, 1), (0, 1, true));
        assert_eq!(shape(0, 256), (0, 256, true));
        assert_eq!(shape(0, 257), (0, 256, true));
        assert_eq!(shape(0, u32::MAX), (0, 256, true));
        assert_eq!(shape(344, 256), (344, 256, false));
        assert_eq!(shape(512, u32::MAX), (512, 88, false));
        assert_eq!(shape(599, 1), (599, 1, false));
        assert_eq!(shape(600, 1), (600, 0, false));
        assert_eq!(shape(u32::MAX, u32::MAX), (600, 0, false));
        // Successive full windows read every key once, in the server's order.
        let mut read = Vec::new();
        let mut offset = 0;
        loop {
            let window = decoded.window(offset, u32::MAX);
            offset += window.items.len() as u32;
            read.extend(window.items);
            if !window.has_more {
                break;
            }
        }
        assert_eq!(read.len(), 600);
        assert!(
            read[..400]
                .iter()
                .all(|i| i.kind == CatalogMediaKind::Movie)
        );
        assert!(
            read[400..]
                .iter()
                .all(|i| i.kind == CatalogMediaKind::Series)
        );
        assert_eq!(read[599].media_id, "00000000-0000-0000-0000-000010000257");

        let empty = decode(&index(0, 0));
        assert_eq!(
            empty.window(0, 256),
            CatalogIndexWindow {
                offset: 0,
                total: 0,
                items: Vec::new(),
                has_more: false,
            }
        );
    }

    #[test]
    fn the_largest_index_decodes_and_one_more_key_does_not() {
        let largest = index(ALL_LIBRARY_INDEX_LIMIT, 0);
        assert_eq!(decode(&largest).summary().total, 100_000);
        let mut over = largest;
        over.items.push(CatalogIndexEntry {
            media_id: MediaID::Movie(MovieID(Uuid::from_u128(7))),
            library_id: LibraryId(LIBRARY),
        });
        over.movies.push(ALL_LIBRARY_INDEX_LIMIT as u32);
        over.counts.movies.matched += 1;
        over.counts.movies.total += 1;
        assert_eq!(
            CatalogIndex::decode(200, None, &body(&over)).unwrap_err(),
            ResponseError::Malformed
        );
    }

    #[test]
    fn inconsistent_indices_are_malformed() {
        type Edit = fn(&mut AllLibraryIndicesResponse);
        let edits: [(&str, Edit); 16] = [
            ("schema", |r| r.schema_version = 2),
            ("incomplete", |r| r.complete = false),
            ("nil request", |r| r.request_id = Uuid::nil()),
            ("nil account", |r| r.stamp.account_id = Uuid::nil()),
            ("negative sequence", |r| r.stamp.watch_sequence = -1),
            ("season", |r| {
                r.items[0].media_id = MediaID::Season(SeasonID(Uuid::max()))
            }),
            ("nil media", |r| {
                r.items[0].media_id = MediaID::Movie(MovieID(Uuid::nil()))
            }),
            ("nil library", |r| {
                r.items[1].library_id = LibraryId(Uuid::nil())
            }),
            ("duplicate", |r| r.items[1].media_id = r.items[0].media_id),
            ("missing position", |r| {
                r.movies.pop();
            }),
            ("extra position", |r| r.series.push(9)),
            ("wrong partition", |r| r.series[0] = 0),
            ("out of order", |r| r.movies.swap(0, 1)),
            ("matched", |r| r.counts.series.matched = 0),
            ("total", |r| r.counts.movies.total = 1),
            ("strict stamp", |_| {}),
        ];
        for (name, edit) in edits {
            let mut response = index(2, 1);
            edit(&mut response);
            let mut bytes = body(&response);
            if name == "strict stamp" {
                // AllLibraryIndexStamp is deny_unknown_fields (refutation B1).
                let mut value: serde_json::Value =
                    serde_json::from_slice(&bytes).unwrap();
                value["data"]["stamp"]["added_later"] = 1.into();
                bytes = serde_json::to_vec(&value).unwrap();
            }
            assert_eq!(
                CatalogIndex::decode(200, None, &bytes).unwrap_err(),
                ResponseError::Malformed,
                "{name}"
            );
        }
        let mut huge = body(&index(1, 0));
        huge.resize(CATALOG_INDEX_MAX_BYTES + 1, b' ');
        assert_eq!(
            CatalogIndex::decode(200, None, &huge).unwrap_err(),
            ResponseError::TooLarge
        );
        // The server's refusals reach the caller classified.
        for (reason, expected) in [
            (
                CATALOG_INDEX_PREPARING,
                ResponseError::Preparing {
                    retry_after_seconds: 1,
                },
            ),
            (
                "index_changed",
                ResponseError::Conflict {
                    code: Some("index_changed".into()),
                },
            ),
        ] {
            let answer = app_error(409, reason);
            assert_eq!(
                CatalogIndex::decode(
                    answer.status,
                    answer.retry_after.as_deref(),
                    &answer.body
                )
                .unwrap_err(),
                expected
            );
        }
    }
}
