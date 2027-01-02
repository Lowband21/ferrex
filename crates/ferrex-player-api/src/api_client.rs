//! Concrete HTTP client for Ferrex player API calls.
//!
//! The client owns base URL handling, authentication token refresh callbacks,
//! request/response decoding, and endpoint helpers used by higher-level service
//! adapters.

use ferrex_core::{
    api::{
        routes::{utils::replace_param, v1},
        types::{
            collections::*,
            native_capabilities::{FIRST_HOME_V1, HomeServiceCapabilities},
        },
    },
    player_prelude::{
        ApiResponse, AuthToken, ConfirmClaimRequest, ConfirmClaimResponse,
        MediaQuery, MediaWithStatus, StartClaimRequest, StartClaimResponse,
        UpdateProgressRequest, UserWatchState,
    },
};

use anyhow::{Context, Result};
use ferrex_client_core::feature::{FeatureMethod, FeatureRequest};
use ferrex_model::image::ImageQuery;
use log::info;
use reqwest::{Client, RequestBuilder, StatusCode};
use rkyv::util::AlignedVec;
use serde::{Serialize, de::DeserializeOwned};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};

use crate::services::api::{FilmReply, ImageFetchResult};

use crate::auth::SetupStatus;

#[derive(Serialize)]
struct CollectionEditRead<'a, T> {
    #[serde(flatten)]
    request: &'a T,
    mode: &'static str,
}

/// An HTTP failure whose status remains available to session recovery callers.
#[derive(Debug)]
pub struct HttpStatusError {
    pub status: StatusCode,
    pub detail: String,
}

impl std::fmt::Display for HttpStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Request failed with status {}: {}",
            self.status, self.detail
        )
    }
}

impl std::error::Error for HttpStatusError {}

/// Callback for token refresh, receiving the access token rejected by the server.
pub type RefreshTokenCallback = Arc<
    parking_lot::RwLock<
        Option<
            Arc<
                dyn Fn(
                        String,
                    ) -> std::pin::Pin<
                        Box<
                            dyn std::future::Future<Output = Result<AuthToken>>
                                + Send,
                        >,
                    > + Send
                    + Sync,
            >,
        >,
    >,
>;

pub(crate) fn decode_api_response<T>(response: ApiResponse<T>) -> Result<T> {
    let ApiResponse {
        status,
        data,
        error,
        message,
    } = response;

    if status != "success" || error.is_some() {
        let detail = error.or(message).unwrap_or_else(|| {
            format!("Server returned API status '{status}'")
        });
        return Err(anyhow::anyhow!(detail));
    }

    data.ok_or_else(|| anyhow::anyhow!("Empty response from server"))
}

/// What a request outside the connection lifecycle saw, for the lifecycle
/// (D6). Each names the lifecycle epoch current when the request was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionSignal {
    /// A 401 answered the current token.
    Unauthorized {
        /// The lifecycle epoch.
        epoch: u64,
        /// The token's publication ([`ApiClient::token_revision`]).
        token: u64,
    },
    /// No answer arrived.
    Unreachable {
        /// The lifecycle epoch.
        epoch: u64,
    },
}

/// How a server stream outside the connection lifecycle ended (D6). No
/// stream retries on its own timer: it reports this and ends, and the host
/// runs it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamEnd {
    /// No answer, a transient one (408, 429, 5xx), or the server closed the
    /// stream.
    Unreachable,
    /// A 401 on the token the stream was opened with, still the current one.
    Unauthorized,
    /// Any other refusal or local failure: nothing for the lifecycle to check.
    Refused,
}

/// Whether a request that gets no answer reports [`ConnectionSignal::Unreachable`]
/// (D6). Image bytes and the image manifest do not, as on Android: the image
/// loader retries them on its own, and a missing image says nothing about
/// the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reachability {
    Evidence,
    Quiet,
}

/// A proxy answers at once for a server that is away. Ours names its run in
/// every answer, so a gateway error without the name is an outage as well.
fn for_an_absent_server(response: &reqwest::Response) -> bool {
    matches!(response.status().as_u16(), 502..=504)
        && !response.headers().contains_key("x-ferrex-boot")
}

type ContentAccessReceipt = crate::content_access::ContentAccessReceipt;

#[derive(Default)]
struct AccessPublication {
    current: Option<(u64, ContentAccessReceipt)>,
    first_home: Option<FirstHomeOffer>,
    story_disabled: Option<u64>,
    story_tools: Option<u64>,
}

impl AccessPublication {
    fn receipt(&self, generation: u64) -> Option<&ContentAccessReceipt> {
        let (login, receipt) = self.current.as_ref()?;
        (*login == generation
            && receipt.is_current(crate::content_access::now()))
        .then_some(receipt)
    }
}

/// One optional protocol answer for the exact verification response. It
/// cannot authorize a read. Only the lifecycle publishes a usable receipt.
struct FirstHomeOffer {
    generation: u64,
    snapshot: ferrex_core::domain::content_access::ContentAccessSnapshot,
    home: HomeServiceCapabilities,
}

/// API client with authentication support
#[derive(Clone)]
pub struct ApiClient {
    pub(crate) client: Client,
    /// Reuse the endpoint's no-redirect pool for media cards, home and
    /// catalog reads. Each capture still fences its own login generation.
    native_http: Client,
    /// Shared by every captured personal lineage, so reads reuse one pool.
    /// The lineage's generation/owner fence, not this client, gates sends.
    personal_http: Client,
    base_url: String,
    scope_key: String,
    expected_server_id: Option<uuid::Uuid>,
    api_version: String,
    token_store: Arc<RwLock<Option<AuthToken>>>,
    refresh_callback: RefreshTokenCallback,
    refresh_gate: Arc<Mutex<()>>,
    session_generation: Arc<AtomicU64>,
    /// The connection lifecycle's verified receipt and the login it was
    /// verified for (D6). Every other reader of content access takes it here.
    verified: Arc<parking_lot::RwLock<AccessPublication>>,
    /// The connection lifecycle's epoch, stamped on every signal below.
    connection_epoch: Arc<AtomicU64>,
    /// Counts token publications: a 401 report names the token it answered.
    token_revision: Arc<AtomicU64>,
    /// 401s on the current token and requests that got no answer (D6).
    signals: tokio::sync::broadcast::Sender<ConnectionSignal>,
    companion_epoch: Arc<AtomicU64>,
    retired: Arc<AtomicBool>,
    pub(crate) index_capabilities: crate::capability_memo::CapabilityMemo<
        ferrex_core::api::types::catalog_indices::CatalogIndicesCapabilities,
    >,
    pub(crate) guide_capabilities: crate::capability_memo::CapabilityMemo<
        ferrex_core::api::types::channels::ChannelCapabilities,
    >,
}

/// Process-local login capture. No credentials or caller-supplied identity.
#[derive(Clone)]
pub(crate) struct NativeLineage {
    generation: u64,
    owner: Arc<AtomicU64>,
    pub(crate) client: Client,
}
impl NativeLineage {
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.generation == other.generation
            && Arc::ptr_eq(&self.owner, &other.owner)
    }
}

impl std::fmt::Debug for ApiClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiClient")
            .field("server_identity", &self.scope_key)
            .field("api_version", &self.api_version)
            .field(
                "has_token",
                &self
                    .token_store
                    .try_read()
                    .map(|t| t.is_some())
                    .unwrap_or(false),
            )
            .finish()
    }
}

impl ApiClient {
    /// Create a new API client
    pub fn new(base_url: String) -> Self {
        Self::build_for_route(base_url, false)
            .expect("Failed to create HTTP client")
    }

    fn build_for_route(base_url: String, direct: bool) -> Result<Self> {
        // Normalize the provided base URL so we don't trip over missing schemes
        // Rationale: many users will provide "localhost:3000" which reqwest rejects.
        // We add http:// if missing and trim a trailing slash to prevent double slashes.
        fn normalize(raw: String) -> String {
            let original = raw.clone();
            let trimmed = raw.trim().trim_end_matches('/').to_string();
            let with_scheme = if trimmed.starts_with("http://")
                || trimmed.starts_with("https://")
            {
                trimmed
            } else {
                format!("http://{}", trimmed)
            };
            let mut normalized = with_scheme.trim_end_matches('/').to_string();

            // Back-compat: if a user pastes an API base like `http://host:port/api/v1`,
            // strip the version suffix so callers can pass `/api/v1/...` and `/api/v2/...`.
            for suffix in ["/api/v1", "/api/v2"] {
                if normalized.ends_with(suffix) {
                    normalized.truncate(normalized.len() - suffix.len());
                    normalized = normalized.trim_end_matches('/').to_string();
                    break;
                }
            }
            if normalized != original {
                log::warn!(
                    "[ApiClient] Normalized base URL from '{}' to '{}'",
                    diagnostic_endpoint(&original),
                    diagnostic_endpoint(&normalized)
                );
            }
            normalized
        }

        let base_url = normalize(base_url);
        let builder = || {
            let client = Client::builder().timeout(Duration::from_secs(30));
            if direct {
                // Keep the process-owned loopback route off system proxies.
                // Playback and control sockets share this listener.
                client.no_proxy().pool_max_idle_per_host(8)
            } else {
                client.danger_accept_invalid_certs(cfg!(debug_assertions))
            }
        };
        let native_http = builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        // Only ordinary, non-development API requests follow redirects.
        let client = if direct || cfg!(debug_assertions) {
            native_http.clone()
        } else {
            builder().build()?
        };
        let personal_http = builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()?;

        info!(
            "[ApiClient] Creating new API client with base URL: {}",
            diagnostic_endpoint(&base_url)
        );

        Ok(Self {
            client,
            native_http,
            personal_http,
            scope_key: Self::normalize_scope(&base_url)
                .unwrap_or_else(|_| base_url.clone()),
            expected_server_id: None,
            base_url,
            api_version: "v1".to_string(),
            token_store: Arc::new(RwLock::new(None)),
            refresh_callback: Arc::new(parking_lot::RwLock::new(None)),
            refresh_gate: Arc::new(Mutex::new(())),
            session_generation: Arc::new(AtomicU64::new(0)),
            verified: Default::default(),
            connection_epoch: Arc::new(AtomicU64::new(0)),
            token_revision: Arc::new(AtomicU64::new(0)),
            signals: tokio::sync::broadcast::channel(64).0,
            companion_epoch: Arc::new(AtomicU64::new(0)),
            retired: Arc::new(AtomicBool::new(false)),
            index_capabilities: Default::default(),
            guide_capabilities: Default::default(),
        })
    }

    /// Bind immutable HTTP routing to a durable profile. The direct connector
    /// verifies the key and database UUID before forwarding any HTTP credential.
    pub fn for_profile(
        profile: &crate::ServerProfile,
        route: String,
    ) -> Result<Self> {
        let route = Self::normalize_endpoint(&route)?;
        let scope = profile.identity_key()?;
        match profile {
            crate::ServerProfile::Http { .. } => anyhow::ensure!(
                route == scope,
                "HTTP route does not match the selected server"
            ),
            crate::ServerProfile::Direct { .. } => {
                let url = reqwest::Url::parse(&route)?;
                anyhow::ensure!(
                    url.scheme() == "http"
                        && url.host_str() == Some("127.0.0.1")
                        && url.port().is_some()
                        && url
                            .path()
                            .strip_prefix("/__ferrex_connect/")
                            .is_some_and(|secret| secret.len() == 43
                                && secret
                                    .bytes()
                                    .all(|b| b.is_ascii_alphanumeric()
                                        || b == b'-'
                                        || b == b'_')),
                    "direct profile requires its process-owned loopback bridge"
                );
            }
        }
        let mut client = Self::build_for_route(
            route,
            profile.expected_server_id().is_some(),
        )?;
        client.scope_key = scope;
        client.expected_server_id = profile.expected_server_id();
        Ok(client)
    }

    /// The direct facade strips this marker from peer responses, including
    /// upstream 502s. A conventional server cannot supply route evidence.
    pub fn direct_transport_failed(
        &self,
        response: &reqwest::Response,
    ) -> bool {
        self.expected_server_id.is_some()
            && response.status() == StatusCode::BAD_GATEWAY
            && response
                .headers()
                .get("x-ferrex-direct-unavailable")
                .is_some_and(|value| value == "1")
    }

    /// Sign-in commands carry their own proofs and must never be replayed
    /// automatically, forwarded to another origin or given a bearer token.
    pub fn tv_sign_in_request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> reqwest::RequestBuilder {
        self.personal_http.request(method, self.build_url(path))
    }

    /// The server in a saved direct link is authoritative during sign-in.
    pub fn matches_server(&self, server: uuid::Uuid) -> bool {
        !server.is_nil()
            && self.expected_server_id.is_none_or(|id| id == server)
    }

    /// Durable server namespace for credentials, caches and saved operations.
    pub fn scope_key(&self) -> &str {
        &self.scope_key
    }

    pub fn normalize_scope(input: &str) -> Result<String> {
        ferrex_model::connection::normalize_identity(input)
    }

    pub fn normalize_profile(input: &str) -> Result<String> {
        crate::ServerProfile::parse(input)?.saved_endpoint()
    }

