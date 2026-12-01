//! C1/C2a transport pinned to one actual credential publication. Prepared requests
//! are immutable, consume themselves on send, and never refresh or replay.
use ferrex_core::{
    api::{
        routes::v1,
        types::{
            companion::{operations::*, *},
            native_capabilities::NativeCapabilities,
        },
    },
    domain::users::auth::domain::value_objects::SessionScope,
    player_prelude::AuthToken,
};
use reqwest::{Client, Method};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fmt,
    marker::PhantomData,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use uuid::Uuid;

const REQUEST_LIMIT: usize = 16 * 1024;
const RESPONSE_LIMIT: usize = 512 * 1024;
/// Connected playback transport using the exact released Core DTOs.
pub mod connected;
pub mod live;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    NotDispatched,
    ReadOnly,
    Rejected,
    Uncertain,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Unavailable,
    MissingIdentity,
    BindingChanged,
    InvalidRequest,
    Transport,
    Http,
    RedirectRefused,
    ResponseTooLarge,
    InvalidResponse,
}
/// Deliberately contains no server body, URL, bearer, or underlying HTTP error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompanionError {
    pub failure: Failure,
    pub delivery: Delivery,
    pub status: Option<u16>,
    pub retry_after_seconds: Option<u32>,
    pub code: Option<String>,
    pub blocker:
        Option<ferrex_core::api::types::companion::connected::PlaybackBlocker>,
    pub remote_delivery: Option<Delivery>,
}
impl CompanionError {
    fn new(failure: Failure, delivery: Delivery) -> Self {
        Self {
            failure,
            delivery,
            status: None,
            retry_after_seconds: None,
            code: None,
            blocker: None,
            remote_delivery: None,
        }
    }
}
impl fmt::Display for CompanionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Companion {:?} ({:?})", self.failure, self.delivery)
    }
}
impl std::error::Error for CompanionError {}
pub type Result<T> = std::result::Result<T, CompanionError>;
/// Published identity, not caller-supplied scope labels. Persistent server UUID
/// and client-device UUID are obtained from bound capability/presence responses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompanionIdentity {
    pub origin: String,
    pub account_id: Uuid,
    pub auth_session_id: Uuid,
    pub device_session_id: Uuid,
}
struct Publication {
    identity: CompanionIdentity,
    base_url: String,
    access: String,
    http: Client,
    owner: Arc<AtomicU64>,
    epoch: u64,
}
impl Publication {
    fn check(&self, delivery: Delivery) -> Result<()> {
        if self.owner.load(Ordering::SeqCst) != self.epoch {
            Err(CompanionError::new(Failure::BindingChanged, delivery))
        } else {
            Ok(())
        }
    }
}
#[derive(Clone)]
pub struct CompanionSession {
    publication: Arc<Publication>,
}
impl fmt::Debug for CompanionSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompanionSession")
            .field("identity", &self.publication.identity)
            .finish_non_exhaustive()
    }
}
/// No Clone/Deserialize: a queued send cannot silently become a second send.
/// Persist `body()` and original protocol IDs through the future journal owner;
/// reconstruct only an explicitly permitted non-effecting reconciliation call.
pub struct PreparedCompanion<T> {
    publication: Arc<Publication>,
    method: Method,
    path: String,
    body: Option<Vec<u8>>,
    expected_ids: Vec<(&'static str, Uuid)>,
    allow_null: bool,
    marker: PhantomData<fn() -> T>,
}
impl<T> fmt::Debug for PreparedCompanion<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedCompanion")
            .field("method", &self.method)
            .field("body_bytes", &self.body.as_ref().map(Vec::len))
            .finish_non_exhaustive()
    }
}
impl<T: DeserializeOwned> PreparedCompanion<T> {
    fn expect_id(mut self, pointer: &'static str, id: Uuid) -> Self {
        self.expected_ids.push((pointer, id));
        self
    }
    fn optional(mut self) -> Self {
        self.allow_null = true;
        self
    }

