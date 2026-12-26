//! ApiClient adapter that implements ApiService trait
//!
//! Wraps the existing ApiClient to provide a trait-based interface

#[cfg(feature = "demo")]
use crate::api_types::{DemoResetRequest, DemoStatus};
use crate::{
    ApiClient, SetupStatus,
    api_types::ConfirmClaimResponse,
    services::api::{ApiService, FilmReply, ImageFetchResult},
};
use ferrex_client_core::feature::FeatureRequest;
use ferrex_player_foundation::repository::{RepositoryError, RepositoryResult};

use ferrex_core::api::types::admin::{
    ResetDatabaseRequest, ResetDatabaseResult,
};
use ferrex_core::api::types::channels::*;
use ferrex_core::api::types::collections::*;
use ferrex_core::api::types::connections::{
    ConnectionRequest, ConnectionResponse, InterestUpdate,
};
use ferrex_core::player_prelude::{
    ActiveScansResponse, AuthToken, AuthenticatedDevice, CreateLibraryRequest,
    FilterIndicesRequest, ImageManifestRequest, ImageManifestResponse,
    IndicesResponse, LatestProgressResponse, Library, LibraryId,
    LibraryMediaResponse, Media, MediaID, MediaQuery, MediaRootBrowseResponse,
    MediaWithStatus, MovieBatchFetchRequest, MovieBatchId,
    MovieBatchSyncRequest, MovieBatchSyncResponse, NextEpisode,
    ResetLibraryRequest, ResetLibraryResult, ScanCommandAcceptedResponse,
    ScanCommandRequest, ScanConfig, ScanMetrics, SeasonWatchStatus,
    SeriesBundleFetchRequest, SeriesBundleSyncRequest,
    SeriesBundleSyncResponse, SeriesID, SeriesWatchStatus, SortBy, SortOrder,
    StartScanRequest, UpdateLibraryRequest, UpdateProgressRequest, User,
    UserPermissions, UserWatchState,
};
use ferrex_core::player_prelude::{MediaIDLike, hash_filter_spec};
use ferrex_core::{
    api::routes::{
        utils::{replace_param, replace_params},
        v1::{self, admin::MEDIA_ROOT_BROWSER},
    },
    player_prelude::StartClaimResponse,
};

use ferrex_model::image::ImageQuery;
use rkyv::{rancor::Error, util::AlignedVec};

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use parking_lot::RwLock;
use serde::Deserialize;
use uuid::Uuid;

const FILTER_INDICES_CACHE_TTL: Duration = Duration::from_secs(30);

fn map_collection_query_error(error: anyhow::Error) -> RepositoryError {
    RepositoryError::QueryFailed(error.to_string())
}

fn map_query_with_status(error: anyhow::Error) -> RepositoryError {
    if let Some(response) =
        error.downcast_ref::<crate::api_client::HttpStatusError>()
    {
        RepositoryError::HttpStatus {
            status: response.status.as_u16(),
            detail: response.detail.clone(),
        }
    } else {
        map_collection_query_error(error)
    }
}

fn map_creation_read_error(error: anyhow::Error) -> RepositoryError {
    if error
        .downcast_ref::<crate::api_client::HttpStatusError>()
        .is_some_and(|response| response.status == reqwest::StatusCode::GONE)
    {
        map_query_with_status(error)
    } else {
        map_collection_query_error(error)
    }
}

fn map_collection_create_error(error: anyhow::Error) -> RepositoryError {
    let message = error.to_string();
    if message.contains("409") || message.to_lowercase().contains("conflict") {
        RepositoryError::CreateFailed(format!(
            "Collection conflict: {}",
            message
        ))
    } else {
        RepositoryError::CreateFailed(message)
    }
}

fn map_collection_update_error(error: anyhow::Error) -> RepositoryError {
    let message = error.to_string();
    if message.contains("409") || message.to_lowercase().contains("conflict") {
        RepositoryError::UpdateFailed(format!(
            "Collection conflict: {}",
            message
        ))
    } else {
        RepositoryError::UpdateFailed(message)
    }
}

/// The collection-save paths (listing, edit-mode membership read, add,
/// remove, create-once) keep the server's HTTP status: the shared save
/// controller settles a deleted collection on a 404 read and words each
/// failure's reason by status (D18, D24). Anything else maps as `fallback`.
fn map_collection_save_error(
    fallback: fn(anyhow::Error) -> RepositoryError,
) -> impl Fn(anyhow::Error) -> RepositoryError {
    move |error| match error
        .downcast_ref::<crate::api_client::HttpStatusError>()
    {
        Some(response) => RepositoryError::HttpStatus {
            status: response.status.as_u16(),
            detail: response.detail.clone(),
        },
        None => fallback(error),
    }
}

/// Adapter that implements ApiService using the existing ApiClient
#[derive(Debug, Clone)]
pub struct ApiClientAdapter {
    client: Arc<ApiClient>,
    filter_indices_cache:
        Arc<RwLock<HashMap<PlayerFilterCacheKey, CachedPositions>>>,
}