    /// Capture the companion epoch before the returned future can be queued.
    /// Token and all session identity are read under their publication lock.
    pub fn companion_session(
        &self,
    ) -> impl std::future::Future<
        Output = std::result::Result<
            crate::companion::CompanionSession,
            crate::companion::CompanionError,
        >,
    > + Send
    + 'static {
        let epoch = self.companion_epoch.load(Ordering::SeqCst);
        let client = self.clone();
        async move {
            let token = client.token_store.read().await;
            crate::companion::CompanionSession::capture(
                client.base_url.clone(),
                client.scope_key.clone(),
                if client.is_retired() {
                    None
                } else {
                    token.as_ref()
                },
                client.companion_epoch.clone(),
                epoch,
            )
        }
    }

    /// Fence retained companion work before the shell switches server/client.
    /// Login/logout/refresh publication also invokes this fence automatically.
    pub fn invalidate_companion_sessions(&self) {
        self.companion_epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// Permanently revoke this endpoint instance and all retained transports.
    /// Construct the replacement only through the ordinary application factory.
    pub fn retire_endpoint(&self) {
        self.retired.store(true, Ordering::SeqCst);
        self.verified.write().first_home = None;
        self.session_generation.fetch_add(1, Ordering::SeqCst);
        self.invalidate_companion_sessions();
    }

    pub fn is_retired(&self) -> bool {
        self.retired.load(Ordering::SeqCst)
    }

    /// Validate a user-selected origin without accepting credentials in its URL.
    pub fn normalize_endpoint(input: &str) -> Result<String> {
        ferrex_model::connection::normalize_http_endpoint(input)
    }

    // Capture outside an async body: polling later must never recapture login.
    pub(crate) fn capture_native_lineage(
        &self,
    ) -> std::result::Result<NativeLineage, crate::history::HistoryError> {
        Ok(NativeLineage {
            generation: self.session_generation.load(Ordering::SeqCst),
            owner: self.session_generation.clone(),
            client: self.native_http.clone(),
        })
    }

    pub(crate) fn check_native_lineage(
        &self,
        lineage: &NativeLineage,
        delivery: crate::history::Delivery,
    ) -> std::result::Result<(), crate::history::HistoryError> {
        if self.is_retired()
            || !Arc::ptr_eq(&self.session_generation, &lineage.owner)
            || self.session_generation.load(Ordering::SeqCst)
                != lineage.generation
        {
            return Err(crate::history::HistoryError::new(
                crate::history::HistoryFailure::IdentityChanged,
                delivery,
            ));
        }
        Ok(())
    }

    /// Personal commands retain their prepared identity across explicit retries;
    /// the transport must never replay them internally, including protocol retries.
    pub(crate) fn capture_personal_lineage(
        &self,
    ) -> std::result::Result<NativeLineage, crate::history::HistoryError> {
        Ok(NativeLineage {
            generation: self.session_generation.load(Ordering::SeqCst),
            owner: self.session_generation.clone(),
            client: self.personal_http.clone(),
        })
    }

    /// Captured personal transport. No redirect, token-refresh replay or
    /// mutation retry; callers retain the exact prepared command themselves.
    pub(crate) async fn personal_request<T: DeserializeOwned>(
        &self,
        lineage: &NativeLineage,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&[u8]>,
        mutation: bool,
    ) -> crate::channels::PersonalResult<T> {
        self.personal_request_bounded(
            lineage,
            method,
            path,
            query,
            body,
            mutation,
            1024 * 1024,
        )
        .await
    }

    pub(crate) async fn personal_request_bounded<T: DeserializeOwned>(
        &self,
        lineage: &NativeLineage,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&[u8]>,
        mutation: bool,
        response_limit: usize,
    ) -> crate::channels::PersonalResult<T> {
        use crate::channels::{PersonalChannelError, PersonalDelivery};
        self.personal_optional(
            lineage,
            method,
            path,
            query,
            body,
            mutation,
            response_limit,
        )
        .await?
        .ok_or_else(|| {
            PersonalChannelError::protocol(if mutation {
                PersonalDelivery::Uncertain
            } else {
                PersonalDelivery::ReadOnly
            })
        })
    }

    /// Endpoints that explicitly allow an empty 204. The strict wrapper
    /// above still requires a complete envelope for every ordinary receipt.
    pub(crate) async fn personal_optional<T: DeserializeOwned>(
        &self,
        lineage: &NativeLineage,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&[u8]>,
        mutation: bool,
        response_limit: usize,
    ) -> crate::channels::PersonalResult<Option<T>> {
        use crate::channels::{
            PersonalChannelCode, PersonalChannelError, PersonalDelivery,
        };
        let after_dispatch = if mutation {
            PersonalDelivery::Uncertain
        } else {
            PersonalDelivery::ReadOnly
        };
        let failure = |code, delivery, status| PersonalChannelError {
            code,
            delivery,
            status,

            message: None,
        };
        let current = || {
            self.check_native_lineage(
                lineage,
                crate::history::Delivery::NotDispatched,
            )
            .is_ok()
        };
        let store = self.token_store.read().await;
        if !current() {
            return Err(failure(
                PersonalChannelCode::Authentication,
                PersonalDelivery::NotDispatched,
                None,
            ));
        }
        let token = store.as_ref().ok_or_else(|| {
            failure(
                PersonalChannelCode::Authentication,
                PersonalDelivery::NotDispatched,
                None,
            )
        })?;
        let mut builder = lineage
            .client
            .request(method, self.build_url(path))
            .query(query)
            .bearer_auth(&token.access_token);
        // Earlier servers reject unfamiliar query parameters. A header
        // keeps this source-aware projection optional in both directions.
        if path == ferrex_core::api::routes::v1::home::ROOT
            && query
                .iter()
                .any(|(k, v)| *k == "sources_version" && v == "2")
        {
            builder = builder.header(
                ferrex_core::api::types::home::COLLECTION_MEDIA_HEADER,
                "1",
            );
        }
        // A cold-started local discovery provider has a 180 second deadline.
        if path == ferrex_core::api::routes::v1::channels::BUILD {
            builder = builder.timeout(Duration::from_secs(195));
        }
        if let Some(bytes) = body {
            if bytes.len() > 1024 * 1024 {
                return Err(PersonalChannelError::protocol(
                    PersonalDelivery::NotDispatched,
                ));
            }
            builder = builder
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(bytes.to_vec());
        }
        let request = builder.build().map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
        })?;
        let send = lineage.client.execute(request);
        drop(store);
        let mut response = send.await.map_err(|_| {
            failure(PersonalChannelCode::Transport, after_dispatch, None)
        })?;
        if !current() {
            return Err(failure(
                PersonalChannelCode::Authentication,
                after_dispatch,
                None,
            ));
        }
        let status = response.status();
        let limit = if status.is_success() {
            response_limit.min(32 * 1024 * 1024)
        } else {
            8192
        };
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| {
            failure(
                PersonalChannelCode::Transport,
                after_dispatch,
                Some(status.as_u16()),
            )
        })? {
            if bytes.len().saturating_add(chunk.len()) > limit {
                return Err(PersonalChannelError::protocol(after_dispatch));
            }
            bytes.extend_from_slice(&chunk);
        }
        if !current() {
            return Err(failure(
                PersonalChannelCode::Authentication,
                after_dispatch,
                Some(status.as_u16()),
            ));
        }
        if !status.is_success() {
            let payload: serde_json::Value = serde_json::from_slice(&bytes)
                .unwrap_or(serde_json::Value::Null);
            if let Some(code) = payload
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(serde_json::Value::as_str)
            {
                // The reviewed runtime envelope explicitly states delivery.
                // Require its matching status as well; legacy codes and human
                // wording alone still cannot establish a no-commit result.
                let rejected = (status.is_client_error()
                    || status == reqwest::StatusCode::SERVICE_UNAVAILABLE
                        && matches!(code, "channel_retry" | "watch_retry"))
                    && payload
                        .pointer("/error/status")
                        .and_then(serde_json::Value::as_u64)
                        == Some(u64::from(status.as_u16()))
                    && payload
                        .pointer("/error/delivery")
                        .and_then(serde_json::Value::as_str)
                        == Some("rejected");
                let mut error = PersonalChannelError::from_server_code(
                    code,
                    status.as_u16(),
                    mutation,
                    rejected,
                );
                error.message = payload
                    .pointer("/error/message")
                    .and_then(serde_json::Value::as_str)
                    .filter(|message| !message.is_empty())
                    .map(|message| message.chars().take(1024).collect());
                log::warn!(
                    "Channel request failed: code={code}, status={}, delivery={:?}, message={:?}",
                    status.as_u16(),
                    error.delivery,
                    error.message
                );
                return Err(error);
            }
            let code = match status.as_u16() {
                401 => PersonalChannelCode::Authentication,
                403 => PersonalChannelCode::AccessDenied,
                _ => PersonalChannelCode::Protocol,
            };
            return Err(failure(code, after_dispatch, Some(status.as_u16())));
        }
        if status == reqwest::StatusCode::NO_CONTENT && bytes.is_empty() {
            return Ok(None);
        }
        let envelope: ApiResponse<T> = serde_json::from_slice(&bytes)
            .map_err(|_| PersonalChannelError::protocol(after_dispatch))?;
        let result = decode_api_response(envelope)
            .map_err(|_| PersonalChannelError::protocol(after_dispatch))?;
        if !current() {
            return Err(failure(
                PersonalChannelCode::Authentication,
                after_dispatch,
                Some(status.as_u16()),
            ));
        }
        Ok(Some(result))
    }

    /// Isolated no-redirect JSON transport; unrelated endpoint semantics stay intact.
    pub(crate) async fn native_request<T: DeserializeOwned>(
        &self,
        lineage: &NativeLineage,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&[u8]>,
        mutation: bool,
    ) -> std::result::Result<T, crate::history::HistoryError> {
        self.native_request_bounded(
            lineage,
            method,
            path,
            query,
            body,
            mutation,
            1024 * 1024,
        )
        .await
    }

    pub(crate) async fn native_request_bounded<T: DeserializeOwned>(
        &self,
        lineage: &NativeLineage,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&[u8]>,
        mutation: bool,
        response_limit: usize,
    ) -> std::result::Result<T, crate::history::HistoryError> {
        self.native_request_body(
            lineage,
            method,
            path,
            query,
            body,
            mutation,
            response_limit,
            "application/json",
        )
        .await
    }

    pub(crate) async fn native_request_body<T: DeserializeOwned>(
        &self,
        lineage: &NativeLineage,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&[u8]>,
        mutation: bool,
        response_limit: usize,
        content_type: &'static str,
    ) -> std::result::Result<T, crate::history::HistoryError> {
        use crate::history::{Delivery, HistoryError, HistoryFailure};
        let after_dispatch = if mutation {
            Delivery::Uncertain
        } else {
            Delivery::ReadOnly
        };
        let delete = method == reqwest::Method::DELETE;
        let bytes = self
            .native_request_bytes(
                lineage,
                method,
                path,
                query,
                body,
                mutation,
                response_limit,
                content_type,
                &[],
            )
            .await?;
        let envelope: ApiResponse<T> =
            serde_json::from_slice(&bytes).map_err(|_| {
                HistoryError::new(HistoryFailure::Protocol, after_dispatch)
            })?;
        // Successful DELETE envelopes may intentionally carry JSON null.
        if delete
            && envelope.status == "success"
            && envelope.error.is_none()
            && envelope.data.is_none()
        {
            return serde_json::from_slice(b"null").map_err(|_| {
                HistoryError::new(HistoryFailure::Protocol, after_dispatch)
            });
        }
        let result = decode_api_response(envelope).map_err(|_| {
            HistoryError::new(HistoryFailure::Protocol, after_dispatch)
        })?;
        self.check_native_lineage(lineage, after_dispatch)?;
        Ok(result)
    }

    /// The native transport's successful response body, with extra headers.
    pub(crate) async fn native_request_bytes(
        &self,
        lineage: &NativeLineage,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&[u8]>,
        mutation: bool,
        response_limit: usize,
        content_type: &'static str,
        headers: &[(&'static str, String)],
    ) -> std::result::Result<Vec<u8>, crate::history::HistoryError> {
        self.native_response_with_refresh(
            lineage,
            method,
            path,
            query,
            body,
            mutation,
            response_limit,
            content_type,
            headers,
            true,
        )
        .await
        .map(|(_, _, bytes)| bytes)
    }

    /// Capture the token and its generation under one lock. The caller
    /// supplies a path generated from a checked catalog plan only.
    pub(crate) async fn catalog_get(
        &self,
        lineage: &NativeLineage,
        path: &str,
    ) -> std::result::Result<
        reqwest::RequestBuilder,
        crate::history::HistoryError,
    > {
        self.catalog_request(lineage, reqwest::Method::GET, path)
            .await
    }

    pub(crate) async fn catalog_request(
        &self,
        lineage: &NativeLineage,
        method: reqwest::Method,
        path: &str,
    ) -> std::result::Result<
        reqwest::RequestBuilder,
        crate::history::HistoryError,
    > {
        use crate::history::{Delivery, HistoryError, HistoryFailure};
        let store = self.token_store.read().await;
        self.check_native_lineage(lineage, Delivery::NotDispatched)?;
        let token = store.as_ref().ok_or_else(|| {
            HistoryError::local(HistoryFailure::Reauthentication)
        })?;
        // A PIN session may view previously played scenes. Consent and
        // complete edits (which can include unseen material) require a full
        // login. Recheck under the same lock that supplies the bearer.
        use ferrex_core::{
            api::routes::v1::story,
            domain::users::auth::domain::value_objects::SessionScope,
        };
        if token.scope != SessionScope::Full
            && (path == story::SETTINGS || path.starts_with(story::EDITS))
        {
            return Err(HistoryError::local(HistoryFailure::AccessDenied));
        }
        Ok(lineage
            .client
            .request(method, self.build_url(path))
            .bearer_auth(&token.access_token))
    }

    /// Older servers have no switch. A hint only applies to this login.
    pub fn story_supported(&self) -> bool {
        let generation = self.session_generation.load(Ordering::SeqCst);
        self.verified.read().story_disabled != Some(generation)
    }

    /// A positive, session-bound signal from a server with player tools.
    pub fn story_tools_supported(&self) -> bool {
        let generation = self.session_generation.load(Ordering::SeqCst);
        let lease = self.verified.read();
        lease.story_tools == Some(generation)
            && lease.story_disabled != Some(generation)
    }

    /// UI hint only. The send path checks scope again at dispatch.
    pub fn story_management_allowed(&self) -> bool {
        use ferrex_core::domain::users::auth::domain::value_objects::SessionScope;
        self.story_supported()
            && !self.is_retired()
            && self.token_store.try_read().is_ok_and(|store| {
                store
                    .as_ref()
                    .is_some_and(|token| token.scope == SessionScope::Full)
            })
    }

    /// A protocol may prohibit automatic replay even on token rotation.
    pub(crate) async fn native_response_with_refresh(
        &self,
        lineage: &NativeLineage,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&[u8]>,
        mutation: bool,
        response_limit: usize,
        content_type: &'static str,
        headers: &[(&'static str, String)],
        refresh: bool,
    ) -> std::result::Result<
        (StatusCode, reqwest::header::HeaderMap, Vec<u8>),
        crate::history::HistoryError,
    > {
        use crate::history::{Delivery, HistoryError, HistoryFailure};
        let after_dispatch = if mutation {
            Delivery::Uncertain
        } else {
            Delivery::ReadOnly
        };
        let epoch = self.connection_epoch.load(Ordering::SeqCst);
        for attempt in 0..2 {
            // Token and generation publication share this lock. The request owns
            // this bearer afterward, even if logout occurs before execute polls.
            let store = self.token_store.read().await;
            let before_dispatch = if attempt == 0 {
                Delivery::NotDispatched
            } else if mutation {
                Delivery::Rejected
            } else {
                Delivery::ReadOnly
            };
            self.check_native_lineage(lineage, before_dispatch)?;
            let token = store.as_ref().ok_or_else(|| {
                HistoryError::new(
                    HistoryFailure::Reauthentication,
                    before_dispatch,
                )
            })?;
            let access = token.access_token.clone();
            let revision = self.token_revision.load(Ordering::SeqCst);
            let mut builder = lineage
                .client
                .request(method.clone(), self.build_url(path))
                .bearer_auth(&access)
                .header("Accept", "application/json")
                .query(query);
            for (name, value) in headers {
                builder = builder.header(*name, value);
            }
            if let Some(body) = body {
                builder = builder
                    .header("Content-Type", content_type)
                    .body(body.to_vec());
            }
            let request = builder.build().map_err(|_| {
                HistoryError::local(HistoryFailure::InvalidRequest)
            })?;
            drop(store);
            let mut response =
                lineage.client.execute(request).await.map_err(|_| {
                    self.signal(ConnectionSignal::Unreachable { epoch });
                    HistoryError::new(
                        HistoryFailure::Unavailable,
                        after_dispatch,
                    )
                })?;
            if for_an_absent_server(&response) {
                self.signal(ConnectionSignal::Unreachable { epoch });
            }
            self.check_native_lineage(lineage, after_dispatch)?;
            if refresh
                && response.status() == StatusCode::UNAUTHORIZED
                && attempt == 0
            {
                let _gate = self.refresh_gate.lock().await;
                self.check_native_lineage(
                    lineage,
                    if mutation {
                        Delivery::Rejected
                    } else {
                        Delivery::ReadOnly
                    },
                )?;
                let store = self.token_store.read().await;
                self.check_native_lineage(
                    lineage,
                    if mutation {
                        Delivery::Rejected
                    } else {
                        Delivery::ReadOnly
                    },
                )?;
                let unchanged =
                    store.as_ref().is_some_and(|t| t.access_token == access);
                drop(store);
                if unchanged {
                    self.signal(ConnectionSignal::Unauthorized {
                        epoch,
                        token: revision,
                    });
                    let callback = self.refresh_callback.read().clone();
                    if let Some(callback) = callback {
                        let refreshed = callback(access).await;
                        self.check_native_lineage(
                            lineage,
                            if mutation {
                                Delivery::Rejected
                            } else {
                                Delivery::ReadOnly
                            },
                        )?;
                        if refreshed.is_err() {
                            return Err(HistoryError::http(401, mutation, &[]));
                        }
                    } else {
                        return Err(HistoryError::http(401, mutation, &[]));
                    }
                }
                // Callback owns token publication. Never publish its return here.
                continue;
            }
            let status = response.status();
            let limit = if status.is_success() {
                response_limit.min(32 * 1024 * 1024)
            } else {
                8192
            };
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| {
                HistoryError::new(HistoryFailure::Unavailable, after_dispatch)
            })? {
                if bytes.len() + chunk.len() > limit {
                    return Err(HistoryError::new(
                        HistoryFailure::Protocol,
                        after_dispatch,
                    ));
                }
                bytes.extend_from_slice(&chunk);
            }
            self.check_native_lineage(lineage, after_dispatch)?;
            if !status.is_success() {
                return Err(HistoryError::http(
                    status.as_u16(),
                    mutation,
                    &bytes,
                ));
            }
            return Ok((status, std::mem::take(response.headers_mut()), bytes));
        }
        unreachable!("second response is terminal")
    }

    fn rkyv_timeout_for_url(url: &str) -> Duration {
        // The rkyv "snapshot" endpoints can be very large (libraries + media),
        // and can legitimately take longer than the default reqwest client
        // timeout under real-world libraries and slower disks/DBs.
        //
        // The regression observed in 2025-12-15 logs is consistent with the
        // global 30s client timeout being too low for `/api/v1/libraries`.
        //
        // Keep typical rkyv endpoints snappy, but allow library snapshots to
        // complete without spurious timeouts.
        let default = Duration::from_secs(30);
        let long_snapshot = Duration::from_secs(180);

        let Ok(parsed) = reqwest::Url::parse(url) else {
            return default;
        };
        let path = parsed.path();

        // Libraries collection snapshot: `/api/v1/libraries`
        if path.ends_with("/api/v1/libraries") {
            return long_snapshot;
        }

        // Per-library media snapshot: `/api/v1/libraries/{id}/media`
        if path.contains("/api/v1/libraries/") && path.ends_with("/media") {
            return long_snapshot;
        }

        // Movie batch snapshots can also be large, especially the bundle endpoint:
        // `/api/v1/libraries/{id}/movie-batches`.
        if path.contains("/api/v1/libraries/")
            && path.contains("/movie-batches")
        {
            return long_snapshot;
        }

        default
    }

    /// Build a versioned API URL
    pub fn build_url(&self, path: impl AsRef<str>) -> String {
        let p = path.as_ref();
        if p.starts_with("http://") || p.starts_with("https://") {
            return p.to_string();
        }

        // If the caller provides an absolute API path (e.g. `/api/v1/...` or `/api/v2/...`),
        // treat it as already versioned and do not prepend `api_version`.
        let path = p.trim_start_matches('/');
        if path.starts_with("api/") {
            format!("{}/{}", self.base_url, path)
        } else {
            format!("{}/api/{}/{}", self.base_url, self.api_version, path)
        }
    }

    /// Get the base URL
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Access the underlying HTTP client for API calls that need custom headers.
    pub fn http_client(&self) -> &Client {
        &self.client
    }

    /// Set the authentication token
    pub async fn set_token(&self, token: Option<AuthToken>) {
        let mut store = self.token_store.write().await;
        self.session_generation.fetch_add(1, Ordering::SeqCst);
        self.token_revision.fetch_add(1, Ordering::SeqCst);
        self.invalidate_companion_sessions();
        self.index_capabilities.invalidate();
        self.guide_capabilities.invalidate();
        self.verified.write().first_home = None;
        *store = if self.is_retired() { None } else { token };
    }

    /// Publish a rotation after the session owner has fenced it against logout.
    pub async fn set_refreshed_token(&self, token: AuthToken) {
        let mut store = self.token_store.write().await;
        self.token_revision.fetch_add(1, Ordering::SeqCst);
        self.invalidate_companion_sessions();
        *store = if self.is_retired() { None } else { Some(token) };
    }

    /// Get the current authentication token
    pub async fn get_token(&self) -> Option<AuthToken> {
        let token = self.token_store.read().await;
        if self.is_retired() {
            None
        } else {
            token.clone()
        }
    }

    /// Set the token refresh callback. Registration completes before returning.
    pub async fn set_refresh_callback<F, Fut>(&self, callback: F)
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<AuthToken>> + Send + 'static,
    {
        self.initialize_refresh_callback(callback);
    }

    /// Register recovery synchronously so constructors expose a ready client.
    pub fn initialize_refresh_callback<F, Fut>(&self, callback: F)
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<AuthToken>> + Send + 'static,
    {
        let callback = Arc::new(
            move |expected| -> std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<AuthToken>> + Send>,
            > { Box::pin(callback(expected)) },
        );
        // This slot is held only for replacement/cloning, never across await.
        *self.refresh_callback.write() = Some(callback);
    }

    /// Build a request with authentication headers
    pub async fn build_request(
        &self,
        builder: RequestBuilder,
    ) -> RequestBuilder {
        if let Some(token) = self.get_token().await.as_ref() {
            let mut headers = reqwest::header::HeaderMap::new();
            match format!("Bearer {}", token.access_token).parse() {
                Ok(value) => {
                    headers.insert(reqwest::header::AUTHORIZATION, value);
                    builder.headers(headers)
                }
                // Preserve reqwest's invalid-header error rather than panic.
                Err(_) => builder.bearer_auth(&token.access_token),
            }
        } else {
            builder
        }
    }

    /// Build a request WITHOUT authentication headers (for public endpoints)
    fn build_public_request(&self, builder: RequestBuilder) -> RequestBuilder {
        builder
    }

    /// Send once and recover only an authenticated 401, with one bounded retry.
    /// The callback owns publishing tokens and invalidating rejected sessions.
    async fn send_authenticated(
        &self,
        builder: RequestBuilder,
    ) -> Result<reqwest::Response> {
        self.send_reporting(builder, Reachability::Evidence).await
    }

    /// [`Self::send_authenticated`], saying whether a request that gets no
    /// answer is reachability evidence for the connection lifecycle (D6).
    async fn send_reporting(
        &self,
        builder: RequestBuilder,
        reachability: Reachability,
    ) -> Result<reqwest::Response> {
        self.ensure_session_generation(
            self.session_generation.load(Ordering::SeqCst),
        )?;
        let request = builder.build()?;
        let failed_header = request
            .headers()
            .get(reqwest::header::AUTHORIZATION)
            .cloned();
        let store = self.token_store.read().await;
        let generation = self.session_generation.load(Ordering::SeqCst);
        let revision = self.token_revision.load(Ordering::SeqCst);
        let epoch = self.connection_epoch.load(Ordering::SeqCst);
        // A caller may supply an already-built request from an older session.
        // Its lineage is unknown unless its bearer still matches the store.
        let known_session = store.as_ref().is_some_and(|token| {
            failed_header.as_ref().and_then(|value| value.to_str().ok())
                == Some(format!("Bearer {}", token.access_token).as_str())
        });
        drop(store);
        let retry = request.try_clone();
        let response = match self.client.execute(request).await {
            Ok(response) => response,
            Err(error) => {
                if reachability == Reachability::Evidence {
                    self.signal(ConnectionSignal::Unreachable { epoch });
                }
                return Err(error.without_url().into());
            }
        };
        if reachability == Reachability::Evidence
            && for_an_absent_server(&response)
        {
            self.signal(ConnectionSignal::Unreachable { epoch });
        }
        if response.status().is_success()
            && ((failed_header.is_some() && !known_session)
                || generation != self.session_generation.load(Ordering::SeqCst))
        {
            anyhow::bail!("Account changed during request");
        }
        if response.status() != StatusCode::UNAUTHORIZED || !known_session {
            return Ok(response);
        }
        let Some(mut retry) = retry else {
            return Ok(response);
        };

        // Recheck after acquiring the gate: another failed request may already
        // have refreshed this token while we waited for its HTTP response.
        let refresh_guard = self.refresh_gate.lock().await;
        if generation != self.session_generation.load(Ordering::SeqCst) {
            return Ok(response);
        }
        let current = self.get_auth_header().await;
        if current.as_deref()
            == failed_header.as_ref().and_then(|v| v.to_str().ok())
        {
            self.signal(ConnectionSignal::Unauthorized {
                epoch,
                token: revision,
            });
            let callback = self.refresh_callback.read().clone();
            let Some(callback) = callback else {
                return Ok(response);
            };
            let expected = failed_header
                .as_ref()
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.strip_prefix("Bearer "))
                .ok_or_else(|| {
                    anyhow::anyhow!("Unsupported authentication header")
                })?;
            callback(expected.to_owned())
                .await
                .context("Session refresh failed")?;
        }
        // Never publish the returned token here: logout or a different login may
        // have superseded the callback. Only its fenced publication is valid.
        let store = self.token_store.read().await;
        if generation != self.session_generation.load(Ordering::SeqCst) {
            return Ok(response);
        }
        let Some(token) = store.as_ref() else {
            return Ok(response);
        };
        let current = format!("Bearer {}", token.access_token);
        retry
            .headers_mut()
            .insert(reqwest::header::AUTHORIZATION, current.parse()?);
        drop(refresh_guard);
        let send = self.client.execute(retry);
        drop(store);
        let response = send.await.map_err(reqwest::Error::without_url)?;
        if response.status().is_success()
            && generation != self.session_generation.load(Ordering::SeqCst)
        {
            anyhow::bail!("Account changed during request");
        }
        Ok(response)
    }

    fn ensure_session_generation(&self, generation: u64) -> Result<()> {
        if self.is_retired()
            || generation != self.session_generation.load(Ordering::SeqCst)
        {
            anyhow::bail!("Account changed during response decoding");
        }
        Ok(())
    }

    /// Execute a request and decode its JSON envelope.
    async fn execute_request<T: DeserializeOwned>(
        &self,
        request: RequestBuilder,
    ) -> Result<T> {
        let generation = self.session_generation.load(Ordering::SeqCst);
        let response = self.send_authenticated(request).await?;
        let status = response.status();
        if status.is_success() {
            if status == StatusCode::NO_CONTENT {
                anyhow::bail!("Empty response from server (204 No Content)");
            }
            let payload =
                response.json().await.map_err(reqwest::Error::without_url)?;
            self.ensure_session_generation(generation)?;
            decode_api_response(payload)
        } else {
            Err(Self::response_error(response).await)
        }
    }

    async fn image_error(response: reqwest::Response) -> anyhow::Error {
        let status = response.status().as_u16();
        if matches!(status, 408 | 425 | 429 | 500..=599)
            && let Some(value) = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
            && let Some(delay) =
                value.parse::<u64>().ok().map(Duration::from_secs).or_else(
                    || {
                        let date =
                            chrono::DateTime::parse_from_rfc2822(value).ok()?;
                        Some(
                            (date.to_utc() - chrono::Utc::now())
                                .to_std()
                                .unwrap_or_default(),
                        )
                    },
                )
        {
            return ferrex_player_foundation::repository::RepositoryError::RetryAfter { status, delay }.into();
        }
        Self::response_error(response).await
    }

    async fn response_error(response: reqwest::Response) -> anyhow::Error {
        HttpStatusError {
            status: response.status(),
            detail: response
                .text()
                .await
                .unwrap_or_else(|_| "Unknown error".into()),
        }
        .into()
    }

    /// Execute a request that returns rkyv binary data
    pub async fn execute_rkyv_request(
        &self,
        request: RequestBuilder,
    ) -> Result<Vec<u8>> {
        // Add Accept header for rkyv format
        let request = request.header("Accept", "application/octet-stream");
        let generation = self.session_generation.load(Ordering::SeqCst);
        let response = self.send_authenticated(request).await?;

        match response.status() {
            StatusCode::OK => {
                // Check content type
                let content_type = response
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");

                if content_type.contains("application/octet-stream") {
                    // Return raw bytes for the caller to deserialize
                    let bytes = response
                        .bytes()
                        .await
                        .map_err(reqwest::Error::without_url)?;
                    self.ensure_session_generation(generation)?;
                    Ok(bytes.to_vec())
                } else {
                    Err(anyhow::anyhow!(
                        "Expected octet-stream response but got {}",
                        content_type
                    ))
                }
            }
            _ => Err(Self::response_error(response).await),
        }
    }

    /// Execute a request for setup status (handles different response format)
    async fn execute_setup_request(
        &self,
        request: RequestBuilder,
    ) -> Result<SetupStatus> {
        let generation = self.session_generation.load(Ordering::SeqCst);
        let response = self.send_authenticated(request).await?;

        match response.status() {
            StatusCode::OK => {
                let status: SetupStatus = response
                    .json()
                    .await
                    .map_err(reqwest::Error::without_url)?;
                self.ensure_session_generation(generation)?;
                Ok(status)
            }
            status => {
                let error_text = response
                    .text()
                    .await
                    .unwrap_or_else(|_| "Unknown error".to_string());
                Err(anyhow::anyhow!(
                    "Setup status request failed with status {}: {}",
                    status,
                    error_text
                ))
            }
        }
    }

    /// Check if initial setup is required
    pub async fn check_setup_status(&self) -> Result<bool> {
        let url = format!("{}/setup/status", self.base_url);
        let request = self.client.get(&url);
        // Don't use auth for setup status check
        let status = self.execute_setup_request(request).await?;
        Ok(status.needs_setup)
    }

    /// POST request with authentication
    pub async fn post<T: Serialize, R: DeserializeOwned>(
        &self,
        path: &str,
        body: &T,
    ) -> Result<R> {
        let url = self.build_url(path);

        let request = self.client.post(&url).json(body);
        let request = self.build_request(request).await;
        self.execute_request(request).await
    }

    /// POST request for endpoints that return 204 No Content
    pub async fn post_no_content<T: Serialize>(
        &self,
        path: &str,
        body: &T,
    ) -> Result<()> {
        let url = self.build_url(path);

        let request = self.client.post(&url).json(body);
        let request = self.build_request(request).await;

        let generation = self.session_generation.load(Ordering::SeqCst);
        let response = self.send_authenticated(request).await?;
        match response.status() {
            StatusCode::OK | StatusCode::NO_CONTENT => {
                self.ensure_session_generation(generation)
            }
            _ => Err(Self::response_error(response).await),
        }
    }

    /// GET request with authentication, returns raw rkyv bytes (structured data only)
    pub async fn get_rkyv(
        &self,
        path: &str,
        query: Option<(&str, &str)>,
    ) -> Result<AlignedVec> {
        let url = self.build_url(path);

        // Debug logging
        log::debug!("GET rkyv request to: {}", diagnostic_endpoint(&url));

        let request = self.client.get(&url);
        let request = if let Some(query) = query {
            request.query(&[query])
        } else {
            request
        };
        let request = self.build_request(request).await;

        //// Add Accept header for rkyv format
        let timeout = Self::rkyv_timeout_for_url(&url);
        if timeout > Duration::from_secs(30) {
            log::debug!(
                "[ApiClient] Using extended timeout {:?} for {}",
                timeout,
                url
            );
        }
        let request = request
            .header("Accept", "application/octet-stream")
            .timeout(timeout);

        let generation = self.session_generation.load(Ordering::SeqCst);
        let response =
            self.send_authenticated(request).await.with_context(|| {
                format!("GET rkyv {} (timeout {:?})", url, timeout)
            })?;

        match response.status() {
            StatusCode::OK => {
                // Check content type
                let content_type = response
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");

                if content_type.contains("application/octet-stream") {
                    let size_hint =
                        response.content_length().unwrap_or(1024 * 1024)
                            as usize;
                    let mut aligned = AlignedVec::with_capacity(size_hint);
                    let bytes = response
                        .bytes()
                        .await
                        .map_err(reqwest::Error::without_url)?;
                    self.ensure_session_generation(generation)?;
                    aligned.extend_from_slice(&bytes);
                    if aligned.capacity() > aligned.len() * 2 {
                        aligned.shrink_to_fit();
                    }
                    Ok(aligned)
                } else {
                    Err(anyhow::anyhow!(
                        "Expected application/octet-stream from {} but got '{}'",
                        url,
                        content_type
                    ))
                }
            }
            _ => Err(Self::response_error(response).await),
        }
    }

    /// POST request with authentication, returns raw rkyv bytes.
    pub async fn post_rkyv(
        &self,
        path: &str,
        body: Vec<u8>,
    ) -> Result<AlignedVec> {
        self.post_rkyv_reporting(path, body, Reachability::Evidence)
            .await
    }

    /// POST the image manifest (rkyv bytes either way). Like image bytes, it
    /// is no reachability evidence (D6): the image loader retries it.
    pub async fn post_image_manifest(
        &self,
        body: Vec<u8>,
    ) -> Result<AlignedVec> {
        self.post_rkyv_reporting(
            v1::images::MANIFEST,
            body,
            Reachability::Quiet,
        )
        .await
    }

    async fn post_rkyv_reporting(
        &self,
        path: &str,
        body: Vec<u8>,
        reachability: Reachability,
    ) -> Result<AlignedVec> {
        let url = self.build_url(path);
        log::debug!("POST rkyv request to: {}", diagnostic_endpoint(&url));

        let request = self.client.post(&url).body(body);
        let request = self
            .build_request(request)
            .await
            .header("Accept", "application/octet-stream")
            .header("Content-Type", "application/octet-stream");

        let timeout = Self::rkyv_timeout_for_url(&url);
        let request = request.timeout(timeout);

        let generation = self.session_generation.load(Ordering::SeqCst);
        let response = self
            .send_reporting(request, reachability)
            .await
            .with_context(|| {
                format!("POST rkyv {} (timeout {:?})", url, timeout)
            })?;

        match response.status() {
            StatusCode::OK => {
                let content_type = response
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");

                if content_type.contains("application/octet-stream") {
                    let size_hint =
                        response.content_length().unwrap_or(1024 * 1024)
                            as usize;
                    let mut aligned = AlignedVec::with_capacity(size_hint);
                    let bytes = response
                        .bytes()
                        .await
                        .map_err(reqwest::Error::without_url)?;
                    self.ensure_session_generation(generation)?;
                    aligned.extend_from_slice(&bytes);
                    if aligned.capacity() > aligned.len() * 2 {
                        aligned.shrink_to_fit();
                    }
                    Ok(aligned)
                } else {
                    Err(anyhow::anyhow!(
                        "Expected application/octet-stream from {} but got '{}'",
                        url,
                        content_type
                    ))
                }
            }
            _ if reachability == Reachability::Quiet => {
                Err(Self::image_error(response).await)
            }
            _ => Err(Self::response_error(response).await),
        }
    }

    /// GET request with authentication, returns raw bytes (for images)
    pub async fn get_bytes(
        &self,
        path: &str,
        query: Option<(&str, &str)>,
    ) -> Result<Vec<u8>> {
        let url = self.build_url(path);

        log::debug!("GET (bytes) request to: {}", diagnostic_endpoint(&url));

        let mut request = self.client.get(&url);
        if let Some((k, v)) = query {
            request = request.query(&[(k, v)]);
        }
        let request = self
            .build_request(request)
            .await
            .header("Accept", "image/jpeg,image/*");

        //;q=0.9,*/*;q=0.8
        // // Avoid compressed transfer encodings for ranged/partial hazards.
        // .header("Accept-Encoding", "identity");

        let generation = self.session_generation.load(Ordering::SeqCst);
        let response =
            self.send_reporting(request, Reachability::Quiet).await?;
        match response.status() {
            StatusCode::OK => {
                // Capture expected content length (if any) for diagnostics
                let cl = response
                    .headers()
                    .get(reqwest::header::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<usize>().ok());
                let encoding = response
                    .headers()
                    .get(reqwest::header::CONTENT_ENCODING)
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.to_string());

                let bytes = response
                    .bytes()
                    .await
                    .map_err(reqwest::Error::without_url)?;
                self.ensure_session_generation(generation)?;
                if let Some(expected) = cl
                    && expected != bytes.len()
                {
                    // Treat mismatches as hard errors to avoid decoding partial/corrupt images.
                    return Err(anyhow::anyhow!(
                        "Content-Length mismatch for {}: header={} actual={} encoding={:?}",
                        url,
                        expected,
                        bytes.len(),
                        encoding
                    ));
                }
                Ok(bytes.to_vec())
            }
            _ => Err(Self::image_error(response).await),
        }
    }

    /// GET request for images (size is carried via query params; no custom header)
    pub async fn get_image(
        &self,
        path: &str,
        image_query: ImageQuery,
    ) -> Result<ImageFetchResult> {
        let url = self.build_url(path);
        log::debug!("GET (image) request to: {}", diagnostic_endpoint(&url));

        let request = self.client.get(&url);
        let request = self
            .build_request(request)
            .await
            .header("Accept", "image/jpeg")
            .json(&image_query);

        let generation = self.session_generation.load(Ordering::SeqCst);
        let response =
            self.send_reporting(request, Reachability::Quiet).await?;

        match response.status() {
            StatusCode::OK => {
                let cl = response
                    .headers()
                    .get(reqwest::header::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<usize>().ok());
                let encoding = response
                    .headers()
                    .get(reqwest::header::CONTENT_ENCODING)
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.to_string());

                let bytes = response
                    .bytes()
                    .await
                    .map_err(reqwest::Error::without_url)?;
                self.ensure_session_generation(generation)?;
                if let Some(expected) = cl
                    && expected != bytes.len()
                {
                    return Err(anyhow::anyhow!(
                        "Content-Length mismatch for {}: header={} actual={} encoding={:?}",
                        url,
                        expected,
                        bytes.len(),
                        encoding
                    ));
                }
                Ok(ImageFetchResult::Ready(bytes.to_vec()))
            }
            StatusCode::ACCEPTED => {
                self.ensure_session_generation(generation)?;
                let retry_after = response
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|raw| raw.parse::<u64>().ok())
                    .map(Duration::from_secs);
                Ok(ImageFetchResult::Pending { retry_after })
            }
            _ => Err(Self::response_error(response).await),
        }
    }

    /// GET request with authentication
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let url = self.build_url(path);

        // Debug logging
        log::debug!("GET request to: {}", diagnostic_endpoint(&url));
        log::debug!("Server identity: {}", self.scope_key);

        let request = self.client.get(&url);
        let request = self.build_request(request).await;
        self.execute_request(request).await
    }

    /// GET request with authentication and a serializable query string.
    pub async fn get_with_query<Q, R>(&self, path: &str, query: &Q) -> Result<R>
    where
        Q: Serialize + ?Sized,
        R: DeserializeOwned,
    {
        let url = self.build_url(path);

        log::debug!("GET request to: {}", diagnostic_endpoint(&url));
        log::debug!("Server identity: {}", self.scope_key);

        let request = self.client.get(&url).query(query);
        let request = self.build_request(request).await;
        self.execute_request(request).await
    }

    /// GET request for public endpoints (no authentication)
    pub async fn get_public<T: DeserializeOwned>(
        &self,
        path: &str,
    ) -> Result<T> {
        let url = self.build_url(path);

        log::debug!(
            "[ApiClient] GET (public) request to: {}",
            diagnostic_endpoint(&url)
        );

        let request = self.client.get(&url);
        let request = self.build_public_request(request);
        self.execute_request(request).await
    }

    /// PUT request
    pub async fn put<T: Serialize, R: DeserializeOwned>(
        &self,
        path: &str,
        body: &T,
    ) -> Result<R> {
        let url = self.build_url(path);

        let request = self.client.put(&url).json(body);
        let request = self.build_request(request).await;
        self.execute_request(request).await
    }

    /// PUT using authority captured by the caller for an account-scoped action.
    ///
    /// Unlike `put`, this never selects a different account's current bearer
    /// while preparing the request. Recovery remains bounded and is permitted
    /// only when the captured bearer belongs to the current session.
    pub async fn put_with_access_token<T: Serialize, R: DeserializeOwned>(
        &self,
        path: &str,
        body: &T,
        access_token: &str,
    ) -> Result<R> {
        let request = self
            .client
            .put(self.build_url(path))
            .bearer_auth(access_token)
            .json(body);
        self.execute_request(request).await
    }

    /// DELETE request
    pub async fn delete<R: DeserializeOwned>(&self, path: &str) -> Result<R> {
        let url = self.build_url(path);

        let request = self.client.delete(&url);
        let request = self.build_request(request).await;
        self.execute_request(request).await
    }

    /// DELETE request with a JSON body.
    pub async fn delete_with_body<T: Serialize, R: DeserializeOwned>(
        &self,
        path: &str,
        body: &T,
    ) -> Result<R> {
        let url = self.build_url(path);

        let request = self.client.delete(&url).json(body);
        let request = self.build_request(request).await;
        self.execute_request(request).await
    }

    /// Send a request that the shared client rules made, and hand back
    /// whatever the server says to it. The caller stops waiting for that after
    /// `patience`. The connection has to last longer: one that ends by itself
    /// means that the server is out of reach.
    pub(crate) async fn send_feature(
        &self,
        request: FeatureRequest,
        patience: Duration,
    ) -> Result<FilmReply> {
        let method = match request.method {
            FeatureMethod::Get => reqwest::Method::GET,
            FeatureMethod::Post => reqwest::Method::POST,
            FeatureMethod::Put => reqwest::Method::PUT,
            FeatureMethod::Patch => reqwest::Method::PATCH,
            FeatureMethod::Delete => reqwest::Method::DELETE,
        };
        let query = request.query.iter().map(|one| (&one.name, &one.value));
        let mut builder = self
            .client
            .request(method, self.build_url(&request.path))
            .query(&query.collect::<Vec<_>>())
            .timeout(patience * 2);
        if let Some(body) = request.body {
            let json = "application/json";
            builder = builder.header(reqwest::header::CONTENT_TYPE, json);
            builder = builder.body(body);
        }
        let generation = self.session_generation.load(Ordering::SeqCst);
        let builder = self.build_request(builder).await;
        let response = self.send_authenticated(builder).await?;
        let most = request.maximum_bytes as usize;
        let reply = film_reply(response, most).await?;
        self.ensure_session_generation(generation)?;
        Ok(reply)
    }

    /// Send a file of this device, however large it is.
    pub(crate) async fn upload(
        &self,
        path: &str,
        from: &std::path::Path,
    ) -> Result<FilmReply> {
        let file = tokio::fs::File::open(from).await?;
        let bytes = file.metadata().await?.len();
        let builder = self
            .client
            .post(self.build_url(path))
            .timeout(Duration::from_secs(12 * 3_600))
            .header(reqwest::header::CONTENT_LENGTH, bytes)
            .body(file);
        let generation = self.session_generation.load(Ordering::SeqCst);
        let builder = self.build_request(builder).await;
        let response = self.send_authenticated(builder).await?;
        let reply = film_reply(response, 1 << 20).await?;
        self.ensure_session_generation(generation)?;
        Ok(reply)
    }

    /// Fetch something into a file. Until all of it is there, the file has
    /// another name, so that nobody takes a part for the whole.
    pub(crate) async fn download(
        &self,
        path: &str,
        to: &std::path::Path,
    ) -> Result<()> {
        use tokio::io::AsyncWriteExt;
        let builder = self.client.get(self.build_url(path));
        // A backup of a large library takes more than the usual 30 seconds.
        let builder = builder.timeout(Duration::from_secs(12 * 3_600));
        let generation = self.session_generation.load(Ordering::SeqCst);
        let builder = self.build_request(builder).await;
        let mut response = self.send_authenticated(builder).await?;
        anyhow::ensure!(
            response.status().is_success(),
            "The server answered with error {}",
            response.status().as_u16()
        );
        let mut name = to.file_name().unwrap_or_default().to_owned();
        name.push(".part");
        let part = to.with_file_name(name);
        let written = async {
            let mut file = tokio::fs::File::create(&part).await?;
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(reqwest::Error::without_url)?
            {
                file.write_all(&chunk).await?;
            }
            file.sync_all().await?;
            self.ensure_session_generation(generation)?;
            tokio::fs::rename(&part, to).await?;
            anyhow::Ok(())
        };
        let written = written.await;
        if written.is_err() {
            let _ = tokio::fs::remove_file(&part).await;
        }
        written
    }

    /// Fetch as little as possible from an address that carries its own
    /// credentials.
    pub(crate) async fn look_at(
        &self,
        url: reqwest::Url,
        headers: Vec<(String, String)>,
    ) -> Result<FilmReply> {
        let mut builder = self.client.get(url);
        for (name, value) in headers {
            builder = builder.header(name, value);
        }
        let builder = builder.header(reqwest::header::RANGE, "bytes=0-0");
        let response = builder.send().await;
        film_reply(response.map_err(reqwest::Error::without_url)?, 0).await
    }

    /// Read an address that carries its own credentials for a moment. How many
    /// bytes came in how many milliseconds. The first ones do not count:
    /// buffers on the way hand them over faster than the connection could.
    pub(crate) async fn measure(
        &self,
        url: reqwest::Url,
        headers: Vec<(String, String)>,
        most: u64,
        within: Duration,
    ) -> Result<(u64, u64)> {
        use tokio::time::Instant;
        /// So many bytes are the first, or as many as come in so little time.
        const FIRST: u64 = 1 << 20;
        let mut end = Instant::now() + within;
        let mut builder = self.client.get(url).timeout(within * 2);
        for (name, value) in headers {
            builder = builder.header(name, value);
        }
        let range = format!("bytes=0-{}", most.saturating_sub(1));
        let builder = builder.header(reqwest::header::RANGE, range);
        let response = builder.send().await;
        let mut response = response.map_err(reqwest::Error::without_url)?;
        anyhow::ensure!(
            response.status() == StatusCode::PARTIAL_CONTENT,
            "The film cannot be read in parts"
        );
        // A disk may have to start before anything comes.
        let (mut began, mut first_until) = (None, end);
        let (mut first, mut bytes) = (0, 0);
        while let Ok(chunk) =
            tokio::time::timeout_at(end, response.chunk()).await
        {
            let chunk = chunk.map_err(reqwest::Error::without_url)?;
            let Some(chunk) = chunk else { break };
            let now = Instant::now();
            if began.is_none() {
                (end, first_until) = (now + within, now + within / 5);
            }
            if first < FIRST && now < first_until {
                first += chunk.len() as u64;
                began = Some(now);
            } else {
                bytes += chunk.len() as u64;
            }
        }
        let took = began.map_or(Duration::ZERO, |began| began.elapsed());
        Ok((bytes, took.as_millis() as u64))
    }
}

