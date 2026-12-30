//! Captured-login transport for server-prepared All libraries indexes.
use crate::{
    ApiClient,
    history::{HistoryError, HistoryFailure},
};
use ferrex_core::api::{routes::v1, types::catalog_indices::*};
use ferrex_player_foundation::repository::{RepositoryError, RepositoryResult};
use reqwest::Method;

/// A normal, independently verifiable index and, on supporting servers,
/// a short set of summaries for its first viewport.
#[derive(Debug, Clone)]
pub struct BrowsePage {
    pub index: AllLibraryIndicesResponse,
    pub first_cards: Option<crate::media_cards::CardSummaryResponse>,
}
impl From<AllLibraryIndicesResponse> for BrowsePage {
    fn from(index: AllLibraryIndicesResponse) -> Self {
        Self {
            index,
            first_cards: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum IndexReadError {
    Preparing {
        retry_after_seconds: u64,
        fence: crate::media_cards::CardSessionFence,
    },
    Failed {
        status: Option<u16>,
        message: String,
    },
}
impl IndexReadError {
    pub fn message(&self) -> String {
        match self {
            Self::Preparing { .. } => "Preparing library titles…".into(),
            Self::Failed { message, .. } => message.clone(),
        }
    }
}
impl From<String> for IndexReadError {
    fn from(message: String) -> Self {
        Self::Failed {
            status: None,
            message,
        }
    }
}
impl From<&str> for IndexReadError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}
impl std::fmt::Display for IndexReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}
impl std::error::Error for IndexReadError {}
fn index_error(
    error: HistoryError,
    fence: &crate::media_cards::CardSessionFence,
) -> IndexReadError {
    if error.failure == HistoryFailure::CatalogIndexPreparing {
        IndexReadError::Preparing {
            retry_after_seconds: CATALOG_INDEX_RETRY_AFTER_SECONDS,
            fence: fence.clone(),
        }
    } else {
        IndexReadError::Failed {
            status: error.status,
            message: error.to_string(),
        }
    }
}
impl ApiClient {
    /// Capabilities for the captured login, memoized per login generation.
    /// A memo hit still enforces the capture exactly as a dispatch would.
    pub(crate) async fn index_capabilities(
        &self,
        lineage: &crate::api_client::NativeLineage,
        response_limit: usize,
    ) -> Result<CatalogIndicesCapabilities, HistoryError> {
        if let Some(caps) = self.index_capabilities.get(lineage.generation()) {
            self.check_native_lineage(
                lineage,
                crate::history::Delivery::NotDispatched,
            )?;
            return Ok(caps);
        }
        let caps: CatalogIndicesCapabilities = self
            .native_request_bounded(
                lineage,
                Method::GET,
                v1::libraries::INDEX_CAPABILITIES,
                &[],
                None,
                false,
                response_limit,
            )
            .await?;
        self.index_capabilities
            .store(lineage.generation(), caps.clone());
        Ok(caps)
    }