    pub fn identity(&self) -> &CompanionIdentity {
        &self.publication.identity
    }
    pub fn body(&self) -> Option<&[u8]> {
        self.body.as_deref()
    }
    /// Fixed protocol-relative route, including the original operation identity.
    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn method(&self) -> &Method {
        &self.method
    }
    pub async fn send(self) -> Result<T> {
        let p = &self.publication;
        p.check(Delivery::NotDispatched)?;
        let mutation = self.method != Method::GET;
        let after = if mutation {
            Delivery::Uncertain
        } else {
            Delivery::ReadOnly
        };
        let mut b = p
            .http
            .request(self.method, format!("{}{}", p.base_url, self.path))
            .bearer_auth(&p.access)
            .header("accept", "application/json");
        if let Some(body) = self.body {
            b = b.header("content-type", "application/json").body(body);
        }
        let request = b.build().map_err(|_| {
            CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            )
        })?;
        // Last pre-dispatch check; after execute begins an outcome is conservatively
        // uncertain. A racing rotation never substitutes its bearer or origin.
        p.check(Delivery::NotDispatched)?;
        let result = p.http.execute(request).await;
        p.check(after)?;
        let mut response = result
            .map_err(|_| CompanionError::new(Failure::Transport, after))?;
        let status = response.status();
        if !status.is_success() {
            let delivery = if mutation
                && matches!(
                    status.as_u16(),
                    400 | 401 | 403 | 404 | 405 | 409 | 410 | 413 | 422 | 429
                ) {
                Delivery::Rejected
            } else {
                after
            };
            let retry = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u32>().ok())
                .map(|v| v.min(3600));
            let mut details = Vec::new();
            // Retain only bounded typed fields; never retain a server message,
            // response body, URL or credential in the transport error.
            while let Ok(Some(chunk)) = response.chunk().await {
                if details.len() + chunk.len() > 4096 {
                    details.clear();
                    break;
                }
                details.extend_from_slice(&chunk);
            }
            p.check(after)?;
            let typed =
                serde_json::from_slice::<serde_json::Value>(&details).ok();
            let code = typed
                .as_ref()
                .and_then(|v| v.pointer("/error/code"))
                .and_then(|v| v.as_str())
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 96
                        && s.bytes().all(|c| {
                            c.is_ascii_lowercase()
                                || c.is_ascii_digit()
                                || c == b'_'
                        })
                })
                .map(str::to_owned);
            let blocker = typed
                .as_ref()
                .and_then(|v| v.pointer("/error/blocker"))
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            let remote_delivery = typed
                .as_ref()
                .and_then(|v| v.pointer("/error/delivery"))
                .and_then(|v| v.as_str())
                .and_then(|v| match v {
                    "uncertain" => Some(Delivery::Uncertain),
                    "rejected" => Some(Delivery::Rejected),
                    _ => None,
                });
            return Err(CompanionError {
                failure: if status.is_redirection() {
                    Failure::RedirectRefused
                } else {
                    Failure::Http
                },
                delivery: if mutation
                    && remote_delivery == Some(Delivery::Uncertain)
                {
                    Delivery::Uncertain
                } else {
                    delivery
                },
                status: Some(status.as_u16()),
                retry_after_seconds: retry,
                code,
                blocker,
                remote_delivery,
            });
        }
        if response
            .content_length()
            .is_some_and(|n| n > RESPONSE_LIMIT as u64)
        {
            return Err(CompanionError::new(Failure::ResponseTooLarge, after));
        }
        let mut bytes = Vec::new();
        loop {
            let chunk = response.chunk().await;
            p.check(after)?;
            let Some(chunk) = chunk
                .map_err(|_| CompanionError::new(Failure::Transport, after))?
            else {
                break;
            };
            if chunk.len() > RESPONSE_LIMIT - bytes.len() {
                return Err(CompanionError::new(
                    Failure::ResponseTooLarge,
                    after,
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        let invalid = || CompanionError::new(Failure::InvalidResponse, after);
        let mut envelope: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if envelope.get("status").and_then(|v| v.as_str()) != Some("success")
            || envelope.get("error").is_some_and(|v| !v.is_null())
            || envelope.get("data").is_none()
        {
            return Err(invalid());
        }
        let data = &envelope["data"];
        if !(self.allow_null && data.is_null()) {
            for (pointer, id) in &self.expected_ids {
                if data
                    .pointer(pointer)
                    .and_then(|v| v.as_str())
                    .and_then(|v| Uuid::parse_str(v).ok())
                    != Some(*id)
                {
                    return Err(invalid());
                }
            }
        }
        let value = serde_json::from_value(envelope["data"].take())
            .map_err(|_| invalid())?;
        p.check(after)?;
        Ok(value)
    }
}
impl CompanionSession {
    pub(crate) fn capture(
        base_url: String,
        scope_key: String,
        token: Option<&AuthToken>,
        owner: Arc<AtomicU64>,
        epoch: u64,
    ) -> Result<Self> {
        if owner.load(Ordering::SeqCst) != epoch {
            return Err(CompanionError::new(
                Failure::BindingChanged,
                Delivery::NotDispatched,
            ));
        }
        let missing = || {
            CompanionError::new(
                Failure::MissingIdentity,
                Delivery::NotDispatched,
            )
        };
        let token = token.ok_or_else(missing)?;
        let account_id = token
            .user_id
            .filter(|id| !id.is_nil())
            .ok_or_else(missing)?;
        let auth_session_id = token
            .session_id
            .filter(|id| !id.is_nil())
            .ok_or_else(missing)?;
        let device_session_id = token
            .device_session_id
            .filter(|id| !id.is_nil())
            .ok_or_else(missing)?;
        if token.access_token.is_empty() || token.scope != SessionScope::Full {
            return Err(missing());
        }
        let unavailable = || {
            CompanionError::new(Failure::Unavailable, Delivery::NotDispatched)
        };
        let url = reqwest::Url::parse(&base_url).map_err(|_| unavailable())?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(unavailable());
        }
        let http = Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .danger_accept_invalid_certs(cfg!(debug_assertions));
        let http = if scope_key.starts_with("ferrex://server/") {
            http.no_proxy()
        } else {
            http
        };
        let http = http.build().map_err(|_| unavailable())?;
        let publication = Arc::new(Publication {
            identity: CompanionIdentity {
                origin: scope_key,
                account_id,
                auth_session_id,
                device_session_id,
            },
            base_url: url.as_str().trim_end_matches('/').to_owned(),
            access: token.access_token.clone(),
            http,
            owner,
            epoch,
        });
        publication.check(Delivery::NotDispatched)?;
        Ok(Self { publication })
    }
    pub fn identity(&self) -> &CompanionIdentity {
        &self.publication.identity
    }
    /// Cheap local invalidation check for the future receiver's effect gate. This
    /// is not server authorization or a physical-execution permission.
    pub fn check_current(&self) -> Result<()> {
        self.publication.check(Delivery::NotDispatched)
    }
    fn prepare<T: DeserializeOwned>(
        &self,
        method: Method,
        path: String,
        body: Option<Vec<u8>>,
    ) -> Result<PreparedCompanion<T>> {
        self.prepare_with_limit(method, path, body, REQUEST_LIMIT)
    }
    fn prepare_with_limit<T: DeserializeOwned>(
        &self,
        method: Method,
        path: String,
        body: Option<Vec<u8>>,
        limit: usize,
    ) -> Result<PreparedCompanion<T>> {
        self.check_current()?;
        if body.as_ref().is_some_and(|v| v.len() > limit) {
            return Err(CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            ));
        }
        Ok(PreparedCompanion {
            publication: self.publication.clone(),
            method,
            path,
            body,
            expected_ids: Vec::new(),
            allow_null: false,
            marker: PhantomData,
        })
    }
    fn read<T: DeserializeOwned>(
        &self,
        path: String,
    ) -> Result<PreparedCompanion<T>> {
        self.prepare(Method::GET, path, None)
    }
    fn write<T: DeserializeOwned>(
        &self,
        method: Method,
        path: String,
        r: &impl Serialize,
    ) -> Result<PreparedCompanion<T>> {
        let body = serde_json::to_vec(r).map_err(|_| {
            CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            )
        })?;
        self.prepare(method, path, Some(body))
    }
    pub fn native_capabilities(
        &self,
    ) -> Result<PreparedCompanion<NativeCapabilities>> {
        self.read(v1::native::CAPABILITIES.into())
    }
    pub fn capabilities(
        &self,
    ) -> Result<PreparedCompanion<CompanionCapabilities>> {
        self.read("/api/v1/companion/capabilities".into())
    }
    pub fn current_receiver(
        &self,
    ) -> Result<PreparedCompanion<Option<ReceiverPresence>>> {
        self.read("/api/v1/companion/receivers/current".into())
            .map(|p| {
                p.expect_id(
                    "/device_session_id",
                    self.identity().device_session_id,
                )
                .optional()
            })
    }
    pub fn registration(
        &self,
        id: Uuid,
    ) -> Result<PreparedCompanion<ReceiverPresence>> {
        self.read(format!("/api/v1/companion/registrations/{id}"))
            .map(|p| {
                p.expect_id(
                    "/device_session_id",
                    self.identity().device_session_id,
                )
            })
    }
    pub fn targets(&self) -> Result<PreparedCompanion<Vec<ReceiverPresence>>> {
        self.read("/api/v1/companion/targets".into())
    }
    pub fn grant(&self, id: Uuid) -> Result<PreparedCompanion<SelectionGrant>> {
        self.read(format!("/api/v1/companion/grants/{id}"))
            .map(|p| p.expect_id("/grant_id", id))
    }
    pub fn pause_capabilities(
        &self,
    ) -> Result<PreparedCompanion<PauseServiceCapabilities>> {
        self.read("/api/v1/companion/operations/capabilities".into())
    }
    pub fn channel_context(
        &self,
        id: Uuid,
    ) -> Result<PreparedCompanion<PauseContext>> {
        self.read(format!("/api/v1/companion/grants/{id}/channel-context"))
    }
    pub fn receipt(&self, id: Uuid) -> Result<PreparedCompanion<PauseReceipt>> {
        self.read(format!("/api/v1/companion/operations/{id}"))
            .map(|p| p.expect_id("/operation_id", id))
    }
    pub fn register(
        &self,
        request: &RegisterReceiver,
    ) -> Result<PreparedCompanion<ReceiverPresence>> {
        self.write(Method::POST, "/api/v1/companion/receivers".into(), request)
            .map(|p| {
                p.expect_id(
                    "/device_session_id",
                    self.identity().device_session_id,
                )
            })
    }
    pub fn heartbeat(
        &self,
        id: Uuid,
        request: &ReceiverHeartbeat,
    ) -> Result<PreparedCompanion<ReceiverPresence>> {
        self.write(
            Method::POST,
            format!("/api/v1/companion/receivers/{id}/heartbeat"),
            request,
        )
        .map(|p| {
            p.expect_id("/device_session_id", self.identity().device_session_id)
                .expect_id("/incarnation", id)
        })
    }
    pub fn select(
        &self,
        request: &SelectTarget,
    ) -> Result<PreparedCompanion<SelectionGrant>> {
        self.write(Method::POST, "/api/v1/companion/grants".into(), request)
            .map(|p| {
                p.expect_id(
                    "/target/device_session_id",
                    request.target_device_session_id,
                )
                .expect_id("/target/incarnation", request.expected_incarnation)
            })
    }
    pub fn renew(
        &self,
        id: Uuid,
        request: &RenewSelection,
    ) -> Result<PreparedCompanion<SelectionGrant>> {
        self.write(
            Method::PUT,
            format!("/api/v1/companion/grants/{id}"),
            request,
        )
        .map(|p| p.expect_id("/grant_id", id))
    }
    pub fn negotiate_pause(
        &self,
        id: Uuid,
        request: &ReceiverProtocol,
    ) -> Result<PreparedCompanion<PauseServiceCapabilities>> {
        self.write(
            Method::POST,
            format!("/api/v1/companion/receivers/{id}/protocol"),
            request,
        )
    }
    pub fn pause_grant(
        &self,
        request: &PauseGrantRequest,
    ) -> Result<PreparedCompanion<SelectionGrant>> {
        self.write(
            Method::POST,
            "/api/v1/companion/grants/pause".into(),
            request,
        )
    }
    pub fn submit_pause(
        &self,
        request: &SubmitPause,
    ) -> Result<PreparedCompanion<PauseReceipt>> {
        self.write(Method::POST, "/api/v1/companion/operations".into(), request)
            .map(|p| p.expect_id("/operation_id", request.operation_id))
    }
    pub fn delivered(
        &self,
        id: Uuid,
        request: &DeliveryAck,
    ) -> Result<PreparedCompanion<PauseReceipt>> {
        self.write(
            Method::POST,
            format!("/api/v1/companion/operations/{id}/delivered"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", id))
    }
    pub fn authorize_pause(
        &self,
        id: Uuid,
        request: &AuthorizePause,
    ) -> Result<PreparedCompanion<PauseAuthorization>> {
        self.write(
            Method::POST,
            format!("/api/v1/companion/operations/{id}/authorize"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", id))
    }
    pub fn observed_pause(
        &self,
        id: Uuid,
        request: &ObservedPause,
    ) -> Result<PreparedCompanion<PauseReceipt>> {
        self.write(
            Method::POST,
            format!("/api/v1/companion/operations/{id}/observations"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", id))
    }
    pub fn failure_before_effect(
        &self,
        id: Uuid,
        request: &PauseFailure,
    ) -> Result<PreparedCompanion<PauseReceipt>> {
        self.write(
            Method::POST,
            format!("/api/v1/companion/operations/{id}/failure"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", id))
    }
    pub fn local_supersession(
        &self,
        id: Uuid,
        request: &LocalSupersession,
    ) -> Result<PreparedCompanion<i64>> {
        self.write(
            Method::POST,
            format!("/api/v1/companion/receivers/{id}/local-events"),
            request,
        )
    }
    pub fn withdraw(&self, id: Uuid) -> Result<PreparedCompanion<()>> {
        self.prepare(
            Method::DELETE,
            format!("/api/v1/companion/receivers/{id}"),
            None,
        )
    }
    pub fn revoke_grant(&self, id: Uuid) -> Result<PreparedCompanion<()>> {
        self.prepare(
            Method::DELETE,
            format!("/api/v1/companion/grants/{id}"),
            None,
        )
    }
    pub fn cancel_pause(
        &self,
        id: Uuid,
    ) -> Result<PreparedCompanion<PauseReceipt>> {
        self.prepare(
            Method::POST,
            format!("/api/v1/companion/operations/{id}/cancel"),
            None,
        )
        .map(|p| p.expect_id("/operation_id", id))
    }
    pub fn events(
        &self,
        id: Uuid,
        after_sequence: i64,
    ) -> Result<PreparedCompanion<PauseEventPage>> {
        if after_sequence < 0 {
            return Err(CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            ));
        }
        self.read(format!("/api/v1/companion/receivers/{id}/operations?after_sequence={after_sequence}"))
    }
}
#[cfg(test)]
mod tests;