impl ApiClientAdapter {
    pub fn new(client: Arc<ApiClient>) -> Self {
        Self {
            client,
            filter_indices_cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Fetch all presorted IDs for a library by paging through /libraries/{id}/sorted-ids
    pub async fn fetch_sorted_ids(
        &self,
        library_id: Uuid,
        sort: &str,
        order: &str,
    ) -> RepositoryResult<Vec<Uuid>> {
        #[derive(Debug, Deserialize)]
        struct SortedIdsResponse {
            total: usize,
            offset: usize,
            limit: usize,
            ids: Vec<MediaID>,
        }

        let mut all_ids: Vec<Uuid> = Vec::new();
        let mut offset: usize = 0;
        let page_size: usize = 500;
        let base = replace_param(
            v1::libraries::SORTED_IDS,
            "{id}",
            library_id.to_string(),
        );

        loop {
            let path = format!(
                "{}?sort={}&order={}&offset={}&limit={}",
                base, sort, order, offset, page_size
            );

            let result: Result<SortedIdsResponse, _> = self
                .client
                .get(&path)
                .await
                .map_err(|e| RepositoryError::QueryFailed(e.to_string()));

            let resp = match result {
                Ok(r) => r,
                Err(e) => return Err(e),
            };

            // Map MediaID to raw UUIDs (movies-only for now)
            for mid in resp.ids {
                if let MediaID::Movie(m) = mid {
                    all_ids.push(m.to_uuid())
                }
            }

            offset = resp.offset + resp.limit;
            if all_ids.len() >= resp.total || resp.limit == 0 {
                break;
            }
        }

        Ok(all_ids)
    }
}

#[cfg(test)]
mod discovery_error_tests {
    use super::*;

    #[test]
    fn discovery_recovery_uses_http_status_and_keeps_untyped_failures_ambiguous()
     {
        let response = || crate::api_client::HttpStatusError {
            status: reqwest::StatusCode::BAD_REQUEST,
            detail: "400 validation response mentioning a 500 example".into(),
        };
        assert!(matches!(
            map_query_with_status(response().into()),
            RepositoryError::HttpStatus { status: 400, .. }
        ));
        assert!(matches!(
            map_query_with_status(anyhow::anyhow!(
                "400 BadRequest text without a response"
            )),
            RepositoryError::QueryFailed(_)
        ));
        assert!(
            matches!(
                map_collection_query_error(response().into()),
                RepositoryError::QueryFailed(_)
            ),
            "ordinary collection mapping is unchanged"
        );
    }

    #[tokio::test]
    async fn creation_receipt_get_preserves_real_transport_410_without_changing_post_or_other_errors()
     {
        use crate::services::api::ApiService;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let id = Uuid::new_v4();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let mut chunk = [0; 1024];
                let count = stream.read(&mut chunk).await.unwrap();
                assert!(count > 0 && request.len() + count < 8192);
                request.extend_from_slice(&chunk[..count]);
            }
            let line = String::from_utf8_lossy(&request)
                .lines()
                .next()
                .unwrap()
                .to_owned();
            assert!(line.starts_with("GET ") && line.contains(&id.to_string()));
            let body = r#"{"error":"DiscoveryRetired","message":"Stored receipt requires a new execution contract"}"#;
            stream.write_all(format!("HTTP/1.1 410 Gone\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        });
        let client = Arc::new(ApiClient::new(format!("http://{address}")));
        client
            .set_token(Some(ferrex_core::player_prelude::AuthToken {
                access_token: "isolated-fixture-access".into(),
                refresh_token: "isolated-fixture-refresh".into(),
                expires_in: 900,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        let adapter = ApiClientAdapter::new(client);
        let result = adapter.read_live_collection_creation(id).await;
        assert!(matches!(
            result,
            Err(RepositoryError::HttpStatus { status: 410, .. })
        ));
        server.await.unwrap();
        let response = |status| crate::api_client::HttpStatusError {
            status,
            detail: "Typed HTTP fixture".into(),
        };
        assert!(matches!(
            map_creation_read_error(anyhow::anyhow!("410 untyped text")),
            RepositoryError::QueryFailed(_)
        ));
        for status in [
            reqwest::StatusCode::NOT_FOUND,
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
        ] {
            assert!(matches!(
                map_creation_read_error(response(status).into()),
                RepositoryError::QueryFailed(_)
            ));
        }
        assert!(matches!(
            map_collection_create_error(
                response(reqwest::StatusCode::GONE).into()
            ),
            RepositoryError::CreateFailed(_)
        ));
    }

    /// One canned HTTP response per accepted connection, in order; returns
    /// each request line.
    async fn serve(
        replies: Vec<&'static str>,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut lines = Vec::new();
            for reply in replies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                    let mut chunk = [0; 1024];
                    let count = stream.read(&mut chunk).await.unwrap();
                    assert!(count > 0 && request.len() + count < 16384);
                    request.extend_from_slice(&chunk[..count]);
                }
                let text = String::from_utf8_lossy(&request).into_owned();
                lines.push(text.lines().next().unwrap().to_owned());
                let body = r#"{"error":"fixture"}"#;
                stream.write_all(format!("HTTP/1.1 {reply}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            }
            lines
        });
        (format!("http://{address}"), server)
    }

    #[tokio::test]
    async fn collection_save_routes_keep_the_server_http_status() {
        use crate::services::api::ApiService;
        let (url, server) = serve(vec![
            "404 Not Found",
            "409 Conflict",
            "403 Forbidden",
            "422 Unprocessable Entity",
        ])
        .await;
        let client = Arc::new(ApiClient::new(url));
        client
            .set_token(Some(ferrex_core::player_prelude::AuthToken {
                access_token: "isolated-fixture-access".into(),
                refresh_token: "isolated-fixture-refresh".into(),
                expires_in: 900,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        let adapter = ApiClientAdapter::new(client);
        let id = CollectionId(Uuid::new_v4());
        // A deleted collection answers the membership read 404 (D24 Gone).
        let read = adapter
            .list_collection_items_for_edit(id, Default::default())
            .await;
        assert!(matches!(
            read,
            Err(RepositoryError::HttpStatus { status: 404, .. })
        ));
        let add = adapter
            .manual_add_collection_items(
                id,
                ManualAddCollectionItemsRequest {
                    items: Vec::new(),
                    duplicate_policy: None,
                    expected_revision: Some(1),
                },
            )
            .await;
        assert!(matches!(
            add,
            Err(RepositoryError::HttpStatus { status: 409, .. })
        ));
        let remove = adapter
            .manual_remove_collection_items(
                id,
                ManualRemoveCollectionItemsRequest {
                    item_keys: Vec::new(),
                    expected_revision: Some(1),
                },
            )
            .await;
        assert!(matches!(
            remove,
            Err(RepositoryError::HttpStatus { status: 403, .. })
        ));
        let list = adapter.list_collections(Default::default()).await;
        assert!(matches!(
            list,
            Err(RepositoryError::HttpStatus { status: 422, .. })
        ));
        let lines = server.await.unwrap();
        assert!(lines[0].starts_with("GET ") && lines[0].contains("mode=edit"));
        assert!(lines[1].starts_with("POST ") && lines[2].starts_with("POST "));
        // Without a typed response the old mappings still apply.
        assert!(matches!(
            map_collection_save_error(map_collection_update_error)(
                anyhow::anyhow!("409 untyped text")
            ),
            RepositoryError::UpdateFailed(_)
        ));
    }
}

impl ApiClientAdapter {
    // Public wrappers to call from UI code
    pub async fn fetch_sorted_indices(
        &self,
        library_id: Uuid,
        sort: SortBy,
        order: SortOrder,
    ) -> RepositoryResult<Vec<u32>> {
        let path = replace_param(
            v1::libraries::SORTED_INDICES,
            "{id}",
            library_id.to_string(),
        );
        // Pass sort/order as query string (snake_case for sort field)
        let sort_str = match sort {
            SortBy::Title => "title",
            SortBy::DateAdded => "date_added",
            SortBy::CreatedAt => "created_at",
            SortBy::ReleaseDate => "release_date",
            SortBy::LastWatched => "last_watched",
            SortBy::WatchProgress => "watch_progress",
            SortBy::Rating => "rating",
            SortBy::Runtime => "runtime",
            SortBy::Popularity => "popularity",
            SortBy::Bitrate => "bitrate",
            SortBy::FileSize => "file_size",
            SortBy::ContentRating => "content_rating",
            SortBy::Resolution => "resolution",
        };
        let order_str = match order {
            SortOrder::Ascending => "asc",
            SortOrder::Descending => "desc",
        };
        let url = format!("{}?sort={}&order={}", path, sort_str, order_str);
        let aligned = self
            .client
            .get_rkyv(&url, None)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))?;
        let decoded: IndicesResponse =
            rkyv::from_bytes::<IndicesResponse, Error>(&aligned).map_err(
                |e| {
                    RepositoryError::QueryFailed(format!(
                        "rkyv decode: {:?}",
                        e
                    ))
                },
            )?;
        Ok(decoded.indices)
    }

    pub async fn fetch_filtered_indices(
        &self,
        library_id: Uuid,
        spec: &FilterIndicesRequest,
    ) -> RepositoryResult<Vec<u32>> {
        let cache_key = PlayerFilterCacheKey {
            library_id,
            spec_hash: hash_filter_spec(spec),
        };

        if let Some(indices) = self.lookup_cached_indices(&cache_key) {
            return Ok(indices);
        }

        let path = replace_param(
            v1::libraries::FILTERED_INDICES,
            "{id}",
            library_id.to_string(),
        );
        let url = self.client.build_url(&path);
        let req = self.client.client.post(&url).json(spec);
        let req = self.client.build_request(req).await;
        let bytes = self
            .client
            .execute_rkyv_request(req)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))?;
        let decoded: IndicesResponse =
            rkyv::from_bytes::<IndicesResponse, Error>(&bytes).map_err(
                |e| {
                    RepositoryError::QueryFailed(format!(
                        "rkyv decode: {:?}",
                        e
                    ))
                },
            )?;
        self.store_cached_indices(cache_key, decoded.indices.clone());
        Ok(decoded.indices)
    }
}

#[async_trait]
impl ApiService for ApiClientAdapter {
    fn collection_authoring_session(
        &self,
        account_id: Uuid,
        server_id: Uuid,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        crate::collection_authoring::CollectionAuthoringSession,
                        crate::collection_authoring::AuthoringError,
                    >,
                > + Send
                + 'static,
        >,
    > {
        Box::pin(
            self.client
                .collection_authoring_session(account_id, server_id),
        )
    }

    fn history_session(
        &self,
        account_id: Uuid,
        server_id: Uuid,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        crate::history::HistorySession,
                        crate::history::HistoryError,
                    >,
                > + Send
                + 'static,
        >,
    > {
        Box::pin(self.client.history_session(account_id, server_id))
    }

    fn browse_page(
        &self,
        request: ferrex_core::api::types::catalog_indices::AllLibraryIndicesRequest,
        first_cards: usize,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        crate::catalog_indices::BrowsePage,
                        crate::catalog_indices::IndexReadError,
                    >,
                > + Send
                + 'static,
        >,
    > {
        Box::pin(self.client.browse_page(request, first_cards))
    }

    fn catalog_index(&self, request: ferrex_core::api::types::catalog_indices::AllLibraryIndicesRequest) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<ferrex_core::api::types::catalog_indices::AllLibraryIndicesResponse, crate::catalog_indices::IndexReadError>> + Send + 'static>>{
        Box::pin(self.client.catalog_index(request))
    }
    fn all_library_indices(&self, request: ferrex_core::api::types::catalog_indices::AllLibraryIndicesRequest)
    -> std::pin::Pin<Box<dyn std::future::Future<Output=RepositoryResult<ferrex_core::api::types::catalog_indices::AllLibraryIndicesResponse>> + Send + 'static>>{
        Box::pin(self.client.all_library_indices(request))
    }

    fn supports_private_discovery_capture(&self) -> bool {
        cfg!(feature = "discovery-diagnostics")
    }

    async fn get_rkyv(
        &self,
        path: &str,
        query: Option<(&str, &str)>,
    ) -> RepositoryResult<AlignedVec> {
        let bytes = self.client.get_rkyv(path, query).await;
        bytes.map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn get_bytes(
        &self,
        path: &str,
        query: Option<(&str, &str)>,
    ) -> RepositoryResult<Vec<u8>> {
        self.client
            .get_bytes(path, query)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn get_image(
        &self,
        path: &str,
        iq: ImageQuery,
    ) -> RepositoryResult<ImageFetchResult> {
        self.client
            .get_image(path, iq)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn post_image_manifest(
        &self,
        request: ImageManifestRequest,
    ) -> RepositoryResult<ImageManifestResponse> {
        let body = rkyv::to_bytes::<rkyv::rancor::Error>(&request)
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))?;

        let bytes = self
            .client
            .post_image_manifest(body.into_vec())
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))?;

        rkyv::from_bytes::<ImageManifestResponse, rkyv::rancor::Error>(&bytes)
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn content_cache_identity(&self) -> Option<(Uuid, String)> {
        self.client
            .get_token()
            .await
            .and_then(|token| token.user_id)
            .map(|id| (id, self.client.scope_key().to_owned()))
    }

    async fn fetch_content_access_snapshot(
        &self,
    ) -> RepositoryResult<crate::content_access::ContentAccessReceipt> {
        self.client
            .content_access_receipt()
            .await
            .map_err(|error| RepositoryError::QueryFailed(error.to_string()))
    }

    async fn probe_server(
        &self,
    ) -> Result<
        SetupStatus,
        ferrex_presentation::connection_lifecycle::ConnectionFailure,
    > {
        self.client.probe_setup_status().await
    }

    async fn verify_content_access(
        &self,
        nonce: String,
    ) -> Result<
        crate::content_access::VerifyReply,
        ferrex_presentation::connection_lifecycle::ConnectionFailure,
    > {
        self.client.verify_content_access(nonce).await
    }

    fn publish_content_access(
        &self,
        receipt: Option<crate::content_access::ContentAccessReceipt>,
    ) {
        self.client.publish_content_access(receipt);
    }

    fn set_connection_epoch(&self, epoch: u64) {
        self.client.set_connection_epoch(epoch);
    }

    async fn token_replaced_since(&self, revision: u64) -> bool {
        self.client.token_replaced_since(revision).await
    }

    fn connection_signals(
        &self,
    ) -> Option<
        tokio::sync::broadcast::Receiver<crate::api_client::ConnectionSignal>,
    > {
        Some(self.client.connection_signals())
    }

    fn media_connections(
        &self,
        request: ConnectionRequest,
        change: Option<InterestUpdate>,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = RepositoryResult<ConnectionResponse>,
                > + Send
                + 'static,
        >,
    > {
        let client = self.client.clone();
        let lineage = client.capture_native_lineage();
        Box::pin(async move {
            let unavailable = || {
                RepositoryError::QueryFailed("Connections unavailable".into())
            };
            let lineage = lineage.map_err(|_| unavailable())?;
            if let Some(change) = change {
                let body =
                    serde_json::to_vec(&change).map_err(|_| unavailable())?;
                let receipt: InterestUpdate = client
                    .native_request(
                        &lineage,
                        reqwest::Method::POST,
                        v1::discovery::INTERESTS,
                        &[],
                        Some(&body),
                        true,
                    )
                    .await
                    .map_err(|_| unavailable())?;
                if receipt != change {
                    return Err(unavailable());
                }
            }
            let body =
                serde_json::to_vec(&request).map_err(|_| unavailable())?;
            client
                .native_request(
                    &lineage,
                    reqwest::Method::POST,
                    v1::discovery::CONNECTIONS,
                    &[],
                    Some(&body),
                    false,
                )
                .await
                .map_err(|_| unavailable())
        })
    }

    fn hydrate_media_references(
        &self,
        request: crate::media_references::ReferenceHydrationRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = RepositoryResult<
                        crate::media_references::ReferenceHydrationResponse,
                    >,
                > + Send
                + 'static,
        >,
    > {
        Box::pin(self.client.hydrate_media_references(request))
    }
    fn card_capabilities(
        &self,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = RepositoryResult<
                        crate::media_cards::CardCapabilities,
                    >,
                > + Send
                + 'static,
        >,
    > {
        Box::pin(self.client.card_capabilities())
    }
    fn resolve_media_cards(
        &self,
        request: crate::media_cards::CardSummaryRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = crate::media_cards::CardReadResult>
                + Send
                + 'static,
        >,
    > {
        Box::pin(self.client.resolve_media_cards(request))
    }
    fn read_home_layout(
        &self,
        request: crate::home_layout::HomeLayoutReadRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = RepositoryResult<
                        crate::home_layout::HomeLayoutReadResponse,
                    >,
                > + Send
                + 'static,
        >,
    > {
        let client = self.client.clone();
        // Call synchronously: the reviewed method captures lineage before future polling.
        Box::pin(client.read_home_layout(request))
    }

    fn prepare_home_layout_v2(
        &self,
        current: &crate::home_layout::HomeLayoutReadResponse,
        request: ferrex_core::api::types::home::HomeLayoutRequestV2,
    ) -> crate::home_layout::HomeLayoutWriteResult<
        crate::home_layout::PreparedHomeLayoutV2,
    > {
        let client = self.client.clone();
        client.prepare_home_layout_v2(current, request)
    }

    fn restore_home_layout_v2(
        &self,
        current_identity: &crate::home_layout::HomeLayoutReadResponse,
        original: &crate::home_layout::StoredHomeLayoutV2,
    ) -> crate::home_layout::HomeLayoutWriteResult<
        crate::home_layout::PreparedHomeLayoutV2,
    > {
        let client = self.client.clone();
        client.restore_home_layout_v2(current_identity, original)
    }

    fn submit_home_layout_v2(
        &self,
        prepared: crate::home_layout::PreparedHomeLayoutV2,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = crate::home_layout::HomeLayoutWriteResult<
                        crate::home_layout::HomeLayoutWriteResponse,
                    >,
                > + Send
                + 'static,
        >,
    > {
        let client = self.client.clone();
        client.submit_home_layout_v2(prepared)
    }

    fn read_home_rows(
        &self,
        request: crate::home_rows::HomeRowsRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = RepositoryResult<
                        crate::home_rows::HomeRowsResponse,
                    >,
                > + Send
                + 'static,
        >,
    > {
        Box::pin(self.client.read_home_rows(request))
    }

    async fn fetch_libraries(&self) -> RepositoryResult<Vec<Library>> {
        let bytes = self
            .client
            .get_rkyv(v1::libraries::COLLECTION, None)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))?;

        let decoded = rkyv::from_bytes::<Vec<Library>, rkyv::rancor::Error>(
            bytes.as_slice(),
        )
        .map_err(|e| {
            RepositoryError::QueryFailed(format!(
                "rkyv decode /libraries: {:?}",
                e
            ))
        })?;

        log::debug!(
            "[Library] decoded /libraries snapshot: libraries={} bytes={}",
            decoded.len(),
            bytes.len()
        );

        Ok(decoded)
    }

    async fn fetch_library_media(
        &self,
        library_id: Uuid,
    ) -> RepositoryResult<Vec<Media>> {
        // Build URL for the library media endpoint
        let url = self.client.build_url(replace_param(
            v1::libraries::MEDIA,
            "{id}",
            library_id.to_string(),
        ));
        log::info!(
            "Fetching library media from {}",
            crate::api_client::diagnostic_endpoint(&url)
        );
        let request = self.client.client.get(&url);
        let request = self.client.build_request(request).await;

        // Use the rkyv request method to get binary response
        let bytes = self
            .client
            .execute_rkyv_request(request)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))?;

        // Deserialize from rkyv bytes
        // For now, we deserialize to owned types for simplicity
        // Later we can optimize to work directly with archived data for zero-copy
        let response = rkyv::from_bytes::<
            LibraryMediaResponse,
            rkyv::rancor::Error,
        >(&bytes)
        .map_err(|e| {
            RepositoryError::QueryFailed(format!(
                "Failed to deserialize rkyv data: {:?}",
                e
            ))
        })?;

        Ok(response.media)
    }

    async fn fetch_movie_reference_batch(
        &self,
        library_id: LibraryId,
        batch_id: MovieBatchId,
    ) -> RepositoryResult<AlignedVec> {
        let path = replace_params(
            v1::libraries::movie_batches::ITEM,
            &[
                ("{id}", library_id.to_uuid().to_string()),
                ("{batch_id}", batch_id.as_u32().to_string()),
            ],
        );

        self.client
            .get_rkyv(&path, None)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn fetch_movie_reference_batch_bundle(
        &self,
        library_id: LibraryId,
    ) -> RepositoryResult<AlignedVec> {
        let path = replace_param(
            v1::libraries::movie_batches::COLLECTION,
            "{id}",
            library_id.to_uuid().to_string(),
        );

        self.client
            .get_rkyv(&path, None)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn sync_movie_reference_batches(
        &self,
        library_id: LibraryId,
        request: MovieBatchSyncRequest,
    ) -> RepositoryResult<MovieBatchSyncResponse> {
        let path = replace_param(
            v1::libraries::movie_batches::SYNC,
            "{id}",
            library_id.to_uuid().to_string(),
        );

        self.client
            .post::<MovieBatchSyncRequest, MovieBatchSyncResponse>(
                &path, &request,
            )
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn fetch_movie_reference_batches(
        &self,
        library_id: LibraryId,
        request: MovieBatchFetchRequest,
    ) -> RepositoryResult<AlignedVec> {
        let url = self.client.build_url(replace_param(
            v1::libraries::movie_batches::FETCH,
            "{id}",
            library_id.to_uuid().to_string(),
        ));

        let request = self.client.client.post(&url).json(&request);
        let request = self.client.build_request(request).await;
        let bytes = self
            .client
            .execute_rkyv_request(request)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))?;

        let mut aligned = AlignedVec::with_capacity(bytes.len());
        aligned.extend_from_slice(&bytes);
        if aligned.capacity() > aligned.len() * 2 {
            aligned.shrink_to_fit();
        }

        Ok(aligned)
    }

    async fn fetch_series_bundle(
        &self,
        library_id: LibraryId,
        series_id: SeriesID,
    ) -> RepositoryResult<AlignedVec> {
        let path = replace_params(
            v1::libraries::series_bundles::ITEM,
            &[
                ("{id}", library_id.to_uuid().to_string()),
                ("{series_id}", series_id.to_uuid().to_string()),
            ],
        );

        self.client
            .get_rkyv(&path, None)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn fetch_series_bundle_bundle(
        &self,
        library_id: LibraryId,
    ) -> RepositoryResult<AlignedVec> {
        let path = replace_param(
            v1::libraries::series_bundles::COLLECTION,
            "{id}",
            library_id.to_uuid().to_string(),
        );

        self.client
            .get_rkyv(&path, None)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn sync_series_bundles(
        &self,
        library_id: LibraryId,
        request: SeriesBundleSyncRequest,
    ) -> RepositoryResult<SeriesBundleSyncResponse> {
        let path = replace_param(
            v1::libraries::series_bundles::SYNC,
            "{id}",
            library_id.to_uuid().to_string(),
        );

        self.client
            .post::<SeriesBundleSyncRequest, SeriesBundleSyncResponse>(
                &path, &request,
            )
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn fetch_series_bundles(
        &self,
        library_id: LibraryId,
        request: SeriesBundleFetchRequest,
    ) -> RepositoryResult<AlignedVec> {
        let url = self.client.build_url(replace_param(
            v1::libraries::series_bundles::FETCH,
            "{id}",
            library_id.to_uuid().to_string(),
        ));

        let request = self.client.client.post(&url).json(&request);
        let request = self.client.build_request(request).await;
        let bytes = self
            .client
            .execute_rkyv_request(request)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))?;

        let mut aligned = AlignedVec::with_capacity(bytes.len());
        aligned.extend_from_slice(&bytes);
        if aligned.capacity() > aligned.len() * 2 {
            aligned.shrink_to_fit();
        }

        Ok(aligned)
    }

    async fn health_check(&self) -> RepositoryResult<bool> {
        #[derive(Deserialize)]
        struct HealthResponse {
            status: String,
        }

        match self
            .client
            .get::<HealthResponse>("/health")
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
        {
            Ok(response) => {
                Ok(response.status == "ok" || response.status == "healthy")
            }
            Err(_) => Ok(false),
        }
    }

    async fn get_watch_state(&self) -> RepositoryResult<UserWatchState> {
        self.client
            .get_watch_state()
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn update_progress(
        &self,
        request: &UpdateProgressRequest,
    ) -> RepositoryResult<()> {
        self.client
            .update_progress(request)
            .await
            .map_err(|e| RepositoryError::UpdateFailed(e.to_string()))
    }

    async fn clear_progress(&self, media_id: Uuid) -> RepositoryResult<()> {
        self.client
            .clear_progress(media_id)
            .await
            .map_err(|e| RepositoryError::UpdateFailed(e.to_string()))
    }

    async fn mark_series_watched(
        &self,
        tmdb_series_id: u64,
        watched: bool,
    ) -> RepositoryResult<()> {
        self.client
            .mark_series_watched(tmdb_series_id, watched)
            .await
            .map_err(|e| RepositoryError::UpdateFailed(e.to_string()))
    }

    async fn get_series_watch_state(
        &self,
        tmdb_series_id: u64,
    ) -> RepositoryResult<SeriesWatchStatus> {
        let path = replace_param(
            v1::watch::SERIES_STATE,
            "{tmdb_series_id}",
            tmdb_series_id.to_string(),
        );
        self.client
            .get::<SeriesWatchStatus>(&path)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn get_season_watch_state(
        &self,
        tmdb_series_id: u64,
        season_number: u16,
    ) -> RepositoryResult<SeasonWatchStatus> {
        let path = ferrex_core::api::routes::utils::replace_params(
            v1::watch::SEASON_STATE,
            &[
                ("{tmdb_series_id}", tmdb_series_id.to_string()),
                ("{season_number}", season_number.to_string()),
            ],
        );
        self.client
            .get::<SeasonWatchStatus>(&path)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn get_series_next_episode(
        &self,
        tmdb_series_id: u64,
    ) -> RepositoryResult<Option<NextEpisode>> {
        let path = replace_param(
            v1::watch::SERIES_NEXT,
            "{tmdb_series_id}",
            tmdb_series_id.to_string(),
        );
        self.client
            .get::<Option<NextEpisode>>(&path)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn list_user_devices(
        &self,
    ) -> RepositoryResult<Vec<AuthenticatedDevice>> {
        self.client
            .list_user_devices()
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn revoke_device(&self, device_id: Uuid) -> RepositoryResult<()> {
        self.client
            .revoke_device(device_id)
            .await
            .map_err(|e| RepositoryError::UpdateFailed(e.to_string()))
    }

    async fn refine_discovery(
        &self,
        request: ferrex_core::api::types::semantic_discovery::DiscoveryRefinementRequest,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
    > {
        self.client
            .refine_discovery(request)
            .await
            .map_err(map_query_with_status)
    }

    async fn read_discovery_operation(
        &self,
        request_id: Uuid,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryOperation,
    > {
        self.client
            .read_discovery_operation(request_id)
            .await
            .map_err(map_query_with_status)
    }

    async fn read_discovery_events(
        &self,
        run_id: Uuid,
        after_sequence: Option<i32>,
        limit: u16,
    ) -> RepositoryResult<crate::discovery_events::DiscoveryEventReplay> {
        self.client
            .read_discovery_events(run_id, after_sequence, limit)
            .await
            .map_err(map_collection_query_error)
    }

    async fn create_live_collection_from_proposal(
        &self,
        request: ferrex_core::api::types::live_collections::CreateLiveCollectionFromProposalRequest,
    ) -> RepositoryResult<
        ferrex_core::api::types::live_collections::CreatedLiveCollectionReceipt,
    > {
        self.client
            .create_live_collection_from_proposal(request)
            .await
            .map_err(map_collection_query_error)
    }

    async fn read_live_collection_creation(
        &self,
        request_id: Uuid,
    ) -> RepositoryResult<
        ferrex_core::api::types::live_collections::CreatedLiveCollectionReceipt,
    > {
        self.client
            .read_live_collection_creation(request_id)
            .await
            .map_err(map_creation_read_error)
    }

    async fn compare_discovery(
        &self,
        request: ferrex_core::api::types::semantic_discovery::DiscoveryComparisonRequest,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
    > {
        self.client
            .compare_discovery(request)
            .await
            .map_err(map_query_with_status)
    }

    async fn discovery_profiles(&self) -> RepositoryResult<Vec<ferrex_core::api::types::semantic_discovery::DiscoveryProviderProfile>>{
        self.client
            .discovery_profiles()
            .await
            .map_err(map_query_with_status)
    }

    #[cfg(feature = "discovery-diagnostics")]
    async fn discovery_evaluated_evidence(&self, proposal_id: Uuid, query: ferrex_core::api::types::semantic_discovery::DiscoveryEvidenceExportRequest) -> RepositoryResult<ferrex_core::api::types::semantic_discovery::DiscoveryEvidenceExportPage>{
        self.client
            .discovery_evaluated_evidence(proposal_id, query)
            .await
            .map_err(map_collection_query_error)
    }

    async fn discovery_considered_page(
        &self,
        proposal_id: Uuid,
        page_size: usize,
        cursor: Option<String>,
        sort:ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryConsideredPage,
    > {
        self.client
            .discovery_considered_page(proposal_id, page_size, cursor, sort)
            .await
            .map_err(map_collection_query_error)
    }
    async fn discovery_considered_identities(
        &self,
        proposal_id: Uuid,
        media_ids: Vec<MediaID>,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryConsideredPage,
    > {
        self.client
            .discovery_considered_identities(proposal_id, media_ids)
            .await
            .map_err(map_collection_query_error)
    }
    async fn discovery_pipeline_capabilities(&self) -> RepositoryResult<ferrex_core::api::types::semantic_discovery::DiscoveryPipelineCapabilities>{
        self.client
            .discovery_pipeline_capabilities()
            .await
            .map_err(map_query_with_status)
    }

    async fn start_discovery(
        &self,
        request: ferrex_core::api::types::semantic_discovery::DiscoveryRequest,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
    > {
        self.client
            .start_discovery(request)
            .await
            .map_err(map_query_with_status)
    }
    async fn read_discovery(
        &self,
        id: Uuid,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryRunRecord,
    > {
        self.client
            .read_discovery(id)
            .await
            .map_err(map_collection_query_error)
    }
    async fn cancel_discovery(&self, id: Uuid) -> RepositoryResult<()> {
        self.client
            .cancel_discovery(id)
            .await
            .map_err(|e| RepositoryError::UpdateFailed(e.to_string()))
    }

    async fn global_search(
        &self,
        request: ferrex_core::api::types::search::GlobalSearchRequest,
    ) -> RepositoryResult<ferrex_core::api::types::search::GlobalSearchResponse>
    {
        self.client
            .global_search(request)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn query_media(
        &self,
        query: MediaQuery,
    ) -> RepositoryResult<Vec<MediaWithStatus>> {
        self.client
            .query_media(query)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    fn personal_channel_api(
        &self,
    ) -> crate::channels::PersonalResult<crate::channels::PersonalChannelApi>
    {
        self.client.personal_channel_api()
    }

    async fn channel_capabilities(
        &self,
    ) -> RepositoryResult<ChannelCapabilities> {
        self.client
            .channel_capabilities()
            .await
            .map_err(map_query_with_status)
    }
    async fn list_channels(&self) -> RepositoryResult<Vec<ChannelDefinition>> {
        self.client
            .list_channels()
            .await
            .map_err(map_query_with_status)
    }
    async fn preview_channel(
        &self,
        request: ChannelPreviewRequest,
    ) -> RepositoryResult<ChannelPreview> {
        self.client
            .preview_channel(&request)
            .await
            .map_err(map_query_with_status)
    }
    async fn save_channel(
        &self,
        request: SaveChannelRequest,
    ) -> Result<ChannelDefinition, crate::channels::ChannelWriteError> {
        self.client
            .save_channel(&request)
            .await
            .map_err(crate::channels::ChannelWriteError::from_http)
    }
    async fn update_channel(
        &self,
        id: Uuid,
        request: UpdateChannelRequest,
    ) -> Result<ChannelDefinition, crate::channels::ChannelWriteError> {
        self.client
            .update_channel(id, &request)
            .await
            .map_err(crate::channels::ChannelWriteError::from_http)
    }
    async fn archive_channel(
        &self,
        id: Uuid,
        request: ArchiveChannelRequest,
    ) -> RepositoryResult<ChannelDefinition> {
        self.client
            .archive_channel(id, &request)
            .await
            .map_err(map_query_with_status)
    }
    async fn channel_mode(&self) -> RepositoryResult<ChannelModeResponse> {
        self.client
            .channel_mode()
            .await
            .map_err(map_query_with_status)
    }
    async fn channel_command(
        &self,
        request: ChannelCommandRequest,
    ) -> RepositoryResult<ChannelCommandResponse> {
        self.client
            .channel_command(&request)
            .await
            .map_err(map_query_with_status)
    }

    async fn list_collections(
        &self,
        request: ListCollectionsRequest,
    ) -> RepositoryResult<ListCollectionsResponse> {
        self.client
            .list_collections(&request)
            .await
            .map_err(map_collection_save_error(map_collection_query_error))
    }

    async fn get_collection_detail(
        &self,
        collection_id: CollectionId,
        request: GetCollectionDetailRequest,
    ) -> RepositoryResult<GetCollectionDetailResponse> {
        self.client
            .get_collection_detail(collection_id, &request)
            .await
            .map_err(map_collection_query_error)
    }

    async fn list_collection_items(
        &self,
        collection_id: CollectionId,
        request: ListCollectionItemsRequest,
    ) -> RepositoryResult<ListCollectionItemsResponse> {
        self.client
            .list_collection_items(collection_id, &request)
            .await
            .map_err(map_collection_query_error)
    }

    async fn list_collection_items_for_edit(
        &self,
        collection_id: CollectionId,
        request: ListCollectionItemsRequest,
    ) -> RepositoryResult<ListCollectionItemsResponse> {
        self.client
            .list_collection_items_for_edit(collection_id, &request)
            .await
            .map_err(map_collection_save_error(map_collection_query_error))
    }

    async fn get_collection_detail_for_edit(
        &self,
        collection_id: CollectionId,
        request: GetCollectionDetailRequest,
    ) -> RepositoryResult<GetCollectionDetailResponse> {
        self.client
            .get_collection_detail_for_edit(collection_id, &request)
            .await
            .map_err(map_collection_query_error)
    }

    async fn create_manual_collection_once(
        &self,
        request: CreateManualCollectionOnceRequest,
    ) -> RepositoryResult<CreateManualCollectionOnceResponse> {
        self.client
            .create_manual_collection_once(&request)
            .await
            .map_err(map_collection_save_error(map_collection_create_error))
    }

    async fn create_collection(
        &self,
        request: CreateCollectionRequest,
    ) -> RepositoryResult<CreateCollectionResponse> {
        self.client
            .create_collection(&request)
            .await
            .map_err(map_collection_create_error)
    }

    async fn update_collection(
        &self,
        collection_id: CollectionId,
        request: UpdateCollectionRequest,
    ) -> RepositoryResult<UpdateCollectionResponse> {
        self.client
            .update_collection(collection_id, &request)
            .await
            .map_err(map_collection_update_error)
    }

    async fn archive_collection(
        &self,
        collection_id: CollectionId,
        request: ArchiveCollectionRequest,
    ) -> RepositoryResult<ArchiveCollectionResponse> {
        self.client
            .archive_collection(collection_id, &request)
            .await
            .map_err(map_collection_update_error)
    }

    async fn delete_collection(
        &self,
        collection_id: CollectionId,
        request: DeleteCollectionRequest,
    ) -> RepositoryResult<DeleteCollectionResponse> {
        self.client
            .delete_collection(collection_id, &request)
            .await
            .map_err(map_collection_update_error)
    }

    async fn manual_add_collection_items(
        &self,
        collection_id: CollectionId,
        request: ManualAddCollectionItemsRequest,
    ) -> RepositoryResult<ManualAddCollectionItemsResponse> {
        self.client
            .manual_add_collection_items(collection_id, &request)
            .await
            .map_err(map_collection_save_error(map_collection_update_error))
    }

    async fn manual_remove_collection_items(
        &self,
        collection_id: CollectionId,
        request: ManualRemoveCollectionItemsRequest,
    ) -> RepositoryResult<ManualRemoveCollectionItemsResponse> {
        self.client
            .manual_remove_collection_items(collection_id, &request)
            .await
            .map_err(map_collection_save_error(map_collection_update_error))
    }

    async fn manual_reorder_collection_items(
        &self,
        collection_id: CollectionId,
        request: ManualReorderCollectionItemsRequest,
    ) -> RepositoryResult<ManualReorderCollectionItemsResponse> {
        self.client
            .manual_reorder_collection_items(collection_id, &request)
            .await
            .map_err(map_collection_update_error)
    }

    async fn validate_collection_rule(
        &self,
        request: ValidateCollectionRuleRequest,
    ) -> RepositoryResult<ValidateCollectionRuleResponse> {
        self.client
            .validate_collection_rule(&request)
            .await
            .map_err(map_collection_query_error)
    }

    async fn preview_collection_rule(
        &self,
        request: PreviewCollectionRuleRequest,
    ) -> RepositoryResult<PreviewCollectionRuleResponse> {
        self.client
            .preview_collection_rule(&request)
            .await
            .map_err(map_collection_query_error)
    }

    async fn refresh_collection_rule(
        &self,
        collection_id: CollectionId,
        request: RefreshCollectionRuleRequest,
    ) -> RepositoryResult<RefreshCollectionRuleResponse> {
        self.client
            .refresh_collection_rule(collection_id, &request)
            .await
            .map_err(map_collection_update_error)
    }

    async fn list_shelf_placements(
        &self,
        request: ListShelfPlacementsRequest,
    ) -> RepositoryResult<ListShelfPlacementsResponse> {
        self.client
            .list_shelf_placements(&request)
            .await
            .map_err(map_collection_query_error)
    }

    async fn pin_shelf_placement(
        &self,
        request: PinShelfPlacementRequest,
    ) -> RepositoryResult<PinShelfPlacementResponse> {
        self.client
            .pin_shelf_placement(&request)
            .await
            .map_err(map_collection_update_error)
    }

    async fn reorder_shelf_placements(
        &self,
        request: ReorderShelfPlacementsRequest,
    ) -> RepositoryResult<ReorderShelfPlacementsResponse> {
        self.client
            .reorder_shelf_placements(&request)
            .await
            .map_err(map_collection_update_error)
    }

    async fn list_tmdb_collections(
        &self,
        request: TmdbListCollectionsRequest,
    ) -> RepositoryResult<TmdbListCollectionsResponse> {
        self.client
            .list_tmdb_collections(&request)
            .await
            .map_err(map_collection_query_error)
    }

    async fn import_tmdb_collection(
        &self,
        request: TmdbImportCollectionRequest,
    ) -> RepositoryResult<TmdbImportCollectionResponse> {
        self.client
            .import_tmdb_collection(&request)
            .await
            .map_err(map_collection_create_error)
    }

    async fn refresh_tmdb_collection(
        &self,
        request: TmdbImportCollectionRequest,
    ) -> RepositoryResult<TmdbImportCollectionResponse> {
        self.client
            .refresh_tmdb_collection(&request)
            .await
            .map_err(map_collection_update_error)
    }

    async fn fetch_filtered_indices(
        &self,
        library_id: Uuid,
        spec: &FilterIndicesRequest,
    ) -> RepositoryResult<Vec<u32>> {
        ApiClientAdapter::fetch_filtered_indices(self, library_id, spec).await
    }

    async fn check_setup_status(&self) -> RepositoryResult<SetupStatus> {
        // ApiClient's check_setup_status returns bool, but we need SetupStatus
        // Call the endpoint directly to get the full status
        self.client
            .get(v1::setup::STATUS)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn create_initial_admin(
        &self,
        username: String,
        password: String,
        display_name: Option<String>,
        setup_token: Option<String>,
        claim_token: Option<String>,
    ) -> RepositoryResult<()> {
        let token = self
            .client
            .create_initial_admin(
                username,
                password,
                display_name,
                setup_token,
                claim_token,
            )
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))?;

        // This device signs in by itself next. The sign-in that came with
        // the account would only stay among those that nobody recognises.
        self.client.set_token(Some(token)).await;
        let ended = self.client.post_no_content(v1::auth::LOGOUT, &()).await;
        if let Err(error) = ended {
            log::warn!("The sign-in of the set-up goes on: {error}");
        }
        self.client.set_token(None).await;
        Ok(())
    }

    async fn fetch_current_user(&self) -> RepositoryResult<User> {
        self.client
            .get(v1::users::CURRENT)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn fetch_my_permissions(&self) -> RepositoryResult<UserPermissions> {
        self.client
            .get(v1::roles::MY_PERMISSIONS)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn start_setup_claim(
        &self,
        device_name: Option<String>,
    ) -> RepositoryResult<StartClaimResponse> {
        self.client
            .start_setup_claim(device_name)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn confirm_setup_claim(
        &self,
        claim_code: String,
    ) -> RepositoryResult<ConfirmClaimResponse> {
        self.client
            .confirm_setup_claim(&claim_code)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    fn build_url(&self, path: &str) -> String {
        self.client.build_url(path)
    }

    fn base_url(&self) -> &str {
        self.client.base_url()
    }

    fn scope_key(&self) -> &str {
        self.client.scope_key()
    }

    async fn set_token(&self, token: Option<AuthToken>) {
        self.client.set_token(token).await
    }

    async fn get_token(&self) -> Option<AuthToken> {
        self.client.get_token().await
    }

    async fn fetch_playback_ticket(
        &self,
        media_id: &str,
    ) -> RepositoryResult<crate::services::api::PlaybackTicket> {
        let path = replace_param(v1::stream::PLAYBACK_TICKET, "{id}", media_id);
        self.client
            .get(&path)
            .await
            .map_err(map_collection_query_error)
    }

    async fn send_film_request(
        &self,
        request: FeatureRequest,
    ) -> Option<FilmReply> {
        // A film the server has not looked into before takes it a while.
        let patience = Duration::from_secs(10);
        let answer = self.client.send_feature(request, patience);
        tokio::time::timeout(patience, answer).await.ok()?.ok()
    }

    async fn send_console_request(
        &self,
        request: FeatureRequest,
        patience: Duration,
    ) -> Option<FilmReply> {
        let answer = self.client.send_feature(request, patience);
        tokio::time::timeout(patience, answer).await.ok()?.ok()
    }

    async fn download(
        &self,
        path: &str,
        to: std::path::PathBuf,
    ) -> RepositoryResult<()> {
        let saved = self.client.download(path, &to).await;
        saved.map_err(|error| RepositoryError::QueryFailed(error.to_string()))
    }

    async fn upload(
        &self,
        path: &str,
        from: std::path::PathBuf,
    ) -> RepositoryResult<FilmReply> {
        let reply = self.client.upload(path, &from).await;
        reply.map_err(|error| RepositoryError::QueryFailed(error.to_string()))
    }

    async fn look_at_film(
        &self,
        url: reqwest::Url,
        headers: Vec<(String, String)>,
    ) -> Option<FilmReply> {
        let answer = self.client.look_at(url, headers);
        let answer = tokio::time::timeout(Duration::from_secs(5), answer);
        answer.await.ok()?.ok()
    }

    async fn measure_film(
        &self,
        url: reqwest::Url,
        headers: Vec<(String, String)>,
        most: u64,
        within: Duration,
    ) -> Option<(u64, u64)> {
        self.client.measure(url, headers, most, within).await.ok()
    }

    async fn create_library(
        &self,
        request: CreateLibraryRequest,
    ) -> RepositoryResult<LibraryId> {
        self.client
            .post(v1::libraries::COLLECTION, &request)
            .await
            .map_err(|e| RepositoryError::CreateFailed(e.to_string()))
    }

    async fn update_library(
        &self,
        id: LibraryId,
        request: UpdateLibraryRequest,
    ) -> RepositoryResult<()> {
        let path = replace_param(
            v1::libraries::ITEM,
            "{id}",
            id.as_uuid().to_string(),
        );
        let _: String = self
            .client
            .put(&path, &request)
            .await
            .map_err(|e| RepositoryError::UpdateFailed(e.to_string()))?;
        Ok(())
    }

    async fn delete_library(&self, id: LibraryId) -> RepositoryResult<()> {
        let path = replace_param(
            v1::libraries::ITEM,
            "{id}",
            id.as_uuid().to_string(),
        );
        let _: String = self
            .client
            .delete(&path)
            .await
            .map_err(|e| RepositoryError::DeleteFailed(e.to_string()))?;
        Ok(())
    }

    async fn reset_library(
        &self,
        id: LibraryId,
        request: ResetLibraryRequest,
    ) -> RepositoryResult<ResetLibraryResult> {
        let path = replace_param(
            v1::libraries::RESET,
            "{id}",
            id.as_uuid().to_string(),
        );
        self.client
            .post(&path, &request)
            .await
            .map_err(|e| RepositoryError::DeleteFailed(e.to_string()))
    }

    async fn reset_database(
        &self,
        request: ResetDatabaseRequest,
    ) -> RepositoryResult<ResetDatabaseResult> {
        self.client
            .post(v1::admin::dev::RESET_DATABASE, &request)
            .await
            .map_err(|e| RepositoryError::DeleteFailed(e.to_string()))
    }

    async fn start_library_scan(
        &self,
        library_id: LibraryId,
        request: StartScanRequest,
    ) -> RepositoryResult<ScanCommandAcceptedResponse> {
        let path = replace_param(
            v1::libraries::scans::START,
            "{id}",
            library_id.to_string(),
        );
        self.client
            .post(&path, &request)
            .await
            .map_err(|e| RepositoryError::UpdateFailed(e.to_string()))
    }

    async fn pause_library_scan(
        &self,
        library_id: LibraryId,
        request: ScanCommandRequest,
    ) -> RepositoryResult<ScanCommandAcceptedResponse> {
        let path = replace_param(
            v1::libraries::scans::PAUSE,
            "{id}",
            library_id.to_string(),
        );
        self.client
            .post(&path, &request)
            .await
            .map_err(|e| RepositoryError::UpdateFailed(e.to_string()))
    }

    async fn resume_library_scan(
        &self,
        library_id: LibraryId,
        request: ScanCommandRequest,
    ) -> RepositoryResult<ScanCommandAcceptedResponse> {
        let path = replace_param(
            v1::libraries::scans::RESUME,
            "{id}",
            library_id.to_string(),
        );
        self.client
            .post(&path, &request)
            .await
            .map_err(|e| RepositoryError::UpdateFailed(e.to_string()))
    }

    async fn cancel_library_scan(
        &self,
        library_id: LibraryId,
        request: ScanCommandRequest,
    ) -> RepositoryResult<ScanCommandAcceptedResponse> {
        let path = replace_param(
            v1::libraries::scans::CANCEL,
            "{id}",
            library_id.to_string(),
        );
        self.client
            .post(&path, &request)
            .await
            .map_err(|e| RepositoryError::UpdateFailed(e.to_string()))
    }

    async fn fetch_active_scans(
        &self,
    ) -> RepositoryResult<ActiveScansResponse> {
        self.client
            .get(v1::scan::ACTIVE)
            .await
            // Monitoring access is narrower than ordinary library access.
            .map_err(map_query_with_status)
    }

    async fn fetch_latest_scan_progress(
        &self,
        scan_id: uuid::Uuid,
    ) -> RepositoryResult<LatestProgressResponse> {
        let path = format!("{}?scan_id={}", v1::scan::PROGRESS, scan_id);
        self.client
            .get(&path)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn fetch_scan_metrics(&self) -> RepositoryResult<ScanMetrics> {
        self.client
            .get(v1::scan::METRICS)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    async fn fetch_scan_config(&self) -> RepositoryResult<ScanConfig> {
        let wrapped: ScanConfig = self
            .client
            .get(v1::scan::CONFIG)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))?;
        Ok(wrapped)
    }

    async fn browse_media_root(
        &self,
        path: Option<&str>,
    ) -> RepositoryResult<MediaRootBrowseResponse> {
        let mut url = MEDIA_ROOT_BROWSER.to_string();
        if let Some(rel) = path
            && !rel.is_empty()
        {
            url.push_str("?path=");
            url.push_str(&urlencoding::encode(rel));
        }

        self.client
            .get(&url)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    #[cfg(feature = "demo")]
    async fn fetch_demo_status(&self) -> RepositoryResult<DemoStatus> {
        self.client
            .get(v1::admin::demo::STATUS)
            .await
            .map_err(|e| RepositoryError::QueryFailed(e.to_string()))
    }

    #[cfg(feature = "demo")]
    async fn reset_demo(
        &self,
        request: DemoResetRequest,
    ) -> RepositoryResult<DemoStatus> {
        self.client
            .post(v1::admin::demo::RESET, &request)
            .await
            .map_err(|e| RepositoryError::UpdateFailed(e.to_string()))
    }

    #[cfg(feature = "demo")]
    async fn resize_demo(
        &self,
        request: DemoResetRequest,
    ) -> RepositoryResult<DemoStatus> {
        self.client
            .post(v1::admin::demo::RESIZE, &request)
            .await
            .map_err(|e| RepositoryError::UpdateFailed(e.to_string()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PlayerFilterCacheKey {
    library_id: Uuid,
    spec_hash: u64,
}

#[derive(Debug, Clone)]
struct CachedPositions {
    indices: Vec<u32>,
    stored_at: Instant,
}

impl ApiClientAdapter {
    fn lookup_cached_indices(
        &self,
        key: &PlayerFilterCacheKey,
    ) -> Option<Vec<u32>> {
        let mut cache = self.filter_indices_cache.write();
        if let Some(entry) = cache.get(key) {
            if entry.stored_at.elapsed() < FILTER_INDICES_CACHE_TTL {
                return Some(entry.indices.clone());
            } else {
                cache.remove(key);
            }
        }
        None
    }

    fn store_cached_indices(
        &self,
        key: PlayerFilterCacheKey,
        indices: Vec<u32>,
    ) {
        self.filter_indices_cache.write().insert(
            key,
            CachedPositions {
                indices,
                stored_at: Instant::now(),
            },
        );
    }
}

#[cfg(test)]
mod home_layout_service_tests {
    use super::*;
    use crate::home_layout::HomeLayoutReadRequest;
    use ferrex_core::domain::content_access::ContentAccessSnapshot;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn trait_read_owns_static_capture_before_queue_and_delegates_fresh_read()
     {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let client = Arc::new(ApiClient::new(format!(
            "http://{}",
            listener.local_addr().unwrap()
        )));
        let owner = Uuid::new_v4();
        let token = |access: &str| AuthToken {
            access_token: access.into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: Some(owner),
            scope: Default::default(),
        };
        client.set_token(Some(token("original"))).await;
        let now = chrono::Utc::now();
        let request = HomeLayoutReadRequest::new(
            crate::testing::stubs::api::access_receipt(ContentAccessSnapshot {
                account_id: owner,
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            }),
        );
        let service: Arc<dyn ApiService> =
            Arc::new(ApiClientAdapter::new(client.clone()));
        let queued = service.read_home_layout(request.clone());
        drop(service);
        client.set_token(Some(token("replacement"))).await;
        assert!(tokio::spawn(queued).await.unwrap().is_err());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "trait bridge must not defer capture until future polling"
        );

        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) =
                tokio::time::timeout(Duration::from_secs(5), listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
            let mut bytes = Vec::new();
            while !bytes.windows(4).any(|part| part == b"\r\n\r\n") {
                let mut chunk = [0; 1024];
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0 && bytes.len() + n < 8192);
                bytes.extend_from_slice(&chunk[..n]);
            }
            let request = String::from_utf8(bytes).unwrap();
            assert!(request.starts_with(
                "GET /api/v1/home?include_hidden=true&limit=20 HTTP/1.1\r\n"
            ));
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer replacement\r\n")
            );
            socket.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").await.unwrap();
        });
        let service: Arc<dyn ApiService> =
            Arc::new(ApiClientAdapter::new(client));
        let pending = service.read_home_layout(request);
        drop(service);
        let result = tokio::spawn(pending).await.unwrap();
        assert!(matches!(
            result,
            Err(RepositoryError::HttpStatus { status: 503, .. })
        ));
        server.await.unwrap();
    }
}

#[cfg(test)]
mod patience_tests {
    use super::*;
    use crate::testing::http::{Http, Reply};
    use ferrex_client_core::feature::FeatureMethod;

    #[tokio::test]
    async fn the_console_waits_as_long_as_it_has_patience() {
        let server = Http::new(|_| {
            std::thread::sleep(Duration::from_millis(500));
            Reply::raw(200, "{}".into())
        });
        let client = Arc::new(ApiClient::new(server.url.clone()));
        let adapter = ApiClientAdapter::new(client);
        for (patience, status) in [(50, None), (10_000, Some(200))] {
            let request = FeatureRequest {
                method: FeatureMethod::Post,
                read_only: false,
                path: "/api/v1/admin/review/decide".into(),
                query: Vec::new(),
                body: None,
                maximum_bytes: 100,
            };
            let patience = Duration::from_millis(patience);
            let reply = adapter.send_console_request(request, patience).await;
            assert_eq!(reply.map(|reply| reply.status), status);
        }
    }
}

#[cfg(test)]
mod set_up_tests {
    use super::*;
    use crate::testing::http::{Http, Reply};

    #[tokio::test]
    async fn the_sign_in_that_comes_with_the_first_account_ends_at_once() {
        let server = Http::new(|request| {
            if request.target != v1::setup::CREATE_ADMIN {
                return Reply::raw(204, String::new());
            }
            Reply::data(AuthToken {
                access_token: "first".into(),
                refresh_token: "next".into(),
                expires_in: 900,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            })
        });
        let client = Arc::new(ApiClient::new(server.url.clone()));
        let adapter = ApiClientAdapter::new(client.clone());
        let [name, password] = ["anna", "Password#123"].map(str::to_owned);
        let made =
            adapter.create_initial_admin(name, password, None, None, None);
        made.await.unwrap();
        assert!(client.get_token().await.is_none());
        let seen = server.seen();
        let seen = seen.iter().map(|one| (&*one.target, &*one.bearer));
        let ends = (v1::auth::LOGOUT, "Bearer first");
        let asked = [(v1::setup::CREATE_ADMIN, ""), ends];
        assert_eq!(seen.collect::<Vec<_>>(), asked);
    }
}