    /// Capture before queuing; never retarget a read across login changes.
    pub fn all_library_indices(
        &self,
        request: AllLibraryIndicesRequest,
    ) -> impl std::future::Future<
        Output = RepositoryResult<AllLibraryIndicesResponse>,
    > + Send
    + 'static {
        let read = self.catalog_index(request);
        async move {
            read.await.map_err(|e| match e {
                IndexReadError::Failed {
                    status: Some(status),
                    message,
                } => RepositoryError::HttpStatus {
                    status,
                    detail: message,
                },
                _ => RepositoryError::QueryFailed(e.to_string()),
            })
        }
    }
    pub fn catalog_index(
        &self,
        request: AllLibraryIndicesRequest,
    ) -> impl std::future::Future<
        Output = Result<AllLibraryIndicesResponse, IndexReadError>,
    > + Send
    + 'static {
        let read = self.browse_page(request, 0);
        async move { read.await.map(|page| page.index) }
    }

    pub fn browse_page(
        &self,
        request: AllLibraryIndicesRequest,
        first_cards: usize,
    ) -> impl std::future::Future<Output = Result<BrowsePage, IndexReadError>>
    + Send
    + 'static {
        let lineage = self.capture_native_lineage();
        let client = self.clone();
        async move {
            let lineage = lineage.map_err(|e| IndexReadError::Failed {
                status: e.status,
                message: e.to_string(),
            })?;
            let fence = crate::media_cards::CardSessionFence::new(
                client.clone(),
                lineage.clone(),
            );
            let caps = client
                .index_capabilities(&lineage, 1024 * 1024)
                .await
                .map_err(|e| index_error(e, &fence))?;
            if caps.schema_version != ALL_LIBRARY_INDEX_VERSION
                || !caps.all_libraries_v1
                || (request.library_id.is_some()
                    && !caps.library_scoped_indices_v1)
                || caps.max_members == 0
                || (!request.filters.content_ratings.is_empty()
                    && !caps
                        .supported_filter_modes
                        .iter()
                        .any(|mode| mode == "content_ratings_any"))
                || request
                    .filters
                    .sort
                    .is_some_and(|s| !caps.supported_sorts.contains(&s))
            {
                return Err(index_error(
                    HistoryError::read(HistoryFailure::Unsupported),
                    &fence,
                ));
            }
            let body = serde_json::to_vec(&request)
                .map_err(|e| IndexReadError::from(e.to_string()))?;
            let count = if caps.card_summaries_v1 {
                first_cards.min(
                    ferrex_core::api::types::media_cards::MEDIA_CARDS_LIMIT,
                )
            } else {
                0
            };
            let page = client
                .read_page(&lineage, &body, count, &fence)
                .await
                .map_err(|e| {
                // Any failed read re-probes capabilities next time.
                client.index_capabilities.invalidate();
                index_error(e, &fence)
            })?;
            if page.index.items.len()
                > caps.max_members.min(ALL_LIBRARY_INDEX_LIMIT)
            {
                client.index_capabilities.invalidate();
                return Err(index_error(
                    HistoryError::read(HistoryFailure::Protocol),
                    &fence,
                ));
            }
            Ok(page)
        }
    }

    async fn read_page(
        &self,
        lineage: &crate::api_client::NativeLineage,
        body: &[u8],
        count: usize,
        fence: &crate::media_cards::CardSessionFence,
    ) -> Result<BrowsePage, HistoryError> {
        use crate::{api_client::decode_api_response, history::Delivery};
        use ferrex_core::api::{
            ApiResponse, types::media_cards::MEDIA_CARDS_MAX_RESPONSE_BYTES,
        };
        // A hint on this one request keeps existing clients, the index
        // contract and server capability negotiation unchanged. A server
        // may ignore it. It can never enable a new request or a write.
        let headers = (count > 0).then(|| (FIRST_CARDS_V1, count.to_string()));
        let bytes = self
            .native_request_bytes(
                lineage,
                Method::POST,
                v1::libraries::ALL_INDICES,
                &[],
                Some(body),
                false,
                32 * 1024 * 1024,
                "application/json",
                headers.as_slice(),
            )
            .await?;
        let invalid = || HistoryError::read(HistoryFailure::Protocol);
        // The wrapper denies unknown fields, so trying it first on a legacy
        // reply stops at the first key, without buffering a 100k-title index.
        // Borrow the optional field to enforce its own byte budget BEFORE
        // deserializing the array. A broken prefix must not lose a valid index.
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct PageWithPrefix<'a> {
            index: AllLibraryIndicesResponse,
            #[serde(default, borrow)]
            first_cards: Option<&'a serde_json::value::RawValue>,
        }
        let page = if count > 0
            && let Ok(envelope) = serde_json::from_slice::<
                ApiResponse<PageWithPrefix<'_>>,
            >(&bytes)
        {
            let PageWithPrefix { index, first_cards } =
                decode_api_response(envelope).map_err(|_| invalid())?;
            let first_cards=first_cards
                .filter(|raw|raw.get().len()<=MEDIA_CARDS_MAX_RESPONSE_BYTES)
                .and_then(|raw|serde_json::from_str::<ferrex_core::api::types::media_cards::ResolveMediaCardsResponse>(raw.get()).ok())
                .filter(|wire|(1..=count).contains(&wire.items.len()))
                .map(|wire|crate::media_cards::CardSummaryResponse{wire,session_fence:Some(fence.clone())});
            BrowsePage { index, first_cards }
        } else {
            let envelope: ApiResponse<AllLibraryIndicesResponse> =
                serde_json::from_slice(&bytes).map_err(|_| invalid())?;
            decode_api_response(envelope).map_err(|_| invalid())?.into()
        };
        self.check_native_lineage(lineage, Delivery::ReadOnly)?;
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::{
        api::types::{ApiResponse, FilterIndicesRequest},
        player_prelude::{AuthToken, LibraryId, MediaID, MovieID, SortBy},
    };
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };
    use uuid::Uuid;
    fn token(value: &str) -> AuthToken {
        AuthToken {
            access_token: value.into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }
    }
    fn request() -> AllLibraryIndicesRequest {
        AllLibraryIndicesRequest {
            library_id: None,
            schema_version: 1,
            request_id: Uuid::new_v4(),
            filters: FilterIndicesRequest {
                sort: Some(SortBy::Title),
                order: None,
                media_type: None,
                content_ratings: Vec::new(),
                genres: vec![],
                year_range: None,
                rating_range: None,
                resolution_range: None,
                watch_status: None,
                search: None,
            },
            expected: None,
        }
    }
    #[tokio::test]
    async fn captured_index_read_cannot_adopt_a_replacement_login_before_poll()
    {
        let client = ApiClient::new("http://127.0.0.1:9".into());
        client.set_token(Some(token("old"))).await;
        let read = client.all_library_indices(request());
        client.set_token(Some(token("new"))).await;
        assert!(read.await.is_err());
    }
    #[tokio::test]
    async fn large_complete_index_uses_the_dedicated_bounded_read_transport() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let req = request();
        let request_id = req.request_id;
        let join = std::thread::spawn(move || {
            for n in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                    .unwrap();
                let mut bytes = vec![];
                let mut buffer = [0; 8192];
                loop {
                    let len = socket.read(&mut buffer).unwrap();
                    assert!(len > 0);
                    bytes.extend_from_slice(&buffer[..len]);
                    if let Some(header) =
                        bytes.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        let text = String::from_utf8_lossy(&bytes[..header]);
                        let length = text
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|s| {
                                        s.trim().parse::<usize>().ok()
                                    })
                            })
                            .unwrap_or(0);
                        if bytes.len() >= header + 4 + length {
                            break;
                        }
                    }
                }
                let header = String::from_utf8_lossy(&bytes);
                let body = if n == 0 {
                    assert!(header.starts_with(
                        "GET /api/v1/libraries/indices/capabilities "
                    ));
                    serde_json::to_vec(&ApiResponse::success(
                        CatalogIndicesCapabilities {
                            library_scoped_indices_v1: false,
                            card_summaries_v1: false,
                            schema_version: 1,
                            all_libraries_v1: true,
                            supported_sorts: vec![SortBy::Title],
                            supported_filter_modes: vec![],
                            max_members: 100000,
                            home_row_windows_v1: false,
                        },
                    ))
                    .unwrap()
                } else {
                    assert!(
                        header
                            .starts_with("POST /api/v1/libraries/indices/all ")
                    );
                    let count = 20_000;
                    let response = AllLibraryIndicesResponse {
                        sort_groups: vec![],
                        sort_values: vec![],
                        schema_version: 1,
                        request_id,
                        stamp: AllLibraryIndexStamp {
                            account_id: Uuid::from_u128(1),
                            server_id: Uuid::from_u128(2),
                            policy_revision: 1,
                            corpus_revision: 1,
                            catalog_sequence: 1,
                            watch_sequence: 1,
                        },
                        items: (0..count)
                            .map(|i| CatalogIndexEntry {
                                library_id: LibraryId(Uuid::from_u128(3)),
                                media_id: MediaID::Movie(MovieID(
                                    Uuid::from_u128(100 + i),
                                )),
                            })
                            .collect(),
                        movies: (0..count as u32).collect(),
                        series: vec![],
                        counts: CatalogPartitionCounts {
                            movies: CatalogPartitionCount {
                                total: count as usize,
                                matched: count as usize,
                            },
                            series: CatalogPartitionCount {
                                total: 0,
                                matched: 0,
                            },
                        },
                        complete: true,
                        normalized_query: None,
                        observation: None,
                    };
                    let body =
                        serde_json::to_vec(&ApiResponse::success(response))
                            .unwrap();
                    assert!(body.len() > 1024 * 1024);
                    body
                };
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
                socket.write_all(&body).unwrap();
            }
        });
        let client = ApiClient::new(url);
        client.set_token(Some(token("fixture"))).await;
        let response = client.all_library_indices(req).await.unwrap();
        assert_eq!(response.items.len(), 20_000);
        assert_eq!(response.request_id, request_id);
        join.join().unwrap();
    }
    /// Minimal gzip writer (stored deflate blocks) so the fake listener can
    /// serve a real `Content-Encoding: gzip` body without a codec dependency.
    fn gzip_stored(data: &[u8]) -> Vec<u8> {
        let mut crc = 0xFFFF_FFFFu32;
        for byte in data {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
            }
        }
        let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
        let chunks: Vec<&[u8]> = data.chunks(u16::MAX as usize).collect();
        for (index, chunk) in chunks.iter().enumerate() {
            out.push(u8::from(index + 1 == chunks.len()));
            let len = chunk.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(chunk);
        }
        out.extend_from_slice(&(!crc).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out
    }
    fn read_http_request(
        socket: &mut std::net::TcpStream,
    ) -> (String, Vec<u8>) {
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let mut bytes = vec![];
        let mut buffer = [0; 8192];
        loop {
            let len = socket.read(&mut buffer).unwrap();
            assert!(len > 0);
            bytes.extend_from_slice(&buffer[..len]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&bytes[..end]).to_string();
                let length = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|s| s.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                if bytes.len() >= end + 4 + length {
                    return (head, bytes[end + 4..end + 4 + length].to_vec());
                }
            }
        }
    }
    fn memo_capabilities() -> CatalogIndicesCapabilities {
        CatalogIndicesCapabilities {
            library_scoped_indices_v1: false,
            card_summaries_v1: false,
            schema_version: 1,
            all_libraries_v1: true,
            supported_sorts: vec![SortBy::Title],
            supported_filter_modes: vec![],
            max_members: 100000,
            home_row_windows_v1: false,
        }
    }
    #[tokio::test]
    async fn capabilities_are_fetched_once_per_login_and_gzip_index_bodies_decode()
     {
        const CAPS: &str = "GET /api/v1/libraries/indices/capabilities ";
        const INDEX: &str = "POST /api/v1/libraries/indices/all ";
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        // One capabilities GET per login; set_token forces a refetch, and a
        // failed index read (500) drops the memo so the next read re-probes.
        let expected = [
            (CAPS, 200),
            (INDEX, 200),
            (INDEX, 200),
            (CAPS, 200),
            (INDEX, 200),
            (INDEX, 500),
            (CAPS, 200),
            (INDEX, 200),
        ];
        let join = std::thread::spawn(move || {
            for (prefix, status) in expected {
                let (mut socket, _) = listener.accept().unwrap();
                let (head, body) = read_http_request(&mut socket);
                assert!(head.starts_with(prefix), "unexpected request: {head}");
                assert!(
                    head.to_ascii_lowercase().contains("accept-encoding: gzip"),
                    "desktop index transport negotiates gzip"
                );
                let (encoding, payload) = if status != 200 {
                    ("", br#"{"status":"error"}"#.to_vec())
                } else if prefix == CAPS {
                    (
                        "",
                        serde_json::to_vec(&ApiResponse::success(
                            memo_capabilities(),
                        ))
                        .unwrap(),
                    )
                } else {
                    let request: AllLibraryIndicesRequest =
                        serde_json::from_slice(&body).unwrap();
                    let response = AllLibraryIndicesResponse {
                        sort_groups: vec![],
                        sort_values: vec![],
                        schema_version: 1,
                        request_id: request.request_id,
                        stamp: AllLibraryIndexStamp {
                            account_id: Uuid::from_u128(1),
                            server_id: Uuid::from_u128(2),
                            policy_revision: 1,
                            corpus_revision: 1,
                            catalog_sequence: 1,
                            watch_sequence: 1,
                        },
                        items: (0..3000)
                            .map(|i| CatalogIndexEntry {
                                library_id: LibraryId(Uuid::from_u128(3)),
                                media_id: MediaID::Movie(MovieID(
                                    Uuid::from_u128(100 + i),
                                )),
                            })
                            .collect(),
                        movies: (0..3000).collect(),
                        series: vec![],
                        counts: CatalogPartitionCounts {
                            movies: CatalogPartitionCount {
                                total: 3000,
                                matched: 3000,
                            },
                            series: CatalogPartitionCount {
                                total: 0,
                                matched: 0,
                            },
                        },
                        complete: true,
                        normalized_query: None,
                        observation: None,
                    };
                    let json =
                        serde_json::to_vec(&ApiResponse::success(response))
                            .unwrap();
                    ("Content-Encoding: gzip\r\n", gzip_stored(&json))
                };
                let reason = if status == 200 {
                    "OK"
                } else {
                    "Internal Server Error"
                };
                let head = format!(
                    concat!(
                        "HTTP/1.1 {status} {reason}\r\n",
                        "Content-Type: application/json\r\n",
                        "{encoding}",
                        "Content-Length: {length}\r\n",
                        "Connection: close\r\n",
                        "\r\n",
                    ),
                    status = status,
                    reason = reason,
                    encoding = encoding,
                    length = payload.len(),
                );
                socket.write_all(head.as_bytes()).unwrap();
                socket.write_all(&payload).unwrap();
            }
        });
        let client = ApiClient::new(url);
        client.set_token(Some(token("first"))).await;
        for _ in 0..2 {
            let response = client.catalog_index(request()).await.unwrap();
            assert_eq!(response.items.len(), 3000);
        }
        client.set_token(Some(token("second"))).await;
        let response = client.catalog_index(request()).await.unwrap();
        assert_eq!(response.items.len(), 3000);
        assert!(client.catalog_index(request()).await.is_err());
        let response = client.catalog_index(request()).await.unwrap();
        assert_eq!(response.items.len(), 3000);
        join.join().unwrap();
    }
    #[tokio::test]
    async fn preparing_requires_structured_marker_and_keeps_original_native_session_fence()
     {
        let client = ApiClient::new("http://127.0.0.1:9".into());
        client.set_token(Some(token("old"))).await;
        let fence = crate::media_cards::CardSessionFence::new(
            client.clone(),
            client.capture_native_lineage().unwrap(),
        );
        let body=br#"{"error":{"message":"catalog_index_preparing","code":"catalog_index_preparing","status":409,"retry_after_seconds":1}}"#;
        let error = index_error(HistoryError::http(409, false, body), &fence);
        let IndexReadError::Preparing {
            retry_after_seconds,
            fence: captured,
        } = error
        else {
            panic!("lost structured readiness")
        };
        assert_eq!(retry_after_seconds, 1);
        assert!(captured.is_current());
        for (status,body) in [(409,br#"{"error":{"message":"catalog_index_preparing","code":"authority_changed","status":409,"retry_after_seconds":1}}"#.as_slice()),(409,br#"{"error":{"message":"catalog_index_preparing"}}"#.as_slice()),(403,body.as_slice())] {
            assert!(matches!(index_error(HistoryError::http(status,false,body),&fence),IndexReadError::Failed{..}),"generic conflict/authority errors cannot become readiness");
        }
        client.set_token(Some(token("replacement"))).await;
        assert!(!captured.is_current());
    }
}