/// The answer, with a body of at most `most` bytes. Without a limit above zero
/// only its head counts.
async fn film_reply(
    mut response: reqwest::Response,
    most: usize,
) -> Result<FilmReply> {
    let text = |name: &str| {
        let value = response.headers().get(name)?.to_str().ok()?;
        Some(value.to_owned())
    };
    let mut reply = FilmReply {
        status: response.status().as_u16(),
        retry_after: text("retry-after"),
        media_error: text("x-media-error"),
        body: Vec::new(),
    };
    while most > 0
        && let Some(chunk) = response
            .chunk()
            .await
            .map_err(reqwest::Error::without_url)?
    {
        anyhow::ensure!(
            reply.body.len() + chunk.len() <= most,
            "Film answer is too long"
        );
        reply.body.extend_from_slice(&chunk);
    }
    Ok(reply)
}

impl ApiClient {
    fn collection_path(route: &str, collection_id: CollectionId) -> String {
        replace_param(route, "{collection_id}", collection_id.to_string())
    }

    /// List player collections with filtering and pagination.
    pub async fn list_collections(
        &self,
        request: &ListCollectionsRequest,
    ) -> Result<ListCollectionsResponse> {
        self.get_with_query(v1::collections::COLLECTION, request)
            .await
    }

    /// Fetch collection detail and optional rule/item/shelf expansions.
    pub async fn get_collection_detail(
        &self,
        collection_id: CollectionId,
        request: &GetCollectionDetailRequest,
    ) -> Result<GetCollectionDetailResponse> {
        let path = Self::collection_path(v1::collections::ITEM, collection_id);
        self.get_with_query(&path, request).await
    }

