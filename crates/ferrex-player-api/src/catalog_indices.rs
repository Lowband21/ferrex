//! Captured-login transport for server-prepared All libraries indexes.
use crate::{
    ApiClient,
    history::{HistoryError, HistoryFailure},
};
use ferrex_core::api::{routes::v1, types::catalog_indices::*};
use ferrex_player_foundation::repository::{RepositoryError, RepositoryResult};
use reqwest::Method;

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
            let caps: CatalogIndicesCapabilities = client
                .native_request(
                    &lineage,
                    Method::GET,
                    v1::libraries::INDEX_CAPABILITIES,
                    &[],
                    None,
                    false,
                )
                .await
                .map_err(|e| index_error(e, &fence))?;
            if caps.schema_version != ALL_LIBRARY_INDEX_VERSION
                || !caps.all_libraries_v1
                || (request.library_id.is_some()
                    && !caps.library_scoped_indices_v1)
                || caps.max_members == 0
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
            // 100k lightweight qualified keys exceed the 1 MiB default used by
            // small native service responses. Keep this endpoint bounded too.
            let response: AllLibraryIndicesResponse = client
                .native_request_bounded(
                    &lineage,
                    Method::POST,
                    v1::libraries::ALL_INDICES,
                    &[],
                    Some(&body),
                    false,
                    32 * 1024 * 1024,
                )
                .await
                .map_err(|e| index_error(e, &fence))?;
            if response.items.len()
                > caps.max_members.min(ALL_LIBRARY_INDEX_LIMIT)
            {
                return Err(index_error(
                    HistoryError::read(HistoryFailure::Protocol),
                    &fence,
                ));
            }
            Ok(response)
        }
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