    /// List materialized collection members with pagination.
    pub async fn list_collection_items(
        &self,
        collection_id: CollectionId,
        request: &ListCollectionItemsRequest,
    ) -> Result<ListCollectionItemsResponse> {
        let path = Self::collection_path(v1::collections::ITEMS, collection_id);
        self.get_with_query(&path, request).await
    }

    /// Create a collection definition.
    pub async fn list_collection_items_for_edit(
        &self,
        collection_id: CollectionId,
        request: &ListCollectionItemsRequest,
    ) -> Result<ListCollectionItemsResponse> {
        let path = Self::collection_path(v1::collections::ITEMS, collection_id);
        self.get_with_query(
            &path,
            &CollectionEditRead {
                request,
                mode: "edit",
            },
        )
        .await
    }

    pub async fn get_collection_detail_for_edit(
        &self,
        collection_id: CollectionId,
        request: &GetCollectionDetailRequest,
    ) -> Result<GetCollectionDetailResponse> {
        let path = Self::collection_path(v1::collections::ITEM, collection_id);
        self.get_with_query(
            &path,
            &CollectionEditRead {
                request,
                mode: "edit",
            },
        )
        .await
    }

    pub async fn create_manual_collection_once(
        &self,
        request: &CreateManualCollectionOnceRequest,
    ) -> Result<CreateManualCollectionOnceResponse> {
        self.post(v1::collections::MANUAL_CREATE_ONCE, request)
            .await
    }

    pub async fn create_collection(
        &self,
        request: &CreateCollectionRequest,
    ) -> Result<CreateCollectionResponse> {
        self.post(v1::collections::COLLECTION, request).await
    }

    /// Update a collection definition.
    pub async fn update_collection(
        &self,
        collection_id: CollectionId,
        request: &UpdateCollectionRequest,
    ) -> Result<UpdateCollectionResponse> {
        let path = Self::collection_path(v1::collections::ITEM, collection_id);
        self.put(&path, request).await
    }

    /// Archive or unarchive a collection.
    pub async fn archive_collection(
        &self,
        collection_id: CollectionId,
        request: &ArchiveCollectionRequest,
    ) -> Result<ArchiveCollectionResponse> {
        let path =
            Self::collection_path(v1::collections::ARCHIVE, collection_id);
        self.post(&path, request).await
    }

    /// Delete a collection definition.
    pub async fn delete_collection(
        &self,
        collection_id: CollectionId,
        request: &DeleteCollectionRequest,
    ) -> Result<DeleteCollectionResponse> {
        let path = Self::collection_path(v1::collections::ITEM, collection_id);
        self.delete_with_body(&path, request).await
    }

    /// Add items to a manual collection.
    pub async fn manual_add_collection_items(
        &self,
        collection_id: CollectionId,
        request: &ManualAddCollectionItemsRequest,
    ) -> Result<ManualAddCollectionItemsResponse> {
        let path = Self::collection_path(
            v1::collections::MANUAL_ADD_ITEMS,
            collection_id,
        );
        self.post(&path, request).await
    }

    /// Remove items from a manual collection.
    pub async fn manual_remove_collection_items(
        &self,
        collection_id: CollectionId,
        request: &ManualRemoveCollectionItemsRequest,
    ) -> Result<ManualRemoveCollectionItemsResponse> {
        let path = Self::collection_path(
            v1::collections::MANUAL_REMOVE_ITEMS,
            collection_id,
        );
        self.post(&path, request).await
    }

    /// Reorder items in a manual collection.
    pub async fn manual_reorder_collection_items(
        &self,
        collection_id: CollectionId,
        request: &ManualReorderCollectionItemsRequest,
    ) -> Result<ManualReorderCollectionItemsResponse> {
        let path = Self::collection_path(
            v1::collections::MANUAL_REORDER_ITEMS,
            collection_id,
        );
        self.post(&path, request).await
    }

    /// Validate a dynamic collection rule.
    pub async fn validate_collection_rule(
        &self,
        request: &ValidateCollectionRuleRequest,
    ) -> Result<ValidateCollectionRuleResponse> {
        self.post(v1::collections::RULE_VALIDATE, request).await
    }

    /// Preview dynamic collection rule results.
    pub async fn preview_collection_rule(
        &self,
        request: &PreviewCollectionRuleRequest,
    ) -> Result<PreviewCollectionRuleResponse> {
        self.post(v1::collections::RULE_PREVIEW, request).await
    }

    /// Refresh a collection's dynamic rule materialization.
    pub async fn refresh_collection_rule(
        &self,
        collection_id: CollectionId,
        request: &RefreshCollectionRuleRequest,
    ) -> Result<RefreshCollectionRuleResponse> {
        let path =
            Self::collection_path(v1::collections::RULE_REFRESH, collection_id);
        self.post(&path, request).await
    }

    /// List shelf placements.
    pub async fn list_shelf_placements(
        &self,
        request: &ListShelfPlacementsRequest,
    ) -> Result<ListShelfPlacementsResponse> {
        self.get_with_query(v1::shelves::PLACEMENTS, request).await
    }

    /// Pin or unpin a collection on a shelf.
    pub async fn pin_shelf_placement(
        &self,
        request: &PinShelfPlacementRequest,
    ) -> Result<PinShelfPlacementResponse> {
        self.post(v1::shelves::PIN_PLACEMENT, request).await
    }

    /// Reorder shelf placements.
    pub async fn reorder_shelf_placements(
        &self,
        request: &ReorderShelfPlacementsRequest,
    ) -> Result<ReorderShelfPlacementsResponse> {
        self.post(v1::shelves::REORDER_PLACEMENTS, request).await
    }

    /// List TMDB collections available for import.
    pub async fn list_tmdb_collections(
        &self,
        request: &TmdbListCollectionsRequest,
    ) -> Result<TmdbListCollectionsResponse> {
        self.get_with_query(v1::collections::tmdb::LIST, request)
            .await
    }

    /// Import a TMDB collection/list or refresh an existing imported collection.
    pub async fn import_tmdb_collection(
        &self,
        request: &TmdbImportCollectionRequest,
    ) -> Result<TmdbImportCollectionResponse> {
        self.post(v1::collections::tmdb::IMPORT, request).await
    }

    /// Refresh an existing TMDB-backed collection using the import contract.
    pub async fn refresh_tmdb_collection(
        &self,
        request: &TmdbImportCollectionRequest,
    ) -> Result<TmdbImportCollectionResponse> {
        let mut request = request.clone();
        request.refresh_existing = true;
        self.import_tmdb_collection(&request).await
    }

    /// Get watch state for the current user
    pub async fn get_watch_state(&self) -> Result<UserWatchState> {
        self.get(v1::watch::STATE).await
    }

    /// Clear a media item's saved watch progress (204 No Content).
    pub async fn clear_progress(&self, media_id: uuid::Uuid) -> Result<()> {
        let path = replace_param(
            v1::watch::CLEAR_PROGRESS,
            "{media_id}",
            media_id.to_string(),
        );
        let request = self.client.delete(self.build_url(&path));
        let request = self.build_request(request).await;
        let generation = self.session_generation.load(Ordering::SeqCst);
        let response = self.send_authenticated(request).await?;
        match response.status() {
            StatusCode::OK | StatusCode::NO_CONTENT => {
                self.ensure_session_generation(generation)
            }
            _ => Err(Self::response_error(response).await),
        }
    }

    /// Mark every episode of a TMDB series watched (POST) or unwatched
    /// (DELETE) (204 No Content).
    pub async fn mark_series_watched(
        &self,
        tmdb_series_id: u64,
        watched: bool,
    ) -> Result<()> {
        let path = replace_param(
            v1::watch::SERIES_WATCHED,
            "{tmdb_series_id}",
            tmdb_series_id.to_string(),
        );
        let url = self.build_url(&path);
        let request = if watched {
            self.client.post(url)
        } else {
            self.client.delete(url)
        };
        let request = self.build_request(request).await;
        let generation = self.session_generation.load(Ordering::SeqCst);
        let response = self.send_authenticated(request).await?;
        match response.status() {
            StatusCode::OK | StatusCode::NO_CONTENT => {
                self.ensure_session_generation(generation)
            }
            _ => Err(Self::response_error(response).await),
        }
    }

    /// Update watch progress for a media item
    pub async fn update_progress(
        &self,
        request: &UpdateProgressRequest,
    ) -> Result<()> {
        // This endpoint returns 204 No Content, so we need special handling
        self.post_no_content(v1::watch::UPDATE_PROGRESS, request)
            .await
    }

    /// Create initial admin user during setup
    pub async fn create_initial_admin(
        &self,
        username: String,
        password: String,
        display_name: Option<String>,
        setup_token: Option<String>,
        claim_token: Option<String>,
    ) -> Result<AuthToken> {
        #[derive(Serialize)]
        struct AdminSetupRequest {
            username: String,
            password: String,
            display_name: Option<String>,
            setup_token: Option<String>,
            claim_token: Option<String>,
        }

        let request = AdminSetupRequest {
            username,
            password,
            display_name,
            setup_token,
            claim_token,
        };

        self.post(v1::setup::CREATE_ADMIN, &request).await
    }

    /// Start the secure claim flow for first-run binding
    pub async fn start_setup_claim(
        &self,
        device_name: Option<String>,
    ) -> Result<StartClaimResponse> {
        let request = StartClaimRequest { device_name };
        self.post(v1::setup::CLAIM_START, &request).await
    }

    /// Confirm a secure claim using the provided claim code
    pub async fn confirm_setup_claim(
        &self,
        claim_code: &str,
    ) -> Result<ConfirmClaimResponse> {
        let request = ConfirmClaimRequest {
            claim_code: claim_code.to_string(),
        };
        self.post(v1::setup::CLAIM_CONFIRM, &request).await
    }

    /// Get auth header for the current session
    pub async fn get_auth_header(&self) -> Option<String> {
        self.get_token()
            .await
            .as_ref()
            .map(|token| format!("Bearer {}", token.access_token))
    }

    /// Rename display metadata on an account-owned device. Does not change identity.
    pub async fn rename_device(
        &self,
        device_id: uuid::Uuid,
        device_name: String,
    ) -> Result<String> {
        #[derive(serde::Deserialize)]
        struct Renamed {
            device_name: String,
        }
        let request = self.client.patch(self.build_url(v1::auth::device::LIST))
            .json(&serde_json::json!({"device_id":device_id,"device_name":device_name}));
        let request = self.build_request(request).await;
        let response: Renamed = self.execute_request(request).await?;
        Ok(response.device_name)
    }

    /// The connection lifecycle's `VerifyAccess` (D6): read the snapshot with
    /// the lease headers and the lifecycle's nonce. It bypasses the 401 hook,
    /// so the lifecycle sees a 401 itself and runs the refresh; the reply is
    /// decoded, not judged.
    pub async fn verify_content_access(
        &self,
        nonce: String,
    ) -> std::result::Result<
        crate::content_access::VerifyReply,
        ferrex_presentation::connection_lifecycle::ConnectionFailure,
    > {
        use crate::content_access::{CONTENT_ACCESS_PATH, LeaseRequest};
        use ferrex_presentation::connection_lifecycle::ConnectionFailure;
        let generation = self.session_generation.load(Ordering::SeqCst);
        let token = self
            .get_token()
            .await
            .ok_or(ConnectionFailure::Http { status: 401 })?;
        let mut request = self
            .client
            .get(self.build_url(CONTENT_ACCESS_PATH))
            .bearer_auth(&token.access_token)
            .header(reqwest::header::CACHE_CONTROL, "no-cache, no-store");
        let first = self.verified.read().receipt(generation).is_none();
        if first {
            request = request.header(FIRST_HOME_V1, "1");
        }
        let lease = LeaseRequest::begin(nonce);
        for (name, value) in lease.headers() {
            request = request.header(name, value);
        }
        let response = request
            .send()
            .await
            .map_err(|_| ConnectionFailure::Network)?;
        if self.direct_transport_failed(&response) {
            return Err(ConnectionFailure::Network);
        }
        let status = response.status();
        if !status.is_success() {
            return Err(ConnectionFailure::Http {
                status: status.as_u16(),
            });
        }
        let story_tools = response
            .headers()
            .get("x-ferrex-story-tools")
            .is_some_and(|v| v == "1");
        let story_disabled = response
            .headers()
            .get("x-ferrex-story")
            .is_some_and(|value| value == "off");
        let body = response
            .bytes()
            .await
            .map_err(|_| ConnectionFailure::Network)?;
        let (reply, home) = lease
            .decode(&body)
            .map_err(|_| ConnectionFailure::Invalid)?;
        if self
            .expected_server_id
            .is_some_and(|expected| reply.snapshot.server_id != expected)
        {
            return Err(ConnectionFailure::Invalid);
        }
        if token.user_id == Some(reply.snapshot.account_id) {
            let mut publication = self.verified.write();
            if !self.is_retired()
                && self.session_generation.load(Ordering::SeqCst) == generation
            {
                publication.story_tools = story_tools.then_some(generation);
                publication.story_disabled =
                    story_disabled.then_some(generation);
                if first {
                    publication.first_home = home.map(|home| FirstHomeOffer {
                        generation,
                        snapshot: reply.snapshot.clone(),
                        home,
                    });
                }
            }
        }
        Ok(reply)
    }

    pub(crate) fn take_first_home(
        &self,
        lineage: &NativeLineage,
        authority: &ContentAccessReceipt,
    ) -> Option<HomeServiceCapabilities> {
        self.check_native_lineage(lineage, crate::history::Delivery::ReadOnly)
            .ok()?;
        let mut publication = self.verified.write();
        if publication.receipt(lineage.generation())? != authority {
            return None;
        }
        publication
            .first_home
            .take_if(|offer| {
                offer.generation == lineage.generation()
                    && &offer.snapshot == authority.snapshot()
            })
            .map(|offer| offer.home)
    }

    /// The connection lifecycle's `ProbeServer` (D6): the unauthenticated
    /// setup-status read, with its failure classified for the lifecycle.
    pub async fn probe_setup_status(
        &self,
    ) -> std::result::Result<
        crate::auth::SetupStatus,
        ferrex_presentation::connection_lifecycle::ConnectionFailure,
    > {
        use ferrex_presentation::connection_lifecycle::ConnectionFailure;
        if self.is_retired() {
            return Err(ConnectionFailure::Network);
        }
        let response = self
            .client
            .get(self.build_url(v1::setup::STATUS))
            .header(reqwest::header::CACHE_CONTROL, "no-cache, no-store")
            .send()
            .await
            .map_err(|_| ConnectionFailure::Network)?;
        if self.direct_transport_failed(&response) {
            return Err(ConnectionFailure::Network);
        }
        let status = response.status();
        if !status.is_success() {
            return Err(ConnectionFailure::Http {
                status: status.as_u16(),
            });
        }
        let envelope: ApiResponse<crate::auth::SetupStatus> = response
            .json()
            .await
            .map_err(|_| ConnectionFailure::Invalid)?;
        decode_api_response(envelope).map_err(|_| ConnectionFailure::Invalid)
    }

    /// Publish the connection lifecycle's verified receipt for the current
    /// login (D6), or withdraw it. Readers take it with
    /// [`Self::content_access_receipt`]; nothing else verifies access.
    pub fn publish_content_access(
        &self,
        receipt: Option<ContentAccessReceipt>,
    ) {
        let generation = self.session_generation.load(Ordering::SeqCst);
        let mut publication = self.verified.write();
        publication.current = receipt
            .filter(|r| {
                self.expected_server_id.is_none_or(|id| id == r.server_id)
            })
            .map(|receipt| (generation, receipt));
        // A withdrawal or replacement retires the offer even if the old
        // snapshot subsequently becomes available again.
        if publication.first_home.as_ref().is_some_and(|offer| {
            publication.current.as_ref().is_none_or(|(login, grant)| {
                offer.generation != *login
                    || &offer.snapshot != grant.snapshot()
            })
        }) {
            publication.first_home = None;
        }
    }

    /// The lifecycle's current receipt for this login. Nothing is requested.
    pub async fn content_access_receipt(&self) -> Result<ContentAccessReceipt> {
        self.published(self.session_generation.load(Ordering::SeqCst))
            .ok_or_else(|| anyhow::anyhow!("Content access is not verified"))
    }

    /// The content-access receipt for a captured native lineage (D6): the
    /// lifecycle's, while it is current for that login and account. Nothing
    /// is requested.
    pub(crate) fn native_content_access(
        &self,
        lineage: &NativeLineage,
        account_id: uuid::Uuid,
    ) -> std::result::Result<ContentAccessReceipt, crate::history::HistoryError>
    {
        use crate::history::{Delivery, HistoryError, HistoryFailure};
        self.check_native_lineage(lineage, Delivery::ReadOnly)?;
        let receipt = self
            .published(lineage.generation())
            .ok_or_else(|| HistoryError::read(HistoryFailure::Unavailable))?;
        if receipt.account_id != account_id {
            return Err(HistoryError::read(HistoryFailure::IdentityChanged));
        }
        Ok(receipt)
    }

    /// The server's account and corpus identity for a captured native
    /// lineage: a plain read that qualifies a native session against the
    /// server it talks to. It sends no lease and judges no currency; only
    /// the connection lifecycle verifies access (D6).
    pub(crate) async fn native_identity(
        &self,
        lineage: &NativeLineage,
        account_id: uuid::Uuid,
    ) -> std::result::Result<
        ferrex_core::domain::content_access::ContentAccessSnapshot,
        crate::history::HistoryError,
    > {
        use crate::{
            content_access::CONTENT_ACCESS_PATH,
            history::{HistoryError, HistoryFailure},
        };
        let snapshot: ferrex_core::domain::content_access::ContentAccessSnapshot =
            self.native_request(
                lineage,
                reqwest::Method::GET,
                CONTENT_ACCESS_PATH,
                &[],
                None,
                false,
            )
            .await?;
        if snapshot.account_id != account_id
            || self
                .expected_server_id
                .is_some_and(|id| id != snapshot.server_id)
        {
            return Err(HistoryError::read(HistoryFailure::IdentityChanged));
        }
        Ok(snapshot)
    }

    fn published(&self, generation: u64) -> Option<ContentAccessReceipt> {
        if self.is_retired() {
            return None;
        }
        self.verified.read().receipt(generation).cloned()
    }

    /// Used on the native playback event path. Avoid reparsing UUIDs and
    /// allocating an entire library list at the video frame rate.
    pub(crate) fn same_native_grant(
        &self,
        lineage: &NativeLineage,
        bound: &ContentAccessReceipt,
    ) -> bool {
        self.check_native_lineage(lineage, crate::history::Delivery::ReadOnly)
            .is_ok()
            && self
                .verified
                .read()
                .receipt(lineage.generation())
                .is_some_and(|now| {
                    now.account_id == bound.account_id
                        && now.server_id == bound.server_id
                        && now.policy_revision == bound.policy_revision
                        && now.corpus_revision == bound.corpus_revision
                        && now.permitted_library_ids
                            == bound.permitted_library_ids
                })
    }

    /// The current token's publication: every token set or refreshed counts
    /// one.
    pub fn token_revision(&self) -> u64 {
        self.token_revision.load(Ordering::SeqCst)
    }

    /// Whether a token was published after `revision`, once a refresh the
    /// 401 hook is running finishes: a reported 401 the hook already
    /// refreshed needs no second refresh (D6, C2).
    pub async fn token_replaced_since(&self, revision: u64) -> bool {
        let _gate = self.refresh_gate.lock().await;
        self.token_revision() > revision
    }

    /// Stamp later signals with the lifecycle's current epoch.
    pub fn set_connection_epoch(&self, epoch: u64) {
        self.connection_epoch.store(epoch, Ordering::SeqCst);
    }

    /// A receiver of the signals requests outside the lifecycle raise.
    pub fn connection_signals(
        &self,
    ) -> tokio::sync::broadcast::Receiver<ConnectionSignal> {
        self.signals.subscribe()
    }

    fn signal(&self, signal: ConnectionSignal) {
        // No receiver is fine: nothing is listening yet.
        let _ = self.signals.send(signal);
    }

    pub async fn refine_discovery(
        &self,
        request: ferrex_core::api::types::semantic_discovery::DiscoveryRefinementRequest,
    ) -> Result<
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
    > {
        self.post(v1::discovery::REFINEMENTS, &request).await
    }

    pub async fn read_discovery_operation(
        &self,
        request_id: uuid::Uuid,
    ) -> Result<ferrex_core::api::types::semantic_discovery::DiscoveryOperation>
    {
        self.get(
            &v1::discovery::REQUEST
                .replace("{request_id}", &request_id.to_string()),
        )
        .await
    }

    /// Read at most one bounded replay from the existing authenticated SSE route.
    /// Session replacement fails closed, including during stream decoding.
    pub async fn read_discovery_events(
        &self,
        run_id: uuid::Uuid,
        after_sequence: Option<i32>,
        limit: u16,
    ) -> Result<crate::discovery_events::DiscoveryEventReplay> {
        use crate::discovery_events::{Decoder, ReplayEnd};
        let mut decoder =
            Decoder::new(run_id, after_sequence, usize::from(limit))?;
        let generation = self.session_generation.load(Ordering::SeqCst);
        let path = v1::intelligence::RUN_EVENTS
            .replace("{run_id}", &run_id.to_string());
        let query = ferrex_core::api::types::intelligence::IntelligenceRunEventsRequest { run_id, after_sequence, limit };
        let request = self
            .build_request(
                self.client
                    .get(self.build_url(path))
                    .query(&query)
                    .header(reqwest::header::ACCEPT, "text/event-stream"),
            )
            .await;
        let mut response = self.send_authenticated(request).await?;
        if !response.status().is_success() {
            return Err(Self::response_error(response).await);
        }
        anyhow::ensure!(
            response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("text/event-stream")),
            "Expected an event stream"
        );
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            self.ensure_session_generation(generation)?;
            match tokio::time::timeout_at(deadline, response.chunk()).await {
                Ok(Ok(Some(chunk))) => {
                    if decoder.push(&chunk)? {
                        self.ensure_session_generation(generation)?;
                        return Ok(decoder.replay);
                    }
                }
                Ok(Ok(None)) => {
                    self.ensure_session_generation(generation)?;
                    return decoder.finish();
                }
                Ok(Err(error)) => return Err(error.without_url().into()),
                Err(_) => {
                    self.ensure_session_generation(generation)?;
                    decoder.replay.end = ReplayEnd::TimeLimit;
                    return Ok(decoder.replay);
                }
            }
        }
    }

    pub async fn create_live_collection_from_proposal(
        &self,
        request: ferrex_core::api::types::live_collections::CreateLiveCollectionFromProposalRequest,
    ) -> Result<
        ferrex_core::api::types::live_collections::CreatedLiveCollectionReceipt,
    > {
        self.post(v1::collections::LIVE_CREATE_FROM_PROPOSAL, &request)
            .await
    }

    pub async fn read_live_collection_creation(
        &self,
        request_id: uuid::Uuid,
    ) -> Result<
        ferrex_core::api::types::live_collections::CreatedLiveCollectionReceipt,
    > {
        self.get(
            &v1::collections::LIVE_CREATION_REQUEST
                .replace("{request_id}", &request_id.to_string()),
        )
        .await
    }

    pub async fn compare_discovery(
        &self,
        request: ferrex_core::api::types::semantic_discovery::DiscoveryComparisonRequest,
    ) -> Result<
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
    > {
        self.post(v1::discovery::COMPARISONS, &request).await
    }

    pub async fn discovery_profiles(&self) -> Result<Vec<ferrex_core::api::types::semantic_discovery::DiscoveryProviderProfile>>{
        self.get(v1::discovery::PROFILES).await
    }

    #[cfg(feature = "discovery-diagnostics")]
    pub async fn discovery_evaluated_evidence(&self, proposal_id: uuid::Uuid, query: ferrex_core::api::types::semantic_discovery::DiscoveryEvidenceExportRequest) -> Result<ferrex_core::api::types::semantic_discovery::DiscoveryEvidenceExportPage>{
        self.get_with_query(
            &v1::discovery::EVALUATED_EVIDENCE
                .replace("{proposal_id}", &proposal_id.to_string()),
            &query,
        )
        .await
    }

    pub async fn discovery_considered_page(
        &self,
        proposal_id: uuid::Uuid,
        page_size: usize,
        cursor: Option<String>,
        sort:ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort,
    ) -> Result<
        ferrex_core::api::types::semantic_discovery::DiscoveryConsideredPage,
    > {
        self.get_with_query(&v1::discovery::CONSIDERED.replace("{proposal_id}",&proposal_id.to_string()), &ferrex_core::api::types::semantic_discovery::DiscoveryConsideredPageRequest{page_size,cursor,sort}).await
    }
    pub async fn discovery_considered_identities(
        &self,
        proposal_id: uuid::Uuid,
        media_ids: Vec<ferrex_model::MediaID>,
    ) -> Result<
        ferrex_core::api::types::semantic_discovery::DiscoveryConsideredPage,
    > {
        self.post(&v1::discovery::CONSIDERED_IDENTITIES.replace("{proposal_id}",&proposal_id.to_string()),&ferrex_core::api::types::semantic_discovery::DiscoveryConsideredIdentitiesRequest{media_ids}).await
    }
    pub async fn discovery_pipeline_capabilities(&self) -> Result<ferrex_core::api::types::semantic_discovery::DiscoveryPipelineCapabilities>{
        self.get(v1::discovery::PIPELINE_CAPABILITIES).await
    }

    pub async fn start_discovery(
        &self,
        request: ferrex_core::api::types::semantic_discovery::DiscoveryRequest,
    ) -> Result<
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
    > {
        self.post(v1::discovery::RUNS, &request).await
    }
    pub async fn read_discovery(
        &self,
        id: uuid::Uuid,
    ) -> Result<ferrex_core::api::types::semantic_discovery::DiscoveryRunRecord>
    {
        self.get(
            &v1::discovery::PROPOSAL.replace("{proposal_id}", &id.to_string()),
        )
        .await
    }
    pub async fn cancel_discovery(&self, id: uuid::Uuid) -> Result<()> {
        let _: ferrex_core::api::types::intelligence::IntelligenceRunCancelResponse = self.post(&v1::discovery::CANCEL.replace("{proposal_id}",&id.to_string()), &ferrex_core::api::types::intelligence::IntelligenceRunCancelRequest::default()).await?;
        Ok(())
    }

    pub async fn global_search(
        &self,
        request: ferrex_core::api::types::search::GlobalSearchRequest,
    ) -> Result<ferrex_core::api::types::search::GlobalSearchResponse> {
        self.post(v1::media::SEARCH, &request).await
    }

    /// Execute a media query
    pub async fn query_media(
        &self,
        query: MediaQuery,
    ) -> Result<Vec<MediaWithStatus>> {
        self.post(v1::media::QUERY, &query).await
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn manual_create_once_uses_dedicated_route_and_never_falls_back_on_404()
     {
        let request_id = Uuid::new_v4();
        let (url, server) = fake_server(1, move |wire| {
            assert!(wire.starts_with(
                "POST /api/v1/collections/manual:create-once HTTP/1.1"
            ));
            let body: serde_json::Value =
                serde_json::from_str(wire.split("\r\n\r\n").nth(1).unwrap())
                    .unwrap();
            assert_eq!(body["request_id"], request_id.to_string());
            assert_eq!(body["collection"]["title"], "Inline collection");
            ("404 Not Found", "text/plain", "unsupported endpoint")
        });
        let client = ApiClient::new(url);
        let request = CreateManualCollectionOnceRequest {
            request_id,
            collection: serde_json::from_value(
                serde_json::json!({"title":"Inline collection"}),
            )
            .unwrap(),
        };
        assert!(
            client
                .create_manual_collection_once(&request)
                .await
                .is_err()
        );
        server.join().unwrap();
    }

    #[tokio::test]
    async fn collection_edit_reads_emit_authorized_projection_and_never_fallback()
     {
        let (url, server) = fake_server(3, |request| {
            let line = request.lines().next().unwrap();
            if line.contains("cursor=edit-page") {
                assert!(line.contains("mode=edit"));
                assert!(line.contains("limit=7"));
                assert!(line.contains("availability=missing"));
                ("403 Forbidden", "text/plain", "edit read denied")
            } else if line.contains("include_rule=") {
                assert!(line.contains("mode=edit"));
                assert!(line.contains("include_items_preview=false"));
                ("404 Not Found", "text/plain", "collection missing")
            } else {
                assert!(line.contains("cursor=normal-page"));
                assert!(!line.contains("mode="));
                ("403 Forbidden", "text/plain", "normal read denied")
            }
        });
        let client = ApiClient::new(url);
        let id = CollectionId::new();
        let edit_error = client
            .list_collection_items_for_edit(
                id,
                &ListCollectionItemsRequest {
                    page: CollectionPagination {
                        cursor: Some("edit-page".into()),
                        limit: 7,
                    },
                    availability: Some(
                        CollectionMemberAvailabilityStatus::Missing,
                    ),
                },
            )
            .await
            .expect_err("edit membership must propagate denial");
        assert!(edit_error.to_string().contains("403"));
        let detail_error = client
            .get_collection_detail_for_edit(
                id,
                &GetCollectionDetailRequest {
                    include_rule: false,
                    include_items_preview: false,
                    include_shelf_placements: false,
                },
            )
            .await
            .expect_err("edit detail must propagate missing collection");
        assert!(detail_error.to_string().contains("404"));
        assert!(
            client
                .list_collection_items(
                    id,
                    &ListCollectionItemsRequest {
                        page: CollectionPagination {
                            cursor: Some("normal-page".into()),
                            limit: 7
                        },
                        availability: None
                    }
                )
                .await
                .is_err()
        );
        server.join().unwrap();
    }

    use super::*;
    use ferrex_model::{MediaID, MovieID};
    use uuid::Uuid;

    fn fake_token(access: &str) -> AuthToken {
        AuthToken {
            access_token: access.into(),
            refresh_token: "fake-refresh".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }
    }

    #[tokio::test]
    async fn independent_native_reads_reuse_one_socket_without_reusing_a_login()
    {
        for direct in [true, false] {
            native_reads_on_one_socket(direct).await;
        }
    }

    async fn native_reads_on_one_socket(direct: bool) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;
        // Only accept once. The four reads use different captures and the
        // credential changes twice while the socket remains connected.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let client = if direct {
            let profile = crate::ServerProfile::Direct {
                descriptor: crate::ConnectionDescriptor {
                    version: 1,
                    server_id: Uuid::new_v4(),
                    endpoint_key: "ab".repeat(32),
                    addresses: vec!["media.example:33111".into()],
                    directory_url: None,
                    relay_url: None,
                },
            };
            ApiClient::for_profile(
                &profile,
                format!("{url}/__ferrex_connect/{}", "a".repeat(43)),
            )
            .unwrap()
        } else {
            ApiClient::new(url)
        };
        let server = async {
            let (socket, _) = listener.accept().await.unwrap();
            let mut io = BufReader::new(socket);
            for expected in ["one", "one", "rotated", "two"] {
                let mut auth = Vec::new();
                loop {
                    let mut line = String::new();
                    assert_ne!(
                        io.read_line(&mut line).await.unwrap(),
                        0,
                        "native read closed its pool"
                    );
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("authorization")
                    {
                        auth.push(value.trim().to_owned());
                    }
                }
                assert_eq!(auth, [format!("Bearer {expected}")]);
                io.get_mut()
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok",
                    )
                    .await
                    .unwrap();
            }
        };
        let read = async |lineage: &NativeLineage| {
            client
                .native_request_bytes(
                    lineage,
                    reqwest::Method::GET,
                    "/api/v1/native/capabilities",
                    &[],
                    None,
                    false,
                    32,
                    "application/json",
                    &[],
                )
                .await
        };
        let consumer = async {
            client.set_token(Some(fake_token("one"))).await;
            let old = client.capture_native_lineage().unwrap();
            assert_eq!(read(&old).await.unwrap(), b"ok");
            assert_eq!(
                read(&client.clone().capture_native_lineage().unwrap())
                    .await
                    .unwrap(),
                b"ok"
            );
            client.set_refreshed_token(fake_token("rotated")).await;
            assert_eq!(read(&old).await.unwrap(), b"ok");
            client.set_token(Some(fake_token("two"))).await;
            assert!(read(&old).await.is_err());
            assert_eq!(
                read(&client.capture_native_lineage().unwrap())
                    .await
                    .unwrap(),
                b"ok"
            );
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(server, consumer);
        })
        .await
        .expect("native reads opened another socket");
    }

    #[tokio::test]
    async fn catalog_transport_uses_one_verified_login_and_never_replays_an_open()
     {
        use crate::catalog::{
            CatalogData, CatalogOptions, Outputs, Presentation,
        };
        use crate::history::{Delivery, HistoryFailure};
        use ferrex_core::api::types::{
            ApiResponse,
            catalog::{CatalogReply, Directory},
        };
        use ferrex_presentation::access_lease::{AccessGrant, AccessReceipt};
        const DIRECTORY: &str = include_str!(
            "../../ferrex-client-core/fixtures/catalog_directory/permitted.json"
        );
        const PAGE: &str = include_str!(
            "../../ferrex-client-core/fixtures/catalog_page/music.json"
        );
        let snapshot = serde_json::from_str::<
            ApiResponse<CatalogReply<Directory>>,
        >(DIRECTORY)
        .unwrap()
        .data
        .unwrap()
        .value
        .access;
        let account = snapshot.account_id;
        let now = crate::content_access::now().mono_us;
        let receipt = AccessReceipt::new(
            snapshot,
            AccessGrant::Lease {
                received_mono_us: now,
                deadline_mono_us: now + 30_000_000,
            },
        );
        // A valid body alone cannot authorize a private catalog on an
        // incompatible transport. Fail closed before exposing the directory.
        for headers in [
            "",
            "x-ferrex-catalog-version: 2\r\n",
            "x-ferrex-catalog-version: 1\r\nx-ferrex-catalog-version: 1\r\n",
        ] {
            let (url, server) = fake_server_with_headers(1, headers, |_| {
                ("200 OK", "application/json", DIRECTORY)
            });
            let client = ApiClient::new(url);
            client.set_token(Some(fake_token("scoped"))).await;
            client.publish_content_access(Some(receipt.clone()));
            let transport = client.catalog_connection(account).unwrap();
            assert!(
                matches!(transport.directory().await, Err(e) if e.failure == HistoryFailure::Unsupported)
            );
            server.join().unwrap();
        }
        let (url, server) = fake_server_with_headers(
            3,
            "x-ferrex-catalog-version: 1\r\n",
            |request| {
                let lower = request.to_ascii_lowercase();
                assert!(lower.contains("x-ferrex-catalog-version: 1\r\n"));
                assert!(lower.contains("authorization: bearer scoped\r\n"));
                let (status, body) = if request
                    .starts_with("GET /api/v1/catalog/libraries ")
                {
                    ("200 OK", DIRECTORY)
                } else if request.starts_with("POST /api/v1/catalog/page ") {
                    ("200 OK", PAGE)
                } else {
                    assert!(request.starts_with("POST /api/v1/catalog/open "));
                    ("401 Unauthorized", "{}")
                };
                (status, "application/json", body)
            },
        );
        let client = ApiClient::new(url);
        client.set_token(Some(fake_token("scoped"))).await;
        assert!(client.catalog_connection(account).is_err());
        client.publish_content_access(Some(receipt.clone()));
        assert!(client.catalog_connection(uuid::Uuid::new_v4()).is_err());
        let transport = client.catalog_connection(account).unwrap();
        let directory = transport.directory().await.unwrap();
        let grant = transport.grant().unwrap();
        let music = directory
            .libraries(&grant)
            .unwrap()
            .into_iter()
            .find(|f| f.family == "music")
            .unwrap();
        let page = directory.page(&music.id, 1).unwrap();
        let CatalogData::Page(titles) =
            transport.exchange(&page).await.unwrap().data
        else {
            panic!()
        };
        let rotations = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = rotations.clone();
        client.initialize_refresh_callback(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            async { Ok(fake_token("replacement")) }
        });
        let open = directory
            .open(
                &titles.titles[0],
                CatalogOptions {
                    outputs: Outputs {
                        audio: true,
                        ..Outputs::default()
                    },
                    presentation: Presentation::Audio,
                    ..CatalogOptions::default()
                },
            )
            .unwrap();
        let error = transport.exchange(&open).await.unwrap_err();
        assert_eq!(error.failure, HistoryFailure::Reauthentication);
        assert_eq!(error.delivery, Delivery::Rejected);
        assert_eq!(rotations.load(Ordering::SeqCst), 0);
        server.join().unwrap();
        client.set_token(None).await;
        client.set_token(Some(fake_token("different-login"))).await;
        client.publish_content_access(Some(receipt));
        assert!(client.catalog_connection(account).is_ok());
        assert_eq!(
            transport.exchange(&page).await.unwrap_err().failure,
            HistoryFailure::IdentityChanged
        );
    }

    #[tokio::test]
    async fn story_opt_out_hides_shortcuts_for_this_login() {
        let (url, server) =
            fake_server_with_headers(1, "X-Ferrex-Story: off\r\n", |request| {
                assert!(
                    request.starts_with("GET /api/v1/users/me/content-access ")
                );
                (
                    "200 OK",
                    "application/json",
                    r#"{"status":"success","data":{
                    "account_id":"00000000-0000-4000-8000-000000000acc",
                    "server_id":"00000000-0000-4000-8000-00000000005e",
                    "policy_revision":7,"corpus_revision":11,
                    "permitted_library_ids":[],
                    "verified_at":"2023-11-14T22:13:20Z",
                    "expires_at":"2023-11-15T22:13:20Z"
                }}"#,
                )
            });
        let client = ApiClient::new(url);
        let mut token = fake_token("viewer");
        token.user_id =
            Some("00000000-0000-4000-8000-000000000acc".parse().unwrap());
        client.set_token(Some(token)).await;
        assert!(client.story_supported());
        client.verify_content_access("0".repeat(32)).await.unwrap();
        assert!(!client.story_supported());
        assert!(!client.story_management_allowed());
        server.join().unwrap();
        client.set_token(None).await;
        assert!(client.story_supported());
    }

    #[tokio::test]
    async fn story_transport_binds_the_login_and_validates_partial_content() {
        use crate::history::HistoryFailure;
        use ferrex_core::api::types::{
            ApiResponse,
            catalog::{CatalogReply, Directory},
            story::*,
        };
        use ferrex_presentation::access_lease::{AccessGrant, AccessReceipt};
        let snapshot = serde_json::from_str::<
            ApiResponse<CatalogReply<Directory>>,
        >(include_str!(
            "../../ferrex-client-core/fixtures/catalog_directory/permitted.json"
        ))
        .unwrap()
        .data
        .unwrap()
        .value
        .access;
        let account = snapshot.account_id;
        let now = crate::content_access::now().mono_us;
        let receipt = AccessReceipt::new(
            snapshot,
            AccessGrant::Lease {
                received_mono_us: now,
                deadline_mono_us: now + 30_000_000,
            },
        );
        let file = Uuid::from_u128(1);
        let reel = Uuid::from_u128(2);
        let old_server = Uuid::from_u128(3);
        let (origin, worker) = fake_server_with_headers(
            8,
            "Content-Range: bytes 3-6/10\r\n",
            move |request| {
                let lower = request.to_ascii_lowercase();
                assert!(lower.contains("authorization: bearer story-user\r\n"));
                let body = request.split_once("\r\n\r\n").unwrap().1;
                let source = r#"{"status":"success","data":{"file_id":"00000000-0000-0000-0000-000000000001","revision":"A","enabled":true,"can_manage":true}}"#;
                if request.starts_with(&format!(
                    "GET /api/v1/story/source/{old_server} "
                )) {
                    return ("404 Not Found", "text/plain", "old");
                }
                let reply = if request
                    .starts_with(&format!("GET /api/v1/story/source/{file} "))
                {
                    source
                } else if request.starts_with("PUT /api/v1/story/settings ") {
                    assert!(
                        serde_json::from_str::<StorySettings>(body)
                            .unwrap()
                            .enabled
                    );
                    r#"{"status":"success","data":{"enabled":true}}"#
                } else if request.starts_with("POST /api/v1/story/coverage ") {
                    let saved: StoryCoverage =
                        serde_json::from_str(body).unwrap();
                    assert_eq!(saved.file_id, file);
                    assert_eq!(saved.spans[0].start_ms, 22_000);
                    source
                } else if request.starts_with("POST /api/v1/story/context ") {
                    let pause: StoryPreview =
                        serde_json::from_str(body).unwrap();
                    assert_eq!(pause.mode, StoryMode::Callback);
                    assert!(!pause.include_earlier && pause.query.is_none());
                    assert_eq!(pause.language.as_deref(), Some("fr"));
                    r#"{"status":"success","data":{"dialogue":"available","line":{"text":"The map!","source_ms":29000},"authored":false,"callback":"no_match","thread":"no_match","can_search":true,"threads":{"phrases":[]},"recent_ms":3000,"includes_earlier":false,"can_include_earlier":false}}"#
                } else if request.starts_with("POST /api/v1/story/preview ") {
                    let preview: StoryPreview =
                        serde_json::from_str(body).unwrap();
                    assert_eq!(preview.mode, StoryMode::Thread);
                    assert_eq!(preview.audio_language.as_deref(), Some("ita"));
                    assert_eq!(preview.language.as_deref(), Some("fr"));
                    assert_eq!(preview.revision, "A");
                    assert_eq!(preview.query.as_deref(), Some("the map"));
                    r#"{"status":"success","data":{"reel":{"id":"00000000-0000-0000-0000-000000000002","bytes":10,"clips":1,"duration_ms":7200,"next_offset":8}}}"#
                } else {
                    assert!(request.starts_with(&format!(
                        "GET /api/v1/story/reels/{reel} "
                    )));
                    assert!(lower.contains("range: bytes=3-6\r\n"));
                    assert!(lower.contains("accept-encoding: identity\r\n"));
                    return ("206 Partial Content", "video/mp4", "clip");
                };
                ("200 OK", "application/json", reply)
            },
        );
        let client = ApiClient::new(origin);
        assert!(!client.story_management_allowed());
        client.set_token(Some(fake_token("story-user"))).await;
        assert!(client.story_management_allowed());
        assert!(client.story_connection(account).is_err());
        client.publish_content_access(Some(receipt.clone()));
        let story = client.story_connection(account).unwrap();
        assert_eq!(
            story.source(old_server).await.unwrap_err().status,
            Some(404)
        );
        story.set_enabled(true).await.unwrap();
        let source = story.source(file).await.unwrap();
        assert!(source.can_manage);
        assert!(
            !source.pause_context,
            "old servers don't opt into new requests"
        );
        story
            .coverage(&StoryCoverage {
                file_id: file,
                revision: source.revision.clone(),
                spans: vec![StoryRange {
                    start_ms: 22_000,
                    end_ms: 29_200,
                }],
            })
            .await
            .unwrap();
        let mut pause = StoryPreview {
            file_id: file,
            revision: source.revision.clone(),
            position_ms: 30_000,
            mode: StoryMode::Callback,
            query: None,
            offset: 0,
            language: Some("fr".into()),
            audio_language: None,
            include_earlier: false,
        };
        assert_eq!(story.context(&pause).await.unwrap().recent_ms, 3000);
        pause.position_ms = 28_000;
        assert_eq!(
            story.context(&pause).await.unwrap_err().failure,
            HistoryFailure::Protocol
        );
        let replay = story
            .preview(&StoryPreview {
                file_id: file,
                revision: source.revision,
                position_ms: 40_000,
                mode: StoryMode::Thread,
                include_earlier: false,
                query: Some("the map".to_owned()),
                offset: 0,
                language: Some("fr".into()),
                audio_language: Some("ita".into()),
            })
            .await
            .unwrap()
            .reel
            .unwrap();
        assert_eq!(story.range(&replay, 3, 6).await.unwrap(), b"clip");
        assert!(story.range(&replay, 3, 10).await.is_err());
        assert!(story.range(&replay, 5, 3).await.is_err());
        worker.join().unwrap();
        let mut limited = fake_token("pin-viewing");
        limited.scope = ferrex_core::domain::users::auth::domain::value_objects::SessionScope::Playback;
        client.set_refreshed_token(limited).await;
        assert!(!client.story_management_allowed());
        for denied in [
            story.set_enabled(false).await.unwrap_err(),
            story.saved(file).await.unwrap_err(),
            story.delete_edit(file).await.unwrap_err(),
        ] {
            assert_eq!(denied.failure, HistoryFailure::AccessDenied);
            assert_eq!(
                denied.delivery,
                crate::history::Delivery::NotDispatched
            );
        }
        client.set_token(None).await;
        client.set_token(Some(fake_token("second-login"))).await;
        client.publish_content_access(Some(receipt));
        assert!(!story.current());
        assert_eq!(
            story.range(&replay, 0, 0).await.unwrap_err().failure,
            HistoryFailure::IdentityChanged
        );
    }

    // Real loopback HTTP exercises reqwest's header replacement and body replay.
    fn fake_server(
        count: usize,
        handler: impl Fn(String) -> (&'static str, &'static str, &'static str)
        + Send
        + Sync
        + 'static,
    ) -> (String, std::thread::JoinHandle<()>) {
        fake_server_with_headers(count, "", handler)
    }

    fn fake_server_with_headers(
        count: usize,
        headers: &'static str,
        handler: impl Fn(String) -> (&'static str, &'static str, &'static str)
        + Send
        + Sync
        + 'static,
    ) -> (String, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let handler = Arc::new(handler);
        let join = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let mut workers = Vec::new();
            while workers.len() < count {
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock =>
                    {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "missing HTTP request"
                        );
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                let handler = Arc::clone(&handler);
                workers.push(std::thread::spawn(move || {
                    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    let mut bytes = Vec::new();
                    let mut buffer = [0; 2048];
                    loop {
                        let read = stream.read(&mut buffer).unwrap();
                        assert_ne!(read, 0);
                        bytes.extend_from_slice(&buffer[..read]);
                        if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                            let headers = String::from_utf8_lossy(&bytes[..end]);
                            let length = headers.lines().find_map(|line| {
                                line.to_ascii_lowercase().strip_prefix("content-length: ")
                                    .and_then(|value| value.parse::<usize>().ok())
                            }).unwrap_or(0);
                            if bytes.len() >= end + 4 + length { break; }
                        }
                    }
                    let (status, content_type, body) = handler(String::from_utf8(bytes).unwrap());
                    write!(stream, "HTTP/1.1 {status}\r\n{headers}Content-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                }));
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        (url, join)
    }

    #[tokio::test]
    async fn sharing_is_bound_to_the_login_that_opened_the_picker() {
        use crate::history::HistoryFailure;
        use crate::sharing::{
            SetVisibilityRequest, SharingTarget, SharingVisibility,
        };
        let id = Uuid::new_v4();
        let (origin, worker) = fake_server(3, move |request| {
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer first\r\n")
            );
            let result = if request
                .starts_with(&format!("GET /api/v1/channels/{id}/visibility "))
            {
                r#"{"status":"success","data":{"visibility":"private","revision":19,"is_owner":true,"can_share_with_users":true}}"#
            } else if request.starts_with("GET /api/v1/sharing/users ") {
                r#"{"status":"success","data":[{"id":"00000000-0000-0000-0000-000000000001","display_name":"Alex","username":"alex"}]}"#
            } else {
                assert!(request.starts_with(&format!(
                    "PUT /api/v1/collections/{id}/visibility "
                )));
                let body = request.split_once("\r\n\r\n").unwrap().1;
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(body).unwrap(),
                    serde_json::json!({
                        "visibility":"shared","expected_revision":3,"shared_user_ids":["00000000-0000-0000-0000-000000000001"],
                    })
                );
                r#"{"status":"success","data":{"visibility":"shared","revision":4,"is_owner":true,"can_share_with_users":true,"shared_user_ids":["00000000-0000-0000-0000-000000000001"]}}"#
            };
            ("200 OK", "application/json", result)
        });
        let client = ApiClient::new(origin);
        client.set_token(Some(fake_token("first"))).await;
        let editor = client.sharing_session().unwrap();
        let settings = editor.read(SharingTarget::Channel(id)).await.unwrap();
        assert!(
            settings.can_share_with_users
                && settings.shared_user_ids.is_empty()
        );
        let users = editor.users().await.unwrap();
        let change = SetVisibilityRequest {
            record_listens: None,
            music_assistant: None,
            channel_progress: None,
            visibility: SharingVisibility::Shared,
            expected_revision: 3,
            shared_user_ids: vec![users[0].id],
        };
        let saved = editor
            .save(SharingTarget::Collection(id), &change)
            .await
            .unwrap();
        assert_eq!(saved.shared_user_ids, change.shared_user_ids);
        worker.join().unwrap();
        client.set_token(Some(fake_token("second"))).await;
        assert!(!editor.current());
        assert_eq!(
            editor.users().await.unwrap_err().failure,
            HistoryFailure::IdentityChanged
        );
        assert_eq!(
            editor
                .save(SharingTarget::Collection(id), &change)
                .await
                .unwrap_err()
                .failure,
            HistoryFailure::IdentityChanged
        );
    }

    #[tokio::test]
    async fn artwork_source_metadata_survives_cold_read_replay_and_old_response_contract()
     {
        use crate::artwork::*;
        let iid = Uuid::new_v4();
        let entity = Uuid::new_v4();
        let crop = ArtworkCrop {
            x: 3334,
            y: 3334,
            width: 3333,
            height: 3333,
        };
        let command = UpdateArtworkRequest {
            command_id: Uuid::new_v4(),
            expected_revision: 3,
            poster: None,
            backdrop: None,
            thumbnail: Some(ArtworkOverride {
                source: ArtworkSelection::Existing { iid },
                crop,
            }),
        };
        let original = serde_json::to_string(&command).unwrap();
        let expected_body = original.clone();
        let (url, server) = fake_server(5, move |request| {
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer source-fixture")
            );
            if request.starts_with("GET /api/v1/native-capabilities") {
                (
                    "200 OK",
                    "application/json",
                    r#"{"status":"success","data":{"schema_version":1,"server_id":"00000000-0000-0000-0000-000000000001","artwork":{"version":1,"source_metadata_version":1}}}"#,
                )
            } else {
                if request.starts_with("PUT ") {
                    assert_eq!(
                        request.split_once("\r\n\r\n").unwrap().1,
                        expected_body
                    );
                } else {
                    assert!(request.starts_with(&format!(
                        "GET /api/v1/artwork/collection/{entity}"
                    )));
                }
                let body = serde_json::json!({"status":"success","data":{"revision":4,"poster":null,"backdrop":null,
                    "thumbnail":{"iid":iid,"origin":"selected","crop":crop,"image_source":{"kind":"catalog","category":"poster"}}}}).to_string();
                (
                    "200 OK",
                    "application/json",
                    Box::leak(body.into_boxed_str()),
                )
            }
        });
        let client = ApiClient::new(url.clone());
        client.set_token(Some(fake_token("source-fixture"))).await;
        let session = client.artwork_session().await.unwrap();
        assert_eq!(session.source_metadata_version(), Some(1));
        let saved = session
            .save(ArtworkEntity::Collection, entity, &command)
            .await
            .unwrap();
        let fresh = ApiClient::new(url);
        fresh.set_token(Some(fake_token("source-fixture"))).await;
        let fresh_session = fresh.artwork_session().await.unwrap();
        let cold = fresh_session
            .read(ArtworkEntity::Collection, entity)
            .await
            .unwrap();
        assert_eq!(saved, cold);
        let variant = cold.thumbnail.as_ref().unwrap();
        assert_eq!((variant.iid, variant.crop), (iid, crop));
        assert_eq!(
            variant.image_size(ArtworkImageCategory::Thumbnail, None, true),
            Some(ferrex_model::ImageSize::poster())
        );
        assert_eq!(
            fresh_session
                .save(ArtworkEntity::Collection, entity, &command)
                .await
                .unwrap(),
            cold
        );
        assert_eq!(serde_json::to_string(&command).unwrap(), original);
        #[derive(serde::Deserialize)]
        struct OldVariant {
            iid: Uuid,
            crop: ArtworkCrop,
        }
        let old: OldVariant =
            serde_json::from_value(serde_json::to_value(variant).unwrap())
                .unwrap();
        assert_eq!((old.iid, old.crop), (iid, crop));
        server.join().unwrap();
    }

    #[tokio::test]
    async fn artwork_raw_upload_and_null_delete_keep_captured_auth() {
        use crate::artwork::*;
        let upload_id = Uuid::new_v4();
        let iid = Uuid::new_v4();
        let (url, server) = fake_server(3, move |request| {
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer artwork-test")
            );
            if request.starts_with("GET /api/v1/native-capabilities") {
                (
                    "200 OK",
                    "application/json",
                    r#"{"status":"success","data":{"schema_version":1,"server_id":"00000000-0000-0000-0000-000000000001","artwork":{"version":1}}}"#,
                )
            } else if request.starts_with("POST ") {
                assert!(
                    request.contains(&format!(
                        "/api/v1/artwork/uploads/{upload_id}"
                    ))
                );
                assert!(
                    request
                        .to_ascii_lowercase()
                        .contains("content-type: application/octet-stream")
                );
                assert!(request.ends_with("raw-image-body"));
                let response = format!(
                    r#"{{"status":"success","data":{{"upload_id":"{upload_id}","iid":"{iid}","width":40,"height":20,"expires_at":"2030-01-01T00:00:00Z"}}}}"#
                );
                (
                    "200 OK",
                    "application/json",
                    Box::leak(response.into_boxed_str()),
                )
            } else {
                assert!(request.starts_with("DELETE "));
                (
                    "200 OK",
                    "application/json",
                    r#"{"status":"success","data":null}"#,
                )
            }
        });
        let client = ApiClient::new(url);
        client.set_token(Some(fake_token("artwork-test"))).await;
        let session = client.artwork_session().await.unwrap();
        assert_eq!(session.source_metadata_version(), None);
        assert_eq!(
            session
                .upload(upload_id, b"raw-image-body")
                .await
                .unwrap()
                .iid,
            iid
        );
        session.cancel(upload_id).await.unwrap();
        server.join().unwrap();
        client.set_token(None).await;
        assert!(!session.current());
        assert_eq!(
            session
                .read(ArtworkEntity::Collection, Uuid::new_v4())
                .await
                .unwrap_err()
                .delivery,
            crate::history::Delivery::NotDispatched
        );
    }

    #[tokio::test]
    async fn simultaneous_401s_rotate_once_and_replace_authorization() {
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let (url, server) = fake_server(4, move |request| {
            let headers = request.to_ascii_lowercase();
            assert_eq!(headers.matches("authorization:").count(), 1);
            if headers.contains("bearer old") {
                barrier.wait();
                ("401 Unauthorized", "text/plain", "expired")
            } else {
                assert!(headers.contains("bearer new"));
                (
                    "200 OK",
                    "application/json",
                    r#"{"status":"success","data":"ok"}"#,
                )
            }
        });
        let client = ApiClient::new(url);
        client.set_token(Some(fake_token("old"))).await;
        let rotations = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = Arc::clone(&rotations);
        let publisher = client.clone();
        client.initialize_refresh_callback(move |expected| {
            assert_eq!(expected, "old");
            let publisher = publisher.clone();
            let count = Arc::clone(&count);
            async move {
                count.fetch_add(1, Ordering::SeqCst);
                let token = fake_token("new");
                publisher.set_refreshed_token(token.clone()).await;
                Ok(token)
            }
        });
        let (first, second) = tokio::join!(
            client.get::<String>("test"),
            client.get::<String>("test")
        );
        assert_eq!(first.unwrap(), "ok");
        assert_eq!(second.unwrap(), "ok");
        assert_eq!(rotations.load(Ordering::SeqCst), 1);
        server.join().unwrap();
    }

    #[tokio::test]
    async fn binary_and_no_content_requests_share_bounded_recovery() {
        let (url, server) = fake_server(12, |request| {
            let headers = request.to_ascii_lowercase();
            assert_eq!(headers.matches("authorization:").count(), 1);
            if headers.contains("bearer old") {
                ("401 Unauthorized", "text/plain", "expired")
            } else if request.starts_with("POST /api/v1/empty") {
                ("204 No Content", "text/plain", "")
            } else {
                assert!(headers.contains("bearer new"));
                ("200 OK", "application/octet-stream", "payload")
            }
        });
        let client = ApiClient::new(url);
        let publisher = client.clone();
        client
            .set_refresh_callback(move |expected| {
                assert_eq!(expected, "old");
                let publisher = publisher.clone();
                async move {
                    let token = fake_token("new");
                    publisher.set_refreshed_token(token.clone()).await;
                    Ok(token)
                }
            })
            .await;
        for method in 0..6 {
            client.set_token(Some(fake_token("old"))).await;
            match method {
                0 => assert_eq!(
                    client.get_bytes("binary", None).await.unwrap(),
                    b"payload"
                ),
                1 => assert_eq!(
                    &client.get_rkyv("binary", None).await.unwrap()[..],
                    b"payload"
                ),
                2 => assert_eq!(
                    &client
                        .post_rkyv("binary", b"body".to_vec())
                        .await
                        .unwrap()[..],
                    b"payload"
                ),
                3 => {
                    let request = client
                        .build_request(
                            client
                                .client
                                .get(client.build_url("binary"))
                                .bearer_auth("previous-header"),
                        )
                        .await;
                    assert_eq!(
                        client.execute_rkyv_request(request).await.unwrap(),
                        b"payload"
                    );
                }
                4 => {
                    let query = ImageQuery {
                        iid: Uuid::nil(),
                        imz: ferrex_model::image::ImageSize::Poster(
                            ferrex_model::image::PosterSize::W185,
                        ),
                    };
                    assert!(
                        matches!(client.get_image("binary", query).await.unwrap(), ImageFetchResult::Ready(bytes) if bytes == b"payload")
                    );
                }
                _ => client.post_no_content("empty", &()).await.unwrap(),
            }
        }
        server.join().unwrap();
    }

    #[tokio::test]
    async fn image_requests_preserve_retry_after_without_reporting_an_outage() {
        use crate::{adapters::ApiClientAdapter, services::api::ApiService};
        use ferrex_player_foundation::repository::RepositoryError;
        let (url, server) =
            fake_server_with_headers(2, "Retry-After: 73\r\n", |_| {
                ("503 Busy", "text/plain", "service is busy")
            });
        let client = Arc::new(ApiClient::new(url));
        client.set_token(Some(fake_token("current"))).await;
        let mut signals = client.connection_signals();
        let adapter = ApiClientAdapter::new(client.clone());
        let expected = Duration::from_secs(73);
        assert!(matches!(adapter.get_bytes("image", None).await,
            Err(RepositoryError::RetryAfter { status: 503, delay }) if delay == expected));
        let error = client.post_image_manifest(Vec::new()).await.unwrap_err();
        assert!(matches!(error.downcast_ref::<RepositoryError>(),
            Some(RepositoryError::RetryAfter {status:503, delay}) if *delay == expected));
        assert!(signals.try_recv().is_err());
        server.join().unwrap();
    }

    #[tokio::test]
    async fn only_the_bound_bridge_can_report_a_transport_failure_with_http_502()
     {
        use ferrex_presentation::connection_lifecycle::ConnectionFailure;
        let (url, server) = fake_server_with_headers(
            4,
            "X-Ferrex-Direct-Unavailable: 1\r\n",
            |_| ("502 Bad Gateway", "text/plain", "no answer"),
        );
        let mut client = ApiClient::new(url);
        client.set_token(Some(fake_token("current"))).await;
        for expected in [
            ConnectionFailure::Http { status: 502 },
            ConnectionFailure::Network,
        ] {
            assert_eq!(client.probe_setup_status().await.err(), Some(expected));
            assert_eq!(
                client.verify_content_access("fixture".into()).await.err(),
                Some(expected)
            );
            client.expected_server_id = Some(Uuid::nil());
        }
        server.join().unwrap();
    }

    /// A proxy answers for a server that is away. The caller gets that answer,
    /// and the lifecycle hears of the outage. An answer our server gave itself
    /// is none, and an image still reports nothing.
    #[tokio::test]
    async fn a_proxys_answer_for_an_absent_server_reports_unreachable() {
        for (headers, away) in [("", true), ("X-Ferrex-Boot: one\r\n", false)] {
            let (url, server) = fake_server_with_headers(2, headers, |_| {
                ("502 Bad Gateway", "text/html", "no answer")
            });
            let client = ApiClient::new(url);
            client.set_token(Some(fake_token("current"))).await;
            let mut signals = client.connection_signals();
            let error = client.get_bytes("image", None).await.unwrap_err();
            assert_eq!(
                error.downcast_ref::<HttpStatusError>().unwrap().status,
                502
            );
            assert!(signals.try_recv().is_err(), "an image says nothing");
            let error = client.get::<String>("test").await.unwrap_err();
            assert_eq!(
                error.downcast_ref::<HttpStatusError>().unwrap().status,
                502
            );
            assert_eq!(
                matches!(
                    signals.try_recv(),
                    Ok(ConnectionSignal::Unreachable { .. })
                ),
                away
            );
            server.join().unwrap();
        }
    }

    /// D6: image bytes and the image manifest are no reachability evidence,
    /// as on Android: unanswered, they report nothing, while any other
    /// request reports `Unreachable`.
    #[tokio::test]
    async fn unanswered_image_requests_report_no_unreachable() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let client = ApiClient::new(format!("http://{closed}"));
        client.set_token(Some(fake_token("current"))).await;
        let mut signals = client.connection_signals();
        let query = ImageQuery {
            iid: Uuid::nil(),
            imz: ferrex_model::image::ImageSize::Poster(
                ferrex_model::image::PosterSize::W185,
            ),
        };
        assert!(client.get_bytes("image", None).await.is_err());
        assert!(client.get_image("image", query).await.is_err());
        assert!(client.post_image_manifest(Vec::new()).await.is_err());
        assert!(signals.try_recv().is_err(), "no reachability report");
        assert!(client.get_rkyv("binary", None).await.is_err());
        assert!(matches!(
            signals.try_recv(),
            Ok(ConnectionSignal::Unreachable { .. })
        ));
    }

    #[tokio::test]
    async fn a_connection_too_slow_for_the_first_megabyte_is_measured() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/film", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket.read(&mut [0; 4096]).await;
            let head = "HTTP/1.1 206 Partial Content\r\n\
                        content-length: 8388608\r\n\r\n";
            socket.write_all(head.as_bytes()).await.unwrap();
            // Far less than the two seconds the client waits, since a busy
            // computer adds to it.
            tokio::time::sleep(Duration::from_millis(900)).await;
            // Half a megabyte a second.
            let mut pace = tokio::time::interval(Duration::from_millis(62));
            loop {
                pace.tick().await;
                if socket.write_all(&[0; 1 << 15]).await.is_err() {
                    return;
                }
            }
        });
        let client = ApiClient::new("http://127.0.0.1".into());
        let url = url.parse().unwrap();
        let within = Duration::from_secs(2);
        let measured = client.measure(url, Vec::new(), 8 << 20, within);
        let (bytes, ms) = measured.await.unwrap();
        server.abort();
        let speed = bytes * 8000 / ms.max(1);
        assert!((2_000_000..6_000_000).contains(&speed), "{speed} b/s");
        // The wait at the start took nothing from the two seconds.
        assert!(ms >= 1200, "{ms} ms");
    }

    #[tokio::test]
    async fn refresh_completion_cannot_restore_logged_out_or_replaced_session()
    {
        for replacement in [None, Some(fake_token("different-login"))] {
            let (url, server) = fake_server(1, |_| {
                ("401 Unauthorized", "text/plain", "expired")
            });
            let client = ApiClient::new(url);
            client.set_token(Some(fake_token("old"))).await;
            let publisher = client.clone();
            let next = replacement.clone();
            client
                .set_refresh_callback(move |expected| {
                    assert_eq!(expected, "old");
                    let publisher = publisher.clone();
                    let next = next.clone();
                    async move {
                        publisher.set_token(next).await;
                        Ok(fake_token("stale-result"))
                    }
                })
                .await;
            let error = client.get::<String>("test").await.unwrap_err();
            assert_eq!(
                error.downcast_ref::<HttpStatusError>().unwrap().status,
                StatusCode::UNAUTHORIZED
            );
            assert_eq!(
                client.get_token().await.map(|token| token.access_token),
                replacement.map(|token| token.access_token)
            );
            server.join().unwrap();
        }
    }

    #[tokio::test]
    async fn delayed_success_cannot_deliver_a_previous_accounts_content() {
        for replacement in [None, Some(fake_token("different-login"))] {
            let (started, started_rx) = tokio::sync::oneshot::channel();
            let started = Arc::new(std::sync::Mutex::new(Some(started)));
            let (release, release_rx) = std::sync::mpsc::channel();
            let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
            let (url, server) = fake_server(1, move |request| {
                assert!(request.to_ascii_lowercase().contains("bearer old"));
                started.lock().unwrap().take().unwrap().send(()).unwrap();
                release_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
                (
                    "200 OK",
                    "application/json",
                    r#"{"status":"success","data":"private previous-account content"}"#,
                )
            });
            let client = ApiClient::new(url);
            client.set_token(Some(fake_token("old"))).await;
            let pending_client = client.clone();
            let pending = tokio::spawn(async move {
                pending_client.get::<String>("private").await
            });
            started_rx.await.unwrap();
            client.set_token(replacement.clone()).await;
            release.send(()).unwrap();
            assert!(
                pending
                    .await
                    .unwrap()
                    .unwrap_err()
                    .to_string()
                    .contains("Account changed")
            );
            assert_eq!(
                client.get_token().await.map(|t| t.access_token),
                replacement.map(|t| t.access_token)
            );
            server.join().unwrap();
        }
    }

    #[tokio::test]
    async fn second_401_is_bounded_and_does_not_clear_published_token() {
        let (url, server) =
            fake_server(2, |_| ("401 Unauthorized", "text/plain", "denied"));
        let client = ApiClient::new(url);
        client.set_token(Some(fake_token("old"))).await;
        let publisher = client.clone();
        let rotations = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = Arc::clone(&rotations);
        client
            .set_refresh_callback(move |expected| {
                assert_eq!(expected, "old");
                let publisher = publisher.clone();
                let count = Arc::clone(&count);
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    let token = fake_token("new");
                    publisher.set_refreshed_token(token.clone()).await;
                    Ok(token)
                }
            })
            .await;
        assert!(client.get::<String>("test").await.is_err());
        assert_eq!(rotations.load(Ordering::SeqCst), 1);
        assert_eq!(client.get_token().await.unwrap().access_token, "new");
        server.join().unwrap();
    }

    #[tokio::test]
    async fn explicit_account_write_never_adopts_replacement_account() {
        let (url, server) = fake_server(1, |request| {
            assert!(request.starts_with("PUT /api/v1/users/me/preferences "));
            let headers = request.to_ascii_lowercase();
            assert_eq!(headers.matches("authorization:").count(), 1);
            assert!(headers.contains("authorization: bearer old"));
            assert!(!headers.contains("different-login"));
            assert!(request.ends_with(r#"{"auto_login_enabled":false}"#));
            ("401 Unauthorized", "text/plain", "expired")
        });
        let client = ApiClient::new(url);
        client.set_token(Some(fake_token("old"))).await;
        let captured = client.get_token().await.unwrap().access_token;
        // The account changes after the operation captures its authority, but
        // before the API starts preparing/sending its HTTP request.
        client.set_token(Some(fake_token("different-login"))).await;
        client.initialize_refresh_callback(|_| async {
            panic!(
                "a stale account write must not refresh the replacement session"
            )
        });
        let error = client
            .put_with_access_token::<_, serde_json::Value>(
                "users/me/preferences",
                &serde_json::json!({"auto_login_enabled": false}),
                &captured,
            )
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<HttpStatusError>().unwrap().status,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            client.get_token().await.unwrap().access_token,
            "different-login"
        );
        server.join().unwrap();
    }

    #[tokio::test]
    async fn public_401_does_not_refresh_or_invalidate_session() {
        let (url, server) = fake_server(1, |request| {
            assert!(!request.to_ascii_lowercase().contains("authorization:"));
            ("401 Unauthorized", "text/plain", "denied")
        });
        let client = ApiClient::new(url);
        client.set_token(Some(fake_token("old"))).await;
        client
            .set_refresh_callback(|_| async {
                panic!("public request must not refresh")
            })
            .await;
        assert!(client.get_public::<String>("test").await.is_err());
        assert_eq!(client.get_token().await.unwrap().access_token, "old");
        server.join().unwrap();
    }

    #[tokio::test]
    async fn transient_refresh_failure_preserves_session() {
        let (url, server) =
            fake_server(1, |_| ("401 Unauthorized", "text/plain", "expired"));
        let client = ApiClient::new(url);
        client.set_token(Some(fake_token("old"))).await;
        client
            .set_refresh_callback(|_| async {
                anyhow::bail!("temporary transport failure")
            })
            .await;
        assert!(client.get::<String>("test").await.is_err());
        assert_eq!(client.get_token().await.unwrap().access_token, "old");
        server.join().unwrap();
    }

    fn uuid(value: &str) -> Uuid {
        Uuid::parse_str(value).expect("valid uuid")
    }

    #[test]
    fn api_error_envelope_on_http_success_surfaces_server_detail() {
        let error = decode_api_response::<String>(ApiResponse::error(
            "library deletion blocked by provenance".to_string(),
        ))
        .expect_err(
            "error envelope must not be treated as a successful request",
        );

        assert_eq!(error.to_string(), "library deletion blocked by provenance");
    }

    #[test]
    fn api_success_envelope_returns_payload() {
        assert_eq!(
            decode_api_response(ApiResponse::success("deleted".to_string()))
                .expect("success envelope should return data"),
            "deleted"
        );
    }

    #[test]
    fn collection_paths_use_shared_route_constants() {
        let collection_id =
            CollectionId::from(uuid("018f0c8a-2eab-7f03-a989-1fd8f8f03a11"));

        assert_eq!(
            ApiClient::collection_path(v1::collections::ITEM, collection_id),
            "/api/v1/collections/018f0c8a-2eab-7f03-a989-1fd8f8f03a11"
        );
        assert_eq!(
            ApiClient::collection_path(v1::collections::ITEMS, collection_id),
            "/api/v1/collections/018f0c8a-2eab-7f03-a989-1fd8f8f03a11/items"
        );
        assert_eq!(
            ApiClient::collection_path(
                v1::collections::MANUAL_REORDER_ITEMS,
                collection_id,
            ),
            "/api/v1/collections/018f0c8a-2eab-7f03-a989-1fd8f8f03a11/items:reorder"
        );
        assert_eq!(
            ApiClient::collection_path(
                v1::collections::RULE_REFRESH,
                collection_id,
            ),
            "/api/v1/collections/018f0c8a-2eab-7f03-a989-1fd8f8f03a11/rule:refresh"
        );

        let client = ApiClient::new("https://ferrex.example/api/v1".into());
        assert_eq!(
            client.build_url(v1::shelves::PIN_PLACEMENT),
            "https://ferrex.example/api/v1/shelves/placements:pin"
        );
        assert_eq!(
            client.build_url(v1::collections::tmdb::LIST),
            "https://ferrex.example/api/v1/collections/tmdb/lists"
        );
    }

    #[test]
    fn collection_contract_dtos_round_trip_through_json() {
        let media_id = MediaID::Movie(MovieID(uuid(
            "018f0c8a-2eab-7f03-a989-1fd8f8f03a12",
        )));
        let create = CreateCollectionRequest {
            title: "Favorites".into(),
            description: Some("Movies to revisit".into()),
            kind: CollectionKind::Manual,
            source: CollectionSource::Manual,
            owner: CollectionOwner::default(),
            scope: CollectionScope::User,
            visibility: CollectionVisibility::Private,
            presentation: CollectionPresentationMode::Playlist,
            media_scope: CollectionMediaScope::ExplicitItems {
                item_keys: vec![CollectionMemberKey::for_media(&media_id)],
            },
            duplicate_policy: CollectionDuplicatePolicy::RejectDuplicates,
            artwork: CollectionArtwork::default(),
            theme: CollectionTheme::default(),
            provenance: None,
            rule: None,
        };
        let decoded: CreateCollectionRequest = serde_json::from_str(
            &serde_json::to_string(&create).expect("serialize create request"),
        )
        .expect("deserialize create request");
        assert_eq!(decoded, create);

        let add = ManualAddCollectionItemsRequest {
            items: vec![CollectionManualAddItem {
                media_id,
                title_override: Some("Arrival".into()),
                position: Some(7),
            }],
            duplicate_policy: Some(CollectionDuplicatePolicy::RejectDuplicates),
            expected_revision: Some(3),
        };
        let decoded: ManualAddCollectionItemsRequest = serde_json::from_str(
            &serde_json::to_string(&add).expect("serialize add request"),
        )
        .expect("deserialize add request");
        assert_eq!(decoded, add);

        let shelf = PinShelfPlacementRequest {
            collection_id: CollectionId::from(uuid(
                "018f0c8a-2eab-7f03-a989-1fd8f8f03a13",
            )),
            surface: ShelfSurface::Home,
            shelf_key: "home.hero".into(),
            pinned: true,
            position: Some(1),
            presentation: Some(CollectionPresentationMode::Hero),
        };
        let decoded: PinShelfPlacementRequest = serde_json::from_str(
            &serde_json::to_string(&shelf).expect("serialize shelf request"),
        )
        .expect("deserialize shelf request");
        assert_eq!(decoded, shelf);
    }
    #[tokio::test]
    async fn personal_transport_old_capture_cannot_dispatch_as_a_new_login() {
        use crate::channels::{PersonalChannelCode, PersonalDelivery};
        let client = ApiClient::new("http://127.0.0.1:1".into());
        client.set_token(Some(fake_token("first"))).await;
        let lineage = client.capture_personal_lineage().unwrap();
        client.set_token(Some(fake_token("replacement"))).await;
        let error = client
            .personal_request::<String>(
                &lineage,
                reqwest::Method::POST,
                "/api/v1/watch/commands",
                &[],
                Some(br#"{"command_id":"immutable"}"#),
                true,
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, PersonalChannelCode::Authentication);
        assert_eq!(error.delivery, PersonalDelivery::NotDispatched);
    }

    #[tokio::test]
    async fn personal_transport_preserves_codes_without_guessing_rejection_or_retrying()
     {
        use crate::channels::{PersonalChannelCode, PersonalDelivery};
        let (url, server) = fake_server(3, |request| {
            assert!(request.contains("Bearer captured"));
            assert!(request.contains(
                r#"{"command_id":"unchanged","expected_revision":7}"#
            ));
            if request.starts_with("POST /api/v1/rejected") {
                (
                    "409 Conflict",
                    "application/json",
                    r#"{"error":{"code":"channel_preview_stale","status":409,"delivery":"rejected"}}"#,
                )
            } else if request.starts_with("POST /api/v1/structured") {
                (
                    "409 Conflict",
                    "application/json",
                    r#"{"error":{"code":"channel_preview_stale","message":"changed"}}"#,
                )
            } else {
                (
                    "409 Conflict",
                    "application/json",
                    r#"{"error":{"message":"channel_preview_stale"}}"#,
                )
            }
        });
        let client = ApiClient::new(url);
        client.set_token(Some(fake_token("captured"))).await;
        let lineage = client.capture_personal_lineage().unwrap();
        let body = br#"{"command_id":"unchanged","expected_revision":7}"#;
        let structured = client
            .personal_request::<String>(
                &lineage,
                reqwest::Method::POST,
                "/api/v1/structured",
                &[],
                Some(body),
                true,
            )
            .await
            .unwrap_err();
        assert_eq!(structured.code, PersonalChannelCode::PreviewStale);
        assert_eq!(structured.delivery, PersonalDelivery::Uncertain);
        let rejected = client
            .personal_request::<String>(
                &lineage,
                reqwest::Method::POST,
                "/api/v1/rejected",
                &[],
                Some(body),
                true,
            )
            .await
            .unwrap_err();
        assert_eq!(rejected.code, PersonalChannelCode::PreviewStale);
        assert_eq!(rejected.delivery, PersonalDelivery::Rejected);
        let text_only = client
            .personal_request::<String>(
                &lineage,
                reqwest::Method::POST,
                "/api/v1/text-only",
                &[],
                Some(body),
                true,
            )
            .await
            .unwrap_err();
        assert_eq!(text_only.code, PersonalChannelCode::Protocol);
        assert_eq!(text_only.delivery, PersonalDelivery::Uncertain);
        server.join().unwrap();
    }

    #[tokio::test]
    async fn personal_transport_retry_budget_rejection_requires_matching_proof()
    {
        use crate::channels::{PersonalChannelCode, PersonalDelivery};
        let (url, server) = fake_server(9, |request| {
            assert!(request.contains(r#"{"command_id":"immutable"}"#));
            match request
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
            {
                "/api/v1/watch" => (
                    "503 Service Unavailable",
                    "application/json",
                    r#"{"error":{"code":"watch_retry","message":"busy","status":503,"delivery":"rejected"}}"#,
                ),
                "/api/v1/channel" => (
                    "503 Service Unavailable",
                    "application/json",
                    r#"{"error":{"code":"channel_retry","status":503,"delivery":"rejected"}}"#,
                ),
                "/api/v1/mismatch" => (
                    "503 Service Unavailable",
                    "application/json",
                    r#"{"error":{"code":"watch_retry","status":500,"delivery":"rejected"}}"#,
                ),
                "/api/v1/ordinary" => (
                    "503 Service Unavailable",
                    "application/json",
                    r#"{"error":{"code":"channel_temporarily_unavailable","status":503,"delivery":"rejected"}}"#,
                ),
                "/api/v1/wrong-status" => (
                    "500 Internal Server Error",
                    "application/json",
                    r#"{"error":{"code":"watch_retry","status":500,"delivery":"rejected"}}"#,
                ),
                "/api/v1/no-status" => (
                    "503 Service Unavailable",
                    "application/json",
                    r#"{"error":{"code":"watch_retry","delivery":"rejected"}}"#,
                ),
                "/api/v1/uncertain" => (
                    "503 Service Unavailable",
                    "application/json",
                    r#"{"error":{"code":"watch_retry","status":503,"delivery":"uncertain"}}"#,
                ),
                "/api/v1/bare" => {
                    ("503 Service Unavailable", "text/plain", "watch_retry")
                }
                _ => ("503 Service Unavailable", "application/json", "{broken"),
            }
        });
        let client = ApiClient::new(url);
        client.set_token(Some(fake_token("captured"))).await;
        let lineage = client.capture_personal_lineage().unwrap();
        for path in [
            "watch",
            "channel",
            "mismatch",
            "ordinary",
            "wrong-status",
            "no-status",
            "uncertain",
            "bare",
            "malformed",
        ] {
            let error = client
                .personal_request::<String>(
                    &lineage,
                    reqwest::Method::POST,
                    &format!("/{path}"),
                    &[],
                    Some(br#"{"command_id":"immutable"}"#),
                    true,
                )
                .await
                .unwrap_err();
            assert_eq!(
                error.delivery,
                if matches!(path, "watch" | "channel") {
                    PersonalDelivery::Rejected
                } else {
                    PersonalDelivery::Uncertain
                },
                "{path}"
            );
            if path == "watch" {
                assert_eq!(
                    error.code,
                    PersonalChannelCode::OtherServer("watch_retry".into())
                );
                assert_eq!(error.message.as_deref(), Some("busy"));
                assert_eq!(error.status, Some(503));
            }
        }
        server.join().unwrap();
    }

    #[tokio::test]
    async fn later_http_retry_budget_rejection_preserves_original_uncertainty()
    {
        use crate::channels::{PersonalChannelCommandPort, PersonalDelivery};
        use ferrex_core::api::types::channels::{
            PersonalChannelCommand, PersonalChannelCommandRequest,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};
        use uuid::Uuid;
        let calls = AtomicUsize::new(0);
        let request = PersonalChannelCommandRequest {
            command_id: Uuid::from_u128(1),
            expected_mode_revision: 2,
            expected_session_revision: Some(3),
            expected_definition_revision: Some(1),
            device_id: Uuid::from_u128(4),
            command: PersonalChannelCommand::Resume {
                channel_id: Uuid::from_u128(5),
            },
        };
        let body = serde_json::to_vec(&request).unwrap();
        let expected = String::from_utf8(body.clone()).unwrap();
        let (url, server) = fake_server(2, move |received| {
            assert!(received.contains(&expected));
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                (
                    "500 Internal Server Error",
                    "application/json",
                    r#"{"error":{"code":"channel_request_uncertain","status":500,"delivery":"uncertain"}}"#,
                )
            } else {
                (
                    "503 Service Unavailable",
                    "application/json",
                    r#"{"error":{"code":"watch_retry","status":503,"delivery":"rejected"}}"#,
                )
            }
        });
        let client = ApiClient::new(url);
        client.set_token(Some(fake_token("captured"))).await;
        let lineage = client.capture_personal_lineage().unwrap();
        let mut port = PersonalChannelCommandPort::default();
        port.begin(request.clone()).unwrap();
        for delivery in
            [PersonalDelivery::Uncertain, PersonalDelivery::Rejected]
        {
            let error = client
                .personal_request::<String>(
                    &lineage,
                    reqwest::Method::POST,
                    "/api/v1/watch/bulk",
                    &[],
                    Some(&body),
                    true,
                )
                .await
                .unwrap_err();
            assert_eq!(error.delivery, delivery);
            assert!(port.observe_failure(&error));
            assert_eq!(port.pending.as_ref(), Some(&request));
        }
        server.join().unwrap();
    }

    #[tokio::test]
    async fn personal_transport_unauthorized_does_not_refresh_and_replay_a_command()
     {
        use crate::channels::{PersonalChannelCode, PersonalDelivery};
        let (url, server) = fake_server(1, |_| {
            (
                "401 Unauthorized",
                "application/json",
                r#"{"error":{"message":"expired"}}"#,
            )
        });
        let client = ApiClient::new(url);
        client.set_token(Some(fake_token("captured"))).await;
        let rotations = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = rotations.clone();
        client.initialize_refresh_callback(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            async { Ok(fake_token("replacement")) }
        });
        let lineage = client.capture_personal_lineage().unwrap();
        let error = client
            .personal_request::<String>(
                &lineage,
                reqwest::Method::POST,
                "/api/v1/watch/commands",
                &[],
                Some(b"{}"),
                true,
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, PersonalChannelCode::Authentication);
        assert_eq!(error.delivery, PersonalDelivery::Uncertain);
        assert_eq!(rotations.load(Ordering::SeqCst), 0);
        server.join().unwrap();
    }
}

#[cfg(test)]
mod endpoint_tests {
    use super::*;

    #[test]
    fn endpoint_normalization_preserves_path_identity_and_refuses_embedded_credentials()
     {
        assert_eq!(
            ApiClient::normalize_endpoint(
                " HTTPS://Example.COM:443/Ferrex/api/v2/ "
            )
            .unwrap(),
            "https://example.com/Ferrex"
        );
        assert_ne!(
            ApiClient::normalize_endpoint("http://server/Ferrex").unwrap(),
            ApiClient::normalize_endpoint("http://server/ferrex").unwrap()
        );
        for raw in [
            "",
            "file:///tmp",
            "https://user:secret@server",
            "http://server/?token=x",
            "http://server/#login",
        ] {
            assert!(ApiClient::normalize_endpoint(raw).is_err());
        }
    }

    #[tokio::test]
    async fn endpoint_retirement_revokes_old_and_new_captures_and_denies_token_republication()
     {
        let client = ApiClient::new("http://127.0.0.1:9".into());
        let token = AuthToken {
            access_token: "old".into(),
            refresh_token: "old-refresh".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        };
        client.set_token(Some(token.clone())).await;
        let before = client.capture_personal_lineage().unwrap();
        let companion = client.companion_session();
        client.retire_endpoint();
        assert!(
            client
                .check_native_lineage(
                    &before,
                    crate::history::Delivery::NotDispatched
                )
                .is_err()
        );
        assert!(companion.await.is_err());
        let after = client.capture_native_lineage().unwrap();
        assert!(
            client
                .check_native_lineage(
                    &after,
                    crate::history::Delivery::NotDispatched
                )
                .is_err()
        );
        client.set_token(Some(token.clone())).await;
        client.set_refreshed_token(token).await;
        assert!(client.get_token().await.is_none());
        assert!(client.get_auth_header().await.is_none());
        assert!(
            client
                .get::<serde_json::Value>("/api/v1/users/me")
                .await
                .unwrap_err()
                .to_string()
                .contains("Account changed")
        );
        assert!(!ApiClient::new(client.base_url().into()).is_retired());
    }
}

/// Never put the process-owned bridge capability in diagnostics.
pub fn diagnostic_endpoint(value: &str) -> &str {
    if value.contains("/__ferrex_connect/") {
        "<Ferrex direct bridge>"
    } else {
        value
    }
}

#[cfg(test)]
mod direct_scope_tests {
    use super::*;
    #[tokio::test]
    async fn route_replacement_retains_identity_but_never_retired_authority() {
        let descriptor = crate::ConnectionDescriptor {
            version: 1,
            server_id: uuid::Uuid::new_v4(),
            endpoint_key: "ab".repeat(32),
            addresses: vec!["media.example:33111".into()],
            directory_url: None,
            relay_url: None,
        };
        let profile = crate::ServerProfile::Direct { descriptor };
        let first_route = format!(
            "http://127.0.0.1:1234/__ferrex_connect/{}",
            "a".repeat(43)
        );
        let first =
            ApiClient::for_profile(&profile, first_route.clone()).unwrap();
        let old = first.capture_native_lineage().unwrap();
        first.retire_endpoint();
        let next_route = format!(
            "http://127.0.0.1:5678/__ferrex_connect/{}",
            "b".repeat(43)
        );
        let next = ApiClient::for_profile(&profile, next_route).unwrap();
        assert_eq!(first.scope_key(), next.scope_key());
        assert_ne!(first.base_url(), next.base_url());
        assert!(
            first
                .check_native_lineage(&old, crate::history::Delivery::ReadOnly)
                .is_err()
        );
        assert!(
            next.check_native_lineage(&old, crate::history::Delivery::ReadOnly)
                .is_err()
        );
        assert!(!format!("{next:?}").contains("__ferrex_connect"));
        assert_eq!(diagnostic_endpoint(&first_route), "<Ferrex direct bridge>");
        assert!(
            ApiClient::for_profile(
                &profile,
                "https://unrelated.example".into()
            )
            .is_err()
        );
    }
}
