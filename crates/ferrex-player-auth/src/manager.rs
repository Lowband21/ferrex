//! Concrete authentication manager for player clients.
//!
//! The manager coordinates server login, local encrypted storage, device identity,
//! token refresh, setup claims, and recovery/reset behavior behind the
//! `AuthService` trait.

mod downloads;
pub use downloads::SavedLibrary;

use crate::dto::UserListItemDto;
use crate::errors::{
    AuthError, AuthResult, DeviceError, NetworkError, StorageError, TokenError,
};
use crate::state_types::{AuthState, AuthStateStore};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use directories::ProjectDirs;
use ed25519_dalek::{Signature, Signer, SigningKey};
use ferrex_core::api::{
    routes::v1,
    types::device_enrollment::{EnrollmentChallenge, EnrollmentStatus},
};
use ferrex_core::domain::users::auth::device::{
    DeviceInfo, DeviceRegistration,
};
use ferrex_core::player_prelude::{
    ApiResponse, AuthToken, Platform, RegisterRequest, User, UserPermissions,
};
use log::{info, warn};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::Mutex;
use uuid::Uuid;

/// TV-mode sign-in using a nearby phone.
pub mod television;

use crate::hardware_fingerprint::generate_hardware_fingerprint;
use crate::storage::{AuthStorage, StoredAuth};
#[cfg(test)]
use ferrex_core::domain::users::auth::domain::value_objects::SessionScope;
use ferrex_player_api::ApiClient;
use ferrex_player_api::admin::AdminSession;

use ferrex_player_api::auth::{
    AutoLoginScope, DeviceAuthStatus, DeviceLoginRequest, DeviceSignIn,
    DeviceTrustPolicyResponse, EnrollmentPurpose, PinLoginRequest,
    PinPolicyResponse, PlayerAuthResult, SetPinRequest,
};

enum LoginCredentials<'a> {
    New {
        token: AuthToken,
        remember: Option<bool>,
        trust_expires_at: Option<DateTime<Utc>>,
    },
    Restored(&'a StoredAuth),
}

// Compare exactly what the cache serializes, including preferences and role
// details. JSON object equality ignores iteration order in permission maps.
// A serialization failure must take the normal save/error path.
fn same_profile(
    stored: &StoredAuth,
    user: &User,
    permissions: &UserPermissions,
) -> bool {
    matches!(
        (
            serde_json::to_value((&stored.user, &stored.permissions)),
            serde_json::to_value((user, permissions)),
        ),
        (Ok(old), Ok(current)) if old == current
    )
}

#[derive(Debug, Serialize)]
struct RefreshTokenRequest {
    refresh_token: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceIdentity {
    pub id: Uuid,
    pub fingerprint: String,
    pub created_at: DateTime<Utc>,
    pub name: String,
}

impl DeviceIdentity {
    /// Claim the same profile directory that owns this stable device identity.
    /// Keep the guard alive before constructing any ordinary player or link.
    pub fn claim_profile()
    -> AuthResult<crate::profile_instance::ProfileInstance> {
        let path = Self::config_path()?;
        let directory = path.parent().ok_or_else(|| {
            AuthError::Internal("Device profile has no parent directory".into())
        })?;
        crate::profile_instance::ProfileInstance::acquire(directory).map_err(
            |error| {
                AuthError::Storage(StorageError::InitFailed(error.to_string()))
            },
        )
    }

    pub async fn load() -> AuthResult<Option<Self>> {
        let path = Self::config_path()?;
        if !path.exists() {
            return Ok(None);
        }

        let content = tokio::fs::read_to_string(&path)
            .await
            .map_err(|e| AuthError::Storage(StorageError::ReadFailed(e)))?;
        let identity: DeviceIdentity = serde_json::from_str(&content)
            .map_err(|_| AuthError::Storage(StorageError::CorruptedData))?;
        Ok(Some(identity))
    }

    pub async fn reset() -> AuthResult<()> {
        let path = Self::config_path()?;
        if path.exists() {
            tokio::fs::remove_file(&path).await.map_err(|e| {
                AuthError::Storage(StorageError::WriteFailed(e))
            })?;
        }
        Ok(())
    }

    pub async fn save(&self) -> AuthResult<()> {
        let path = Self::config_path()?;
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let content = serde_json::to_string_pretty(self).map_err(|e| {
            AuthError::Internal(format!(
                "Failed to serialize device identity: {}",
                e
            ))
        })?;
        crate::storage::atomic_write(&path, content)
            .await
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        Ok(())
    }

    fn config_path() -> AuthResult<PathBuf> {
        // Use a distinct app name under demo mode so device identity does not
        // collide with the production profile.
        let app_name = if is_demo_mode_enabled() {
            "ferrex-player-demo"
        } else {
            "ferrex-player"
        };
        #[cfg(target_os = "linux")]
        if let Some(root) = crate::webos::profile() {
            return Ok(root.join(app_name).join("device.json"));
        }
        let proj_dirs =
            ProjectDirs::from("", "ferrex", app_name).ok_or_else(|| {
                AuthError::Storage(StorageError::InitFailed(
                    "Unable to determine config directory".to_string(),
                ))
            })?;
        Ok(proj_dirs.config_dir().join("device.json"))
    }
}

fn is_demo_mode_enabled_env() -> bool {
    let env_value = std::env::var("FERREX_PLAYER_DEMO_MODE")
        .or_else(|_| std::env::var("FERREX_DEMO_MODE"))
        .unwrap_or_default();
    matches!(
        env_value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes"
    )
}

fn is_demo_mode_enabled() -> bool {
    if is_demo_mode_enabled_env() {
        return true;
    }
    std::env::args().any(|arg| arg == "--demo")
}

#[derive(Debug, Deserialize)]
struct DeviceAuthResponse {
    #[serde(flatten)]
    token: AuthToken,
    #[serde(default)]
    device_registration: Option<DeviceRegistration>,
    #[serde(default)]
    requires_pin_setup: bool,
    #[serde(default)]
    pin_enrollment: Option<EnrollmentPurpose>,
}

#[derive(Debug, Serialize)]
struct KnownDeviceProfilesRequest {
    device_info: Option<DeviceInfo>,
}

#[derive(Debug, Deserialize)]
struct KnownDeviceProfilesResponse {
    known_device: bool,
    users: Vec<KnownDeviceUserCard>,
}

#[derive(Debug, Deserialize)]
struct KnownDeviceUserCard {
    id: Uuid,
    username: String,
    display_name: String,
    avatar_url: Option<String>,
    has_pin: bool,
}

#[derive(Debug, Serialize)]
struct PinChallengeRequest {
    /// Server-side device session id.
    device_id: Uuid,
}

#[derive(Debug, Deserialize)]
struct PinChallengeResponse {
    challenge_id: Uuid,
    nonce: String,
    #[serde(rename = "expires_in_secs")]
    _expires_in_secs: i64,
    pin_salt: String,
}

/// Completion fence for local cleanup after an ended or unconfirmed session.
/// A later login attempt or endpoint replacement makes the receipt stale.
#[derive(Clone)]
pub struct LocalSessionRetirement {
    owner: Arc<AtomicU64>,
    epoch: u64,
    client: ApiClient,
    cleanup_error: Option<String>,
}

impl LocalSessionRetirement {
    pub fn is_current(&self) -> bool {
        !self.client.is_retired()
            && self.owner.load(Ordering::SeqCst) == self.epoch
    }

    pub fn cleanup_error(&self) -> Option<&str> {
        self.cleanup_error.as_deref()
    }
}

impl std::fmt::Debug for LocalSessionRetirement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalSessionRetirement(<login scoped>)")
    }
}

/// Coordinates authenticated sessions and opt-in durable device state.
#[derive(Clone, Debug)]
pub struct AuthManager {
    api_client: ApiClient,
    auth_state: AuthStateStore,
    identity: Arc<Mutex<Option<DeviceIdentity>>>,
    identity_path: PathBuf,
    session_epoch: Arc<AtomicU64>,
    session_commit: Arc<Mutex<()>>,
    downloads: Arc<Mutex<Option<Arc<SavedLibrary>>>>,
    refresh_lock: Arc<Mutex<()>>,
    device_setup: Arc<Mutex<()>>,
    auth_storage: Arc<AuthStorage>,
    legacy_storage: Option<Arc<AuthStorage>>,
    device_trust_expires_at: Arc<Mutex<Option<DateTime<Utc>>>>,
}

impl AuthManager {
    pub fn new(api_client: ApiClient) -> Self {
        let auth_storage = match AuthStorage::new() {
            Ok(storage) => Arc::new(storage),
            Err(e) => {
                // Rationale: Do not crash the application if the platform config dir is unavailable.
                // Instead, fall back to a temp-file path, effectively disabling persistence across restarts
                // while allowing the app to run. This is safer for public release.
                warn!(
                    "Failed to create auth storage at platform path: {}. Falling back to temp path (persistence disabled for this run).",
                    e
                );
                let fallback = std::env::temp_dir()
                    .join("ferrex-player")
                    .join("auth_cache.disabled.enc");
                Arc::new(AuthStorage::with_cache_path(fallback))
            }
        };

        let identity_path =
            DeviceIdentity::config_path().unwrap_or_else(|_| {
                auth_storage.cache_path().with_file_name("device.json")
            });
        let scoped =
            Arc::new(auth_storage.for_endpoint(api_client.scope_key()));
        let mut manager = Self::with_context(api_client, scoped, identity_path);
        manager.legacy_storage = Some(auth_storage);
        manager
    }

    /// Construct a complete isolated context before installing callbacks.
    /// Callers own both paths; no default storage or identity files are accessed.
    pub fn with_context(
        api_client: ApiClient,
        auth_storage: Arc<AuthStorage>,
        identity_path: PathBuf,
    ) -> Self {
        let manager = Self {
            api_client: api_client.clone(),
            auth_state: AuthStateStore::new(),
            identity: Arc::new(Mutex::new(None)),
            identity_path,
            session_epoch: Arc::new(AtomicU64::new(0)),
            session_commit: Arc::new(Mutex::new(())),
            downloads: Arc::new(Mutex::new(None)),
            refresh_lock: Arc::new(Mutex::new(())),
            device_setup: Arc::new(Mutex::new(())),
            auth_storage,
            legacy_storage: None,
            device_trust_expires_at: Arc::new(Mutex::new(None)),
        };

        // The client retains its refresh callback. Keeping the live shelf
        // there would outlive the last manager and lock the next login out
        // of its own downloads. A rotation can borrow a still-live shelf.
        let downloads = Arc::downgrade(&manager.downloads);
        let auth_manager_for_callback = Self {
            downloads: Arc::new(Mutex::new(None)),
            ..manager.clone()
        };
        api_client.initialize_refresh_callback(move |expected| {
            let auth_manager = Self {
                downloads: downloads.upgrade().unwrap_or_default(),
                ..auth_manager_for_callback.clone()
            };
            async move {
                auth_manager
                    .refresh_access_token_expected(Some(expected))
                    .await
                    .map_err(anyhow::Error::new)
            }
        });

        manager
    }

    pub fn auth_storage(&self) -> &Arc<AuthStorage> {
        &self.auth_storage
    }

    pub fn endpoint_is_retired(&self) -> bool {
        self.api_client.is_retired()
    }

    pub fn retire_endpoint(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        self.api_client.retire_endpoint();
        self.session_epoch.fetch_add(1, Ordering::SeqCst);
        self.auth_state.logout();
        let manager = self.clone();
        Box::pin(async move {
            let _commit = manager.session_commit.lock().await;
            manager.release_downloads().await;
            manager.api_client.set_token(None).await;
            manager.auth_state.logout();
        })
    }

    /// Read the new namespace, or copy only a verified same-origin legacy
    /// login, and only once.
    pub async fn load_stored_auth(&self) -> AuthResult<Option<StoredAuth>> {
        self.check_epoch(self.session_epoch.load(Ordering::SeqCst))?;
        let fingerprint = self.device_auth_cache_fingerprint().await?;
        let stored = self
            .auth_storage
            .load_auth(&fingerprint)
            .await
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        if stored.is_some() {
            return Ok(stored);
        }
        // An older version kept one login for all servers. After somebody has
        // signed in here it is out of date. Taken over again, it would come
        // back at every start after they sign out, their session ends or they
        // do not want to be remembered.
        let legacy = self.legacy_storage.as_ref();
        let Some(legacy) = legacy.filter(|_| !self.auth_storage.was_used())
        else {
            return Ok(None);
        };
        let Some(stored) = legacy
            .load_auth(&fingerprint)
            .await
            .map_err(|e| AuthError::Internal(e.to_string()))?
        else {
            return Ok(None);
        };
        if ApiClient::normalize_scope(&stored.server_url)
            .ok()
            .zip(ApiClient::normalize_scope(self.api_client.scope_key()).ok())
            .is_none_or(|(stored, current)| stored != current)
        {
            return Ok(None);
        }
        let _commit = self.session_commit.lock().await;
        self.check_epoch(self.session_epoch.load(Ordering::SeqCst))?;
        if self
            .auth_storage
            .load_device_key()
            .await
            .map_err(|e| AuthError::Internal(e.to_string()))?
            .is_none()
            && let Some(key) = legacy
                .load_device_key()
                .await
                .map_err(|e| AuthError::Internal(e.to_string()))?
        {
            let key = zeroize::Zeroizing::new(key);
            self.auth_storage
                .save_device_key(&key)
                .await
                .map_err(|e| AuthError::Internal(e.to_string()))?;
        }
        let auto_login = legacy
            .is_auto_login_enabled(&stored.user.id)
            .await
            .unwrap_or(false);
        self.auth_storage
            .set_auto_login(&stored.user.id, auto_login)
            .await
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        self.auth_storage
            .save_auth(&stored, &fingerprint)
            .await
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        Ok(Some(stored))
    }

    /// Stable device identifier. Only desktop caches use this as key material.
    ///
    /// This intentionally uses the persisted `DeviceIdentity` fingerprint rather
    /// than recalculating the hardware fingerprint on every startup. The hardware
    /// fingerprint includes best-effort system details that can drift (for
    /// example filesystem sizing on some Linux mounts), while the auth cache key
    /// must remain stable for "remember me" to work.
    pub async fn device_auth_cache_fingerprint(&self) -> AuthResult<String> {
        Ok(self.get_or_create_device_identity().await?.fingerprint)
    }

    async fn get_or_create_device_identity(
        &self,
    ) -> AuthResult<DeviceIdentity> {
        let mut cached = self.identity.lock().await;
        if let Some(identity) = cached.as_ref() {
            return Ok(identity.clone());
        }
        let loaded = match tokio::fs::read(&self.identity_path).await {
            Ok(bytes) => serde_json::from_slice::<DeviceIdentity>(&bytes).ok(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(StorageError::ReadFailed(e).into()),
        };
        let identity = match loaded {
            Some(identity) => identity,
            None => {
                let identity = DeviceIdentity {
                    id: Uuid::now_v7(),
                    fingerprint: device_fingerprint().await?,
                    created_at: Utc::now(),
                    name: get_device_name(),
                };
                crate::storage::atomic_write(
                    &self.identity_path,
                    serde_json::to_vec(&identity)
                        .map_err(|e| AuthError::Internal(e.to_string()))?,
                )
                .await
                .map_err(|e| AuthError::Internal(e.to_string()))?;
                identity
            }
        };
        *cached = Some(identity.clone());
        Ok(identity)
    }

    async fn begin_session(&self) -> u64 {
        let _guard = self.session_commit.lock().await;
        let epoch = self.session_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.api_client.set_token(None).await;
        self.auth_state.logout();
        epoch
    }

    fn check_epoch(&self, epoch: u64) -> AuthResult<()> {
        if self.api_client.is_retired()
            || self.session_epoch.load(Ordering::SeqCst) != epoch
        {
            return Err(AuthError::NotAuthenticated);
        }
        Ok(())
    }

    fn device_info_for_identity(identity: &DeviceIdentity) -> DeviceInfo {
        DeviceInfo {
            device_id: identity.id,
            device_name: identity.name.clone(),
            platform: get_current_platform(),
            // Read the wrapper's release identity or the native TV package.
            // A local development build falls back to the crate version.
            app_version: std::env::var("FERREX_VERSION")
                .ok()
                .or_else(|| {
                    #[cfg(target_os = "linux")]
                    if crate::webos::profile().is_some() {
                        return crate::webos::release_version(
                            &std::env::current_exe().ok()?,
                        );
                    }
                    None
                })
                .filter(|version| {
                    !version.is_empty() && version != "unversioned"
                })
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string()),
            hardware_id: Some(identity.fingerprint.clone()),
        }
    }

    async fn load_existing_device_signing_key(
        &self,
    ) -> AuthResult<Option<SigningKey>> {
        let key_bytes = match self.auth_storage.load_device_key().await {
            Ok(key_bytes) => key_bytes,
            Err(err) => {
                warn!(
                    "Failed to load device signing key; clearing stale key material: {}",
                    err
                );
                if let Err(clear_err) =
                    self.auth_storage.clear_device_key().await
                {
                    warn!("Failed to clear stale device key: {}", clear_err);
                }
                return Ok(None);
            }
        };

        let Some(key_bytes) = key_bytes else {
            return Ok(None);
        };

        let key_array: [u8; 32] = match key_bytes.as_slice().try_into() {
            Ok(key_array) => key_array,
            Err(_) => {
                warn!(
                    "Stored device signing key had invalid length; clearing stale key material"
                );
                if let Err(clear_err) =
                    self.auth_storage.clear_device_key().await
                {
                    warn!("Failed to clear invalid device key: {}", clear_err);
                }
                return Ok(None);
            }
        };

        Ok(Some(SigningKey::from_bytes(&key_array)))
    }

    async fn ensure_device_signing_key(&self) -> AuthResult<SigningKey> {
        if let Some(signing_key) =
            self.load_existing_device_signing_key().await?
        {
            return Ok(signing_key);
        }

        let mut key_bytes = [0u8; 32];
        getrandom::fill(&mut key_bytes).map_err(|e| {
            AuthError::Storage(StorageError::InitFailed(format!(
                "Failed to generate device signing key: {}",
                e
            )))
        })?;
        let signing_key = SigningKey::from_bytes(&key_bytes);

        if let Err(first_err) =
            self.auth_storage.save_device_key(&key_bytes).await
        {
            warn!(
                "Failed to save generated device signing key; resetting key storage: {}",
                first_err
            );
            if let Err(clear_err) = self.auth_storage.clear_device_key().await {
                warn!("Failed to reset device key storage: {}", clear_err);
            }
            self.auth_storage
                .save_device_key(&key_bytes)
                .await
                .map_err(|e| {
                    AuthError::Storage(StorageError::WriteFailed(
                        std::io::Error::other(format!(
                            "Failed to save device signing key: {}",
                            e
                        )),
                    ))
                })?;
        }

        Ok(signing_key)
    }

    async fn post_device_json<T, R>(
        &self,
        path: &str,
        body: &T,
        authenticated: bool,
        client_device_id: Option<Uuid>,
    ) -> AuthResult<R>
    where
        T: Serialize + ?Sized,
        R: DeserializeOwned,
    {
        self.check_epoch(self.session_epoch.load(Ordering::SeqCst))?;
        let url = self.api_client.build_url(path);
        let mut request = self.api_client.http_client().post(&url).json(body);
        if let Some(device_id) = client_device_id {
            request = request.header("X-Device-ID", device_id.to_string());
        }
        if authenticated {
            request = self.api_client.build_request(request).await;
        }

        let response = request.send().await.map_err(|e| {
            AuthError::Network(NetworkError::RequestFailed(
                e.without_url().to_string(),
            ))
        })?;
        self.parse_api_response(path, response).await
    }

    async fn post_device_json_no_data<T>(
        &self,
        path: &str,
        body: &T,
        authenticated: bool,
        client_device_id: Option<Uuid>,
    ) -> AuthResult<()>
    where
        T: Serialize + ?Sized,
    {
        self.check_epoch(self.session_epoch.load(Ordering::SeqCst))?;
        let url = self.api_client.build_url(path);
        let mut request = self.api_client.http_client().post(&url).json(body);
        if let Some(device_id) = client_device_id {
            request = request.header("X-Device-ID", device_id.to_string());
        }
        if authenticated {
            request = self.api_client.build_request(request).await;
        }

        let response = request.send().await.map_err(|e| {
            AuthError::Network(NetworkError::RequestFailed(
                e.without_url().to_string(),
            ))
        })?;

        match response.status() {
            status if status.is_success() => Ok(()),
            StatusCode::UNAUTHORIZED => {
                Err(AuthError::Network(NetworkError::InvalidCredentials))
            }
            StatusCode::TOO_MANY_REQUESTS => {
                Err(AuthError::Network(NetworkError::RateLimited))
            }
            status => {
                let body = response
                    .text()
                    .await
                    .unwrap_or_else(|_| "<unavailable>".to_string());
                Err(AuthError::Network(NetworkError::Status {
                    status: status.as_u16(),
                    detail: body,
                }))
            }
        }
    }

    async fn parse_api_response<R>(
        &self,
        path: &str,
        response: reqwest::Response,
    ) -> AuthResult<R>
    where
        R: DeserializeOwned,
    {
        match response.status() {
            status if status.is_success() => {
                let api_response: ApiResponse<R> =
                    response.json().await.map_err(|e| {
                        AuthError::Network(NetworkError::InvalidResponse(
                            e.without_url().to_string(),
                        ))
                    })?;
                api_response.data.ok_or_else(|| {
                    AuthError::Network(NetworkError::InvalidResponse(format!(
                        "No data returned for {}",
                        path
                    )))
                })
            }
            StatusCode::UNAUTHORIZED => {
                Err(AuthError::Network(NetworkError::InvalidCredentials))
            }
            StatusCode::TOO_MANY_REQUESTS => {
                Err(AuthError::Network(NetworkError::RateLimited))
            }
            status => {
                let body = response
                    .text()
                    .await
                    .unwrap_or_else(|_| "<unavailable>".to_string());
                Err(AuthError::Network(NetworkError::Status {
                    status: status.as_u16(),
                    detail: body,
                }))
            }
        }
    }

    async fn remember_server_device_session(
        &self,
        user_id: Uuid,
        device_session_id: Uuid,
    ) -> AuthResult<()> {
        let client_device_id = self.get_or_create_device_id().await?;
        self.auth_storage
            .save_device_session_for_server(
                self.api_client.scope_key(),
                user_id,
                client_device_id,
                device_session_id,
            )
            .await
            .map_err(|e| {
                AuthError::Storage(StorageError::WriteFailed(
                    std::io::Error::other(format!(
                        "Failed to save device session: {}",
                        e
                    )),
                ))
            })
    }

    async fn stored_device_session_id_for_user(
        &self,
        user_id: Uuid,
    ) -> AuthResult<Option<Uuid>> {
        let client_device_id = self.get_or_create_device_id().await?;
        let stored = self
            .auth_storage
            .load_device_session_for_server(
                self.api_client.scope_key(),
                user_id,
            )
            .await
            .map_err(|e| {
                AuthError::Storage(StorageError::ReadFailed(
                    std::io::Error::other(format!(
                        "Failed to load device session: {}",
                        e
                    )),
                ))
            })?;

        let Some(stored) = stored else {
            return Ok(None);
        };

        if stored.client_device_id == client_device_id {
            Ok(Some(stored.device_session_id))
        } else {
            warn!(
                "Ignoring stale server device session {} for user {} because local device id changed",
                stored.device_session_id, user_id
            );
            if let Err(err) = self
                .auth_storage
                .clear_device_session_for_server(
                    self.api_client.scope_key(),
                    user_id,
                )
                .await
            {
                warn!("Failed to clear stale device session mapping: {}", err);
            }
            Ok(None)
        }
    }

    pub async fn current_device_session_id(&self) -> AuthResult<Option<Uuid>> {
        let token_device_session = self.auth_state.with_state(|state| {
            if let AuthState::Authenticated { token, .. } = state {
                token.device_session_id
            } else {
                None
            }
        });
        if token_device_session.is_some() {
            return Ok(token_device_session);
        }

        let current_user = self.get_current_user().await;
        match current_user {
            Some(user) => self.stored_device_session_id_for_user(user.id).await,
            None => Ok(None),
        }
    }

    async fn pin_signing_key(&self) -> AuthResult<SigningKey> {
        self.load_existing_device_signing_key()
            .await?
            .ok_or_else(|| {
                AuthError::Storage(StorageError::InitFailed(
                    "Device key unavailable. Sign in again to remember this device.".into(),
                ))
            })
    }

    async fn request_signed_pin_challenge(
        &self,
        device_session_id: Uuid,
        user_id: Uuid,
    ) -> AuthResult<(PinChallengeResponse, Vec<u8>, String)> {
        let signing_key = self.pin_signing_key().await?;
        let client_device_id = self.get_or_create_device_id().await?;
        let challenge: PinChallengeResponse = self
            .post_device_json(
                v1::auth::device::PIN_CHALLENGE,
                &PinChallengeRequest {
                    device_id: device_session_id,
                },
                false,
                Some(client_device_id),
            )
            .await?;

        let (pin_salt, signature) = Self::sign_pin_challenge(
            &signing_key,
            user_id,
            challenge.challenge_id,
            &challenge.nonce,
            &challenge.pin_salt,
        )?;
        Ok((challenge, pin_salt, signature))
    }

    fn sign_pin_challenge(
        signing_key: &SigningKey,
        user_id: Uuid,
        challenge_id: Uuid,
        nonce: &str,
        pin_salt: &str,
    ) -> AuthResult<(Vec<u8>, String)> {
        let nonce = BASE64.decode(nonce.as_bytes()).map_err(|_| {
            AuthError::Storage(StorageError::InitFailed(
                "invalid nonce".to_string(),
            ))
        })?;

        // Build message v1: "Ferrex-PIN-v1" || challenge_id || nonce || user_id
        const CTX: &[u8] = b"Ferrex-PIN-v1";
        let mut msg = Vec::with_capacity(CTX.len() + 16 + nonce.len() + 16);
        msg.extend_from_slice(CTX);
        msg.extend_from_slice(challenge_id.as_bytes());
        msg.extend_from_slice(&nonce);
        msg.extend_from_slice(user_id.as_bytes());
        let sig: Signature = signing_key.sign(&msg);
        let sig_b64 = BASE64.encode(sig.to_bytes());

        let pin_salt = BASE64.decode(pin_salt.as_bytes()).map_err(|_| {
            AuthError::Internal("invalid PIN salt from server".to_string())
        })?;

        Ok((pin_salt, sig_b64))
    }

    async fn complete_token_login(
        &self,
        token: AuthToken,
        requested_auto_login: Option<bool>,
        epoch: u64,
        trust_expires_at: Option<DateTime<Utc>>,
        expected_user: Option<Uuid>,
    ) -> AuthResult<(User, UserPermissions)> {
        let (user, permissions) = self.fetch_user_with_token(&token).await?;
        if expected_user.is_some_and(|expected| expected != user.id) {
            return Err(AuthError::NotAuthenticated);
        }
        self.commit_login(
            LoginCredentials::New {
                token,
                remember: requested_auto_login,
                trust_expires_at,
            },
            epoch,
            user,
            permissions,
        )
        .await
    }

    async fn commit_login(
        &self,
        credentials: LoginCredentials<'_>,
        epoch: u64,
        mut user: User,
        permissions: UserPermissions,
    ) -> AuthResult<(User, UserPermissions)> {
        let _guard = self.session_commit.lock().await;
        self.check_epoch(epoch)?;
        let (token, requested_auto_login, trust_expires_at, restored) =
            match credentials {
                LoginCredentials::New {
                    token,
                    remember,
                    trust_expires_at,
                } => (token, remember, trust_expires_at, None),
                LoginCredentials::Restored(stored) => (
                    stored.token.clone(),
                    None,
                    stored.device_trust_expires_at,
                    Some(stored),
                ),
            };
        if restored.is_none() {
            self.close_downloads().await;
        }
        *self.device_trust_expires_at.lock().await = trust_expires_at;
        self.api_client.set_token(Some(token.clone())).await;
        if let Some(device_session_id) = token.device_session_id
            && let Err(err) = self
                .remember_server_device_session(user.id, device_session_id)
                .await
        {
            warn!("Failed to remember server device session id: {}", err);
        }

        let mut effective_auto_login = match requested_auto_login {
            Some(enabled) => enabled,
            None => self
                .auth_storage
                .is_auto_login_enabled(&user.id)
                .await
                .unwrap_or(false),
        };

        if let Some(enabled) = requested_auto_login
            && let Err(err) =
                self.auth_storage.set_auto_login(&user.id, enabled).await
        {
            warn!(
                "Failed to update device-local auto-login preference: {}",
                err
            );
            effective_auto_login = false;
        }

        user.preferences.auto_login_enabled = effective_auto_login;

        self.auth_state.authenticate(
            user.clone(),
            token.clone(),
            permissions.clone(),
            self.api_client.scope_key().to_string(),
        );

        if effective_auto_login {
            // The token and trust deadline came from this encrypted record.
            // Rotation has already saved its replacement before this readback.
            // Only the validated identity or its on-disk representation can
            // have changed. Keep the original timestamp on an unchanged read.
            if let Some(stored) = restored
                && stored.server_url == self.api_client.scope_key()
                && stored.refresh_token.as_deref()
                    == Some(token.refresh_token.as_str())
                && same_profile(stored, &user, &permissions)
                && self.auth_storage.has_cached_auth()
            {
                return Ok((user, permissions));
            }
            if let Err(err) =
                self.persist_current_auth(restored.is_some()).await
            {
                warn!(
                    "Failed to persist remembered authentication; disabling auto-login for this device: {}",
                    err
                );
                if let Err(pref_err) =
                    self.auth_storage.set_auto_login(&user.id, false).await
                {
                    warn!(
                        "Failed to clear auto-login preference after persistence failure: {}",
                        pref_err
                    );
                }
                let mut updated_user = user.clone();
                updated_user.preferences.auto_login_enabled = false;
                self.auth_state.authenticate(
                    updated_user.clone(),
                    token,
                    permissions.clone(),
                    self.api_client.scope_key().to_string(),
                );
                user = updated_user;
            }
        } else if let Err(err) = self.clear_keychain().await {
            warn!("Failed to clear unremembered auth cache: {}", err);
        }

        Ok((user, permissions))
    }

    pub async fn apply_stored_auth(
        &self,
        mut stored: StoredAuth,
    ) -> AuthResult<()> {
        // Compare normalized server endpoints before any credential is transmitted.
        if ApiClient::normalize_scope(&stored.server_url)
            .ok()
            .zip(ApiClient::normalize_scope(self.api_client.scope_key()).ok())
            .is_none_or(|(stored, current)| stored != current)
        {
            return Err(AuthError::Permission(
                "Saved sign-in belongs to a different server".into(),
            ));
        }
        if !stored.user.preferences.auto_login_enabled
            || !self
                .auth_storage
                .is_auto_login_enabled(&stored.user.id)
                .await
                .unwrap_or(false)
        {
            return Err(AuthError::AutoLoginNotEnabled);
        }
        let epoch = self.begin_session().await;
        let _refresh = self.refresh_lock.lock().await;
        self.check_epoch(epoch)?;
        // An attempt before this one may have renewed it and failed later. A
        // renewal works only once, so go on with what that attempt saved.
        if let Some(saved) = self.saved_auth().await
            && saved.user.id == stored.user.id
            && saved.server_url == stored.server_url
        {
            stored = saved;
        }
        let mut fetched = self.fetch_user_with_token(&stored.token).await;
        if matches!(
            fetched,
            Err(AuthError::Network(NetworkError::InvalidCredentials))
        ) {
            match self.request_refresh(&stored.token).await {
                Ok(token) => {
                    // Save the rotated credential before further network requests; a temporary
                    // profile failure must not leave only the already-consumed refresh on disk.
                    stored.token = token;
                    stored.refresh_token =
                        Some(stored.token.refresh_token.clone());
                    {
                        let _commit = self.session_commit.lock().await;
                        self.check_epoch(epoch)?;
                        if !self
                            .auth_storage
                            .is_auto_login_enabled(&stored.user.id)
                            .await
                            .unwrap_or(false)
                        {
                            return Err(AuthError::AutoLoginNotEnabled);
                        }
                        self.save_to_keychain(&stored, true).await?;
                    }
                    fetched = self.fetch_user_with_token(&stored.token).await;
                }
                Err(err) => fetched = Err(err),
            }
        }
        match fetched {
            Ok((user, permissions)) => {
                self.commit_login(
                    LoginCredentials::Restored(&stored),
                    epoch,
                    user,
                    permissions,
                )
                .await?;
                Ok(())
            }
            // A rejected session is the connection lifecycle's to end: it
            // reports the login expired and clears it (D6).
            Err(err) => Err(err),
        }
    }

    /// The sign-in that is saved on this device by now, if it can be read.
    async fn saved_auth(&self) -> Option<StoredAuth> {
        let fingerprint = self.device_auth_cache_fingerprint().await.ok()?;
        self.auth_storage.load_auth(&fingerprint).await.ok()?
    }

    /// Validate current identity with the current token; a rejected token is
    /// the caller's to refresh.
    pub async fn validate_session(
        &self,
    ) -> AuthResult<(User, UserPermissions)> {
        let epoch = self.session_epoch.load(Ordering::SeqCst);
        let token = self
            .auth_state
            .with_state(|s| s.token().cloned())
            .ok_or(AuthError::NotAuthenticated)?;
        // A 401 is reported, not refreshed here: the connection lifecycle
        // runs the refresh through the single-flight and validates again (D6).
        let (mut user, permissions) =
            self.fetch_user_with_token(&token).await?;
        let _commit = self.session_commit.lock().await;
        self.check_epoch(epoch)?;
        let token = self
            .auth_state
            .with_state(|s| s.token().cloned())
            .ok_or(AuthError::NotAuthenticated)?;
        user.preferences.auto_login_enabled = self
            .auth_storage
            .is_auto_login_enabled(&user.id)
            .await
            .unwrap_or(false);
        self.auth_state.authenticate(
            user.clone(),
            token,
            permissions.clone(),
            self.api_client.scope_key().into(),
        );
        self.save_current_auth_locked().await?;
        Ok((user, permissions))
    }

    async fn fetch_user_with_token(
        &self,
        token: &AuthToken,
    ) -> AuthResult<(User, UserPermissions)> {
        // Both reads use the same captured bearer. Preserve identity-error
        // precedence (in particular the single refresh after a 401).
        let (user, permissions) = tokio::join!(
            self.fetch_api_data(v1::users::CURRENT, token),
            self.fetch_api_data(v1::roles::MY_PERMISSIONS, token),
        );
        Ok((user?, permissions?))
    }

    async fn fetch_api_data<T: DeserializeOwned>(
        &self,
        path: &str,
        token: &AuthToken,
    ) -> AuthResult<T> {
        self.check_epoch(self.session_epoch.load(Ordering::SeqCst))?;
        let response = self
            .api_client
            .http_client()
            .get(self.api_client.build_url(path))
            .bearer_auth(&token.access_token)
            .send()
            .await
            .map_err(|e| {
                AuthError::Network(NetworkError::RequestFailed(
                    e.without_url().to_string(),
                ))
            })?;
        if self.api_client.direct_transport_failed(&response) {
            return Err(AuthError::Network(NetworkError::ServerUnavailable));
        }
        self.parse_api_response(path, response).await
    }

    /// Save authentication to encrypted storage
    async fn save_to_keychain(
        &self,
        auth: &StoredAuth,
        preserve: bool,
    ) -> AuthResult<()> {
        let auth_cache_fingerprint =
            self.device_auth_cache_fingerprint().await?;

        info!(
            "Saving auth token with expires_in: {} seconds",
            auth.token.expires_in
        );

        let mut stamped = auth.clone();
        stamped.stored_at = Utc::now();
        let key = if preserve && self.auth_storage.has_downloads().await {
            self.auth_storage
                .load_envelope(&auth_cache_fingerprint)
                .await
                .map_err(|error| AuthError::Internal(error.to_string()))?
                .filter(|previous| {
                    previous.auth.user.id == auth.user.id
                        && previous.auth.server_url == auth.server_url
                })
                .and_then(|previous| previous.media)
        } else {
            None
        };
        self.auth_storage
            .save_envelope(&stamped, &auth_cache_fingerprint, key)
            .await
            .map_err(|e| {
                AuthError::Storage(StorageError::WriteFailed(
                    std::io::Error::other(format!(
                        "Failed to save auth: {}",
                        e
                    )),
                ))
            })?;

        info!("Saved authentication to encrypted storage");
        Ok(())
    }

    /// Refresh the access token using the refresh token (public API)
    pub async fn refresh_access_token(&self) -> AuthResult<()> {
        self.refresh_access_token_internal().await.map(|_| ())
    }

    /// Internal refresh method that returns the new token for API client callback
    async fn refresh_access_token_internal(&self) -> AuthResult<AuthToken> {
        self.refresh_access_token_expected(None).await
    }

    async fn refresh_access_token_expected(
        &self,
        expected: Option<String>,
    ) -> AuthResult<AuthToken> {
        let (epoch, failed_token) = {
            let _commit = self.session_commit.lock().await;
            let epoch = self.session_epoch.load(Ordering::SeqCst);
            let token = self
                .auth_state
                .with_state(|s| s.token().cloned())
                .ok_or(AuthError::NotAuthenticated)?;
            if expected
                .as_ref()
                .is_some_and(|expected| expected != &token.access_token)
            {
                return Err(AuthError::NotAuthenticated);
            }
            (epoch, token)
        };
        let _refresh = self.refresh_lock.lock().await;
        self.check_epoch(epoch)?;
        let current = self
            .auth_state
            .with_state(|s| s.token().cloned())
            .ok_or(AuthError::NotAuthenticated)?;
        if current.access_token != failed_token.access_token {
            return Ok(current);
        }
        let result = self.request_refresh(&current).await;
        let _commit = self.session_commit.lock().await;
        self.check_epoch(epoch)?;
        // A refused refresh is reported: the connection lifecycle shows the
        // login expired and clears the session (D6).
        let response = result?;
        let AuthState::Authenticated {
            user,
            permissions,
            server_url,
            ..
        } = self.auth_state.current()
        else {
            return Err(AuthError::NotAuthenticated);
        };
        self.auth_state.authenticate(
            *user,
            response.clone(),
            *permissions,
            server_url,
        );
        self.api_client.set_refreshed_token(response.clone()).await;
        // A storage error is reported; it must not revert the successful rotation.
        if let Err(err) = self.save_current_auth_locked().await {
            let _ = self.clear_keychain().await;
            return Err(err);
        }
        Ok(response)
    }

    async fn request_refresh(
        &self,
        previous: &AuthToken,
    ) -> AuthResult<AuthToken> {
        self.check_epoch(self.session_epoch.load(Ordering::SeqCst))?;
        if previous.refresh_token.is_empty() {
            return Err(TokenError::RefreshTokenMissing.into());
        }
        let response = self
            .api_client
            .http_client()
            .post(self.api_client.build_url(v1::auth::REFRESH))
            .json(&RefreshTokenRequest {
                refresh_token: previous.refresh_token.clone(),
            })
            .send()
            .await
            .map_err(|e| {
                AuthError::Network(NetworkError::RequestFailed(
                    e.without_url().to_string(),
                ))
            })?;
        if matches!(
            response.status(),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ) {
            return Err(TokenError::Revoked.into());
        }
        let mut token: AuthToken =
            self.parse_api_response(v1::auth::REFRESH, response).await?;
        token.device_session_id =
            token.device_session_id.or(previous.device_session_id);
        token.user_id = token.user_id.or(previous.user_id);
        Ok(token)
    }

    /// Save current auth state to encrypted storage
    pub async fn save_current_auth(&self) -> AuthResult<()> {
        let _commit = self.session_commit.lock().await;
        self.save_current_auth_locked().await
    }

    async fn save_current_auth_locked(&self) -> AuthResult<()> {
        self.persist_current_auth(true).await
    }

    async fn persist_current_auth(&self, preserve: bool) -> AuthResult<()> {
        self.check_epoch(self.session_epoch.load(Ordering::SeqCst))?;
        let state_snapshot = self.auth_state.current();
        let stored_auth = if let AuthState::Authenticated {
            user,
            token,
            permissions,
            server_url,
        } = state_snapshot
        {
            if !user.preferences.auto_login_enabled
                || !self
                    .auth_storage
                    .is_auto_login_enabled(&user.id)
                    .await
                    .unwrap_or(false)
            {
                return self.clear_keychain().await;
            }
            let now = Utc::now();
            let trust_expires_at = {
                let guard = self.device_trust_expires_at.lock().await;
                *guard
            };

            Some(StoredAuth {
                token: token.clone(),
                user: *user,
                server_url,
                permissions: Some(*permissions),
                stored_at: now,
                device_trust_expires_at: trust_expires_at,
                refresh_token: Some(token.refresh_token.clone()),
            })
        } else {
            None
        };

        match stored_auth {
            Some(auth) => self.save_to_keychain(&auth, preserve).await,
            None => Err(AuthError::NotAuthenticated),
        }
    }

    /// Clear stored authentication from encrypted storage
    pub async fn clear_keychain(&self) -> AuthResult<()> {
        self.check_epoch(self.session_epoch.load(Ordering::SeqCst))?;
        self.close_downloads().await;
        self.auth_storage.clear_auth().await.map_err(|e| {
            AuthError::Storage(StorageError::WriteFailed(
                std::io::Error::other(format!("Failed to clear auth: {}", e)),
            ))
        })?;

        info!("Cleared authentication from storage");
        Ok(())
    }

    /// Login with username/password without remembering this device.
    pub async fn login(
        &self,
        username: String,
        password: String,
        _server_url: String,
    ) -> AuthResult<(User, UserPermissions)> {
        let result =
            self.authenticate_device(username, password, false).await?;
        Ok((result.user, result.permissions))
    }

    /// Register a new user
    pub async fn register(
        &self,
        username: String,
        pin: String,
        display_name: String,
        _server_url: String,
    ) -> AuthResult<(User, UserPermissions)> {
        let epoch = self.begin_session().await;
        let request = RegisterRequest {
            username,
            password: pin,
            display_name,
        };
        let token = self
            .post_device_json(v1::auth::REGISTER, &request, false, None)
            .await?;
        self.complete_token_login(token, Some(false), epoch, None, None)
            .await
    }

    // Caller holds session_commit and has checked the expected login.
    async fn clear_local_session(
        &self,
    ) -> (u64, Option<AuthToken>, AuthResult<()>) {
        let epoch = self.session_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let token = self.api_client.get_token().await;
        let user = match self.get_current_user().await {
            Some(user) => Some(user.id),
            // The saved sign-in was not taken up yet, as without its server.
            None => self.saved_auth().await.map(|saved| saved.user.id),
        };
        self.api_client.set_token(None).await;
        self.auth_state.logout();
        let preference_result = if let Some(user) = user {
            self.auth_storage
                .set_auto_login(&user, false)
                .await
                .map_err(|e| {
                    AuthError::Internal(format!(
                        "Could not disable saved sign-in: {e}"
                    ))
                })
        } else {
            Ok(())
        };
        let result = self.clear_keychain().await.and(preference_result);
        (epoch, token, result)
    }

    /// Retire only the login whose server revocation was already observed.
    /// No logout request is needed, and device identity/trust keys are retained.
    pub async fn retire_revoked_session(
        &self,
        expected: &AdminSession,
    ) -> Option<LocalSessionRetirement> {
        self.end_local_session(expected).await
    }

    async fn end_local_session(
        &self,
        expected: &AdminSession,
    ) -> Option<LocalSessionRetirement> {
        let _commit = self.session_commit.lock().await;
        if !expected.is_current_for(&self.api_client) {
            return None;
        }
        let (epoch, _, result) = self.clear_local_session().await;
        Some(self.retirement_receipt(epoch, result))
    }

    fn retirement_receipt(
        &self,
        epoch: u64,
        local_result: AuthResult<()>,
    ) -> LocalSessionRetirement {
        LocalSessionRetirement {
            owner: self.session_epoch.clone(),
            epoch,
            client: self.api_client.clone(),
            cleanup_error: local_result.err().map(|error| {
                format!("Signed out locally; saved sign-in could not be cleared: {error}")
            }),
        }
    }

    /// End only the originating local login after an unconfirmed password operation.
    /// Never add global revocation or replay to an operation whose result is unknown.
    pub async fn end_unconfirmed_session(
        &self,
        expected: &AdminSession,
    ) -> Option<LocalSessionRetirement> {
        self.end_local_session(expected).await
    }

    /// Logout current user
    pub async fn logout(&self) -> AuthResult<()> {
        let (_, token, local_result) = {
            let _commit = self.session_commit.lock().await;
            self.check_epoch(self.session_epoch.load(Ordering::SeqCst))?;
            self.clear_local_session().await
        };
        let remote_result = self.logout_remote(token).await;
        local_result?;
        remote_result
    }

    // Explicit user-selected logout uses the original bearer. Local storage
    // errors must not suppress this bounded remote request.
    async fn logout_remote(&self, token: Option<AuthToken>) -> AuthResult<()> {
        if let Some(token) = token {
            let response = self.api_client.http_client().post(self.api_client.build_url(v1::auth::LOGOUT))
                .bearer_auth(token.access_token).json(&json!({})).timeout(std::time::Duration::from_secs(2))
                .send().await.map_err(|e| AuthError::Network(NetworkError::RequestFailed(format!("Signed out locally; server sign-out could not be confirmed: {}", e.without_url()))));
            match response {
                Ok(response) if response.status().is_success() => Ok(()),
                Ok(_) => Err(AuthError::Network(NetworkError::RequestFailed("Signed out locally; server sign-out could not be confirmed".into()))),
                Err(err) => Err(err),
            }
        } else {
            Ok(())
        }
    }

    /// Forget the stored session on this device without a server sign-out:
    /// the login expired (D6 `ClearSession`).
    pub async fn forget_session(&self) -> AuthResult<()> {
        let _commit = self.session_commit.lock().await;
        self.session_epoch.fetch_add(1, Ordering::SeqCst);
        self.api_client.set_token(None).await;
        self.auth_state.logout();
        self.clear_keychain().await
    }

    /// Switch to a different user account without app restart
    /// This will log out the current user and prompt for authentication
    pub async fn switch_user(&self) -> AuthResult<()> {
        // Log out current user
        self.logout().await?;
        Ok(())
    }

    /// Only the server can convert this sign-in into a trusted PIN device.
    /// Neither an account change nor a failure may turn verification into a reset.
    pub async fn enroll_device_pin(
        &self,
        pin: String,
        purpose: EnrollmentPurpose,
    ) -> AuthResult<()> {
        let epoch = self.session_epoch.load(Ordering::SeqCst);
        let (user_id, session_id, device_id) = self
            .auth_state
            .with_state(|state| {
                let token = state.token()?;
                Some((
                    state.user()?.id,
                    token.session_id?,
                    token.device_session_id?,
                ))
            })
            .ok_or(AuthError::NotAuthenticated)?;
        let key = self.pin_signing_key().await?;
        let local_device = self.get_or_create_device_id().await?;
        self.check_epoch(epoch)?;
        let challenge: EnrollmentChallenge = self
            .post_device_json(
                v1::auth::device::ENROLLMENT_CHALLENGE,
                &json!({"device_id":device_id, "purpose":purpose}),
                true,
                Some(local_device),
            )
            .await?;
        let belongs_to_login = |status: &EnrollmentStatus| {
            status.user_id == user_id
                && status.session_id == session_id
                && status.device_id == device_id
                && status.server_id == challenge.status.server_id
                && status.operation.as_ref().is_some_and(|op| {
                    op.challenge_id == challenge.challenge_id
                        && op.purpose == purpose
                })
        };
        if !belongs_to_login(&challenge.status)
            || challenge.status.account_has_pin
                != (purpose == EnrollmentPurpose::VerifyExisting)
            || challenge
                .status
                .operation
                .as_ref()
                .is_none_or(|op| op.state != "pending")
        {
            return Err(AuthError::NotAuthenticated);
        }
        if challenge.status.locked_until.is_some() {
            return Err(AuthError::AccountLocked);
        }
        let (salt, device_signature) = Self::sign_pin_challenge(
            &key,
            user_id,
            challenge.challenge_id,
            &challenge.nonce,
            &challenge.pin_salt,
        )?;
        let request = SetPinRequest {
            device_id,
            client_proof: Self::derive_client_pin_proof(&pin, &salt)?,
            challenge_id: challenge.challenge_id,
            device_signature,
        };
        self.check_epoch(epoch)?;
        let status: EnrollmentStatus = self
            .post_device_json(
                v1::auth::device::ENROLLMENT,
                &request,
                true,
                Some(local_device),
            )
            .await?;
        let _commit = self.session_commit.lock().await;
        self.check_epoch(epoch)?;
        if !belongs_to_login(&status) {
            return Err(AuthError::NotAuthenticated);
        }
        match status.operation.as_ref().map(|op| op.state.as_str()) {
            Some("succeeded") if status.trusted && status.account_has_pin => {
                self.cache_configured_pin(user_id).await;
                Ok(())
            }
            Some("pin_invalid") => Err(AuthError::IncorrectPin),
            Some("locked") => Err(AuthError::AccountLocked),
            _ => Err(AuthError::Internal(
                "PIN enrollment did not finish. Sign in again.".into(),
            )),
        }
    }

    /// Set PIN for current remembered device session.
    pub async fn set_device_pin(&self, pin: String) -> AuthResult<()> {
        let user = self
            .get_current_user()
            .await
            .ok_or(AuthError::NotAuthenticated)?;
        let device_session_id = self
            .current_device_session_id()
            .await?
            .ok_or(AuthError::Device(DeviceError::NotRegistered))?;
        let (challenge, pin_salt, device_signature) = self
            .request_signed_pin_challenge(device_session_id, user.id)
            .await?;
        let client_proof = Self::derive_client_pin_proof(&pin, &pin_salt)?;
        let request = SetPinRequest {
            device_id: device_session_id,
            client_proof,
            challenge_id: challenge.challenge_id,
            device_signature,
        };

        let client_device_id = self.get_or_create_device_id().await?;
        self.post_device_json_no_data(
            v1::auth::device::SET_PIN,
            &request,
            true,
            Some(client_device_id),
        )
        .await?;

        self.cache_configured_pin(user.id).await;

        Ok(())
    }

    /// Change PIN for current remembered device session.
    pub async fn change_device_pin(
        &self,
        current_pin: String,
        new_pin: String,
    ) -> AuthResult<()> {
        #[derive(serde::Serialize)]
        struct ChangePinRequest {
            /// Server-side device session id.
            device_id: Uuid,
            current_proof: String,
            new_proof: String,
            challenge_id: Uuid,
            device_signature: String,
        }

        let user = self
            .get_current_user()
            .await
            .ok_or(AuthError::NotAuthenticated)?;
        let device_session_id = self
            .current_device_session_id()
            .await?
            .ok_or(AuthError::Device(DeviceError::NotRegistered))?;
        let (challenge, pin_salt, device_signature) = self
            .request_signed_pin_challenge(device_session_id, user.id)
            .await?;
        let current_proof =
            Self::derive_client_pin_proof(&current_pin, &pin_salt)?;
        let new_proof = Self::derive_client_pin_proof(&new_pin, &pin_salt)?;

        let request = ChangePinRequest {
            device_id: device_session_id,
            current_proof,
            new_proof,
            challenge_id: challenge.challenge_id,
            device_signature,
        };

        let client_device_id = self.get_or_create_device_id().await?;
        self.post_device_json_no_data(
            v1::auth::device::CHANGE_PIN,
            &request,
            true,
            Some(client_device_id),
        )
        .await?;

        self.cache_configured_pin(user.id).await;

        Ok(())
    }

    /// Remove PIN for current remembered device session.
    pub async fn remove_device_pin(
        &self,
        current_pin: String,
    ) -> AuthResult<()> {
        #[derive(serde::Serialize)]
        struct RemovePinRequest {
            /// Server-side device session id.
            device_id: Uuid,
            current_proof: String,
            challenge_id: Uuid,
            device_signature: String,
        }

        let user = self
            .get_current_user()
            .await
            .ok_or(AuthError::NotAuthenticated)?;
        let device_session_id = self
            .current_device_session_id()
            .await?
            .ok_or(AuthError::Device(DeviceError::NotRegistered))?;
        let (challenge, pin_salt, device_signature) = self
            .request_signed_pin_challenge(device_session_id, user.id)
            .await?;
        let current_proof =
            Self::derive_client_pin_proof(&current_pin, &pin_salt)?;

        let request = RemovePinRequest {
            device_id: device_session_id,
            current_proof,
            challenge_id: challenge.challenge_id,
            device_signature,
        };

        let client_device_id = self.get_or_create_device_id().await?;
        self.post_device_json_no_data(
            v1::auth::device::REMOVE_PIN,
            &request,
            true,
            Some(client_device_id),
        )
        .await?;

        self.cache_device_status(
            user.id,
            &DeviceAuthStatus {
                device_registered: true,
                has_pin: false,
                remaining_attempts: None,
                ..DeviceAuthStatus::default()
            },
        )
        .await;

        Ok(())
    }

    /// Authenticate using username/password and optionally remember this device.
    pub async fn authenticate_device(
        &self,
        username: String,
        password: String,
        remember_device: bool,
    ) -> AuthResult<PlayerAuthResult> {
        self.authenticate_device_named(
            DeviceSignIn::Password {
                username,
                password,
                two_factor_code: None,
            },
            remember_device,
            None,
        )
        .await
    }
    pub async fn authenticate_device_named(
        &self,
        sign_in: DeviceSignIn,
        remember_device: bool,
        name: Option<String>,
    ) -> AuthResult<PlayerAuthResult> {
        let epoch = self.begin_session().await;
        let setup = self.device_setup.lock().await;
        self.check_epoch(epoch)?;
        let identity = self.get_or_create_device_identity().await?;
        let mut device_info = Self::device_info_for_identity(&identity);
        if let Some(name) = name
            .map(|n| n.trim().chars().take(128).collect::<String>())
            .filter(|n| !n.is_empty())
        {
            device_info.device_name = name;
        }
        let signing_key = if remember_device {
            Some(self.ensure_device_signing_key().await?)
        } else {
            None
        };
        let (device_public_key, device_key_alg) = signing_key
            .as_ref()
            .map(|key| {
                (
                    Some(BASE64.encode(key.verifying_key().to_bytes())),
                    Some("ed25519".to_string()),
                )
            })
            .unwrap_or((None, None));

        drop(setup);
        let request = DeviceLoginRequest {
            sign_in,
            device_info: Some(device_info),
            remember_device,
            device_public_key,
            device_key_alg,
        };

        let response: DeviceAuthResponse = self
            .post_device_json(
                v1::auth::device::LOGIN,
                &request,
                false,
                Some(identity.id),
            )
            .await?;

        self.admit_device_login(response, remember_device, epoch, None)
            .await
    }

    async fn admit_device_login(
        &self,
        response: DeviceAuthResponse,
        remember_device: bool,
        epoch: u64,
        expected_user: Option<Uuid>,
    ) -> AuthResult<PlayerAuthResult> {
        // An account can already have a PIN while this device still
        // needs to verify it. Don't advertise playback until it succeeds.
        let device_has_pin = remember_device
            && response.pin_enrollment.is_none()
            && response
                .device_registration
                .as_ref()
                .map(|registration| registration.pin_configured)
                .unwrap_or(!response.requires_pin_setup);
        let trust_expires_at = if remember_device {
            response
                .device_registration
                .as_ref()
                .and_then(|r| r.expires_at)
        } else {
            None
        };
        let (user, permissions) = self
            .complete_token_login(
                response.token,
                Some(remember_device),
                epoch,
                trust_expires_at,
                expected_user,
            )
            .await?;

        let _commit = self.session_commit.lock().await;
        self.check_epoch(epoch)?;
        let summary = crate::dto::UserListItemDto {
            id: user.id,
            username: user.username.clone(),
            display_name: user.display_name.clone(),
            avatar_url: user.avatar_url.clone(),
            has_pin: device_has_pin,
            last_login: Some(chrono::Utc::now()),
        };
        if let Err(e) = self
            .auth_storage
            .upsert_user_summary_for_server(
                self.api_client.scope_key(),
                &summary,
            )
            .await
        {
            warn!("Failed to persist user summary: {}", e);
        }

        Ok(PlayerAuthResult {
            user,
            permissions,
            device_has_pin,
            pin_enrollment: response.pin_enrollment,
        })
    }

    /// Authenticate using a stored PIN for the selected user.
    pub async fn authenticate_pin(
        &self,
        user_id: Uuid,
        pin: String,
    ) -> AuthResult<PlayerAuthResult> {
        let epoch = self.begin_session().await;
        let device_session_id = self
            .stored_device_session_id_for_user(user_id)
            .await?
            .ok_or(AuthError::Device(DeviceError::NotRegistered))?;
        let (challenge, pin_salt, device_signature) = self
            .request_signed_pin_challenge(device_session_id, user_id)
            .await?;
        let client_proof = Self::derive_client_pin_proof(&pin, &pin_salt)?;
        let request = PinLoginRequest {
            device_id: device_session_id,
            client_proof,
            challenge_id: challenge.challenge_id,
            device_signature,
        };

        let client_device_id = self.get_or_create_device_id().await?;
        let response: DeviceAuthResponse = self
            .post_device_json(
                v1::auth::device::PIN_LOGIN,
                &request,
                false,
                Some(client_device_id),
            )
            .await?;
        let (user, permissions) = self
            .complete_token_login(response.token, None, epoch, None, None)
            .await?;

        let _commit = self.session_commit.lock().await;
        self.check_epoch(epoch)?;
        let summary = crate::dto::UserListItemDto {
            id: user.id,
            username: user.username.clone(),
            display_name: user.display_name.clone(),
            avatar_url: user.avatar_url.clone(),
            has_pin: true,
            last_login: Some(chrono::Utc::now()),
        };
        if let Err(e) = self
            .auth_storage
            .upsert_user_summary_for_server(
                self.api_client.scope_key(),
                &summary,
            )
            .await
        {
            warn!("Failed to persist user summary after PIN login: {}", e);
        }

        Ok(PlayerAuthResult {
            user,
            permissions,
            device_has_pin: true,
            pin_enrollment: None,
        })
    }

    /// Check if user has PIN on this device.
    pub async fn check_device_auth(
        &self,
        user_id: Uuid,
    ) -> AuthResult<DeviceAuthStatus> {
        let cached_status = self.check_cached_device_status(user_id).await;
        let stored_device_session_id =
            self.stored_device_session_id_for_user(user_id).await?;
        let has_usable_signing_key =
            self.load_existing_device_signing_key().await?.is_some();
        if stored_device_session_id.is_some()
            && !has_usable_signing_key
            && let Err(err) = self
                .auth_storage
                .clear_device_session_for_server(
                    self.api_client.scope_key(),
                    user_id,
                )
                .await
        {
            warn!(
                "Failed to clear device session after missing signing key: {}",
                err
            );
        }

        // If not authenticated, avoid online probing. Only advertise PIN when
        // both the server device session id and local key material are present;
        // otherwise fall back to password without trapping the user in a broken
        // PIN screen.
        let is_authed = self.auth_state.with_state(|state| {
            matches!(state, AuthState::Authenticated { .. })
        });
        if !is_authed {
            if let Some(mut status) = cached_status
                && stored_device_session_id.is_some()
                && has_usable_signing_key
            {
                status.device_registered = true;
                log::info!(
                    "[Auth] Using cached device status for user {}: registered={}, has_pin={}",
                    user_id,
                    status.device_registered,
                    status.has_pin
                );
                return Ok(status);
            }

            log::info!(
                "[Auth] Device session or key unavailable for user {}; requiring password login",
                user_id
            );
            return Ok(DeviceAuthStatus {
                device_registered: false,
                has_pin: false,
                remaining_attempts: None,
                pin_policy: PinPolicyResponse::default(),
                device_trust_policy: DeviceTrustPolicyResponse::default(),
            });
        }

        let current_session_for_user = match self.get_current_user().await {
            Some(current_user) if current_user.id == user_id => {
                self.current_device_session_id().await?
            }
            _ => None,
        };
        let device_session_id = current_session_for_user
            .or(stored_device_session_id)
            .ok_or(AuthError::Device(DeviceError::NotRegistered))?;

        log::info!(
            "[Auth] Checking device status online for user {} on server device session {}",
            user_id,
            device_session_id
        );

        let status_path = format!(
            "{}?device_id={}",
            v1::auth::device::STATUS,
            device_session_id
        );

        let status: DeviceAuthStatus =
            self.api_client.get(&status_path).await.map_err(|e| {
                AuthError::Network(NetworkError::RequestFailed(e.to_string()))
            })?;

        log::info!(
            "[Auth] Device status for user {}: registered={}, has_pin={}, attempts_remaining={:?}",
            user_id,
            status.device_registered,
            status.has_pin,
            status.remaining_attempts
        );

        if status.device_registered {
            self.cache_device_status(user_id, &status).await;
        } else if let Err(err) = self
            .auth_storage
            .clear_device_session_for_server(
                self.api_client.scope_key(),
                user_id,
            )
            .await
        {
            warn!("Failed to clear unregistered device session: {}", err);
        }

        Ok(status)
    }

    /// Check cached device status using locally stored user summaries
    async fn check_cached_device_status(
        &self,
        user_id: Uuid,
    ) -> Option<DeviceAuthStatus> {
        if let Ok(users) = self
            .auth_storage
            .load_user_summaries_for_server(self.api_client.scope_key())
            .await
            && let Some(u) = users.into_iter().find(|u| u.id == user_id)
        {
            return Some(DeviceAuthStatus {
                device_registered: true,
                has_pin: u.has_pin,
                remaining_attempts: None,
                pin_policy: PinPolicyResponse::default(),
                device_trust_policy: DeviceTrustPolicyResponse::default(),
            });
        }
        None
    }

    async fn cache_configured_pin(&self, user_id: Uuid) {
        self.cache_device_status(
            user_id,
            &DeviceAuthStatus {
                device_registered: true,
                has_pin: true,
                ..DeviceAuthStatus::default()
            },
        )
        .await;
    }

    /// Cache device status by updating user summary
    async fn cache_device_status(
        &self,
        user_id: Uuid,
        status: &DeviceAuthStatus,
    ) {
        if let Ok(mut users) = self
            .auth_storage
            .load_user_summaries_for_server(self.api_client.scope_key())
            .await
        {
            let mut updated = false;
            for u in users.iter_mut() {
                if u.id == user_id {
                    u.has_pin = status.has_pin;
                    updated = true;
                    break;
                }
            }
            if updated
                && let Err(e) = self
                    .auth_storage
                    .save_user_summaries_for_server(
                        self.api_client.scope_key(),
                        &users,
                    )
                    .await
            {
                warn!("Failed to update cached user summaries: {}", e);
            }
        }
    }

    /// Get or create device ID
    async fn get_or_create_device_id(&self) -> AuthResult<Uuid> {
        Ok(self.get_or_create_device_identity().await?.id)
    }

    /// Expose the current device identifier to callers that need to identify themselves
    pub async fn current_device_id(&self) -> AuthResult<Uuid> {
        self.get_or_create_device_id().await
    }

    /// Get current authenticated user
    pub async fn get_current_user(&self) -> Option<User> {
        if self.endpoint_is_retired() {
            return None;
        }
        self.auth_state.with_state(|state| match state {
            AuthState::Authenticated { user, .. } => Some(*user.clone()),
            _ => None,
        })
    }

    /// Get current user permissions
    pub async fn get_current_permissions(&self) -> Option<UserPermissions> {
        if self.endpoint_is_retired() {
            return None;
        }
        self.auth_state.with_state(|state| match state {
            AuthState::Authenticated { permissions, .. } => {
                Some(*permissions.clone())
            }
            _ => None,
        })
    }

    /// Check if auto-login is enabled for current user
    pub async fn is_auto_login_enabled(&self) -> bool {
        if let Some(user) = self.get_current_user().await {
            self.auth_storage
                .is_auto_login_enabled(&user.id)
                .await
                .unwrap_or(false)
        } else {
            false
        }
    }

    /// Set auto-login preference scoped to either the device or the user default.
    pub async fn set_auto_login_scope(
        &self,
        enabled: bool,
        scope: AutoLoginScope,
    ) -> AuthResult<()> {
        let epoch = self.session_epoch.load(Ordering::SeqCst);
        // Apply device preference under the same commit lock as refresh persistence.
        let access_token = {
            let _commit = self.session_commit.lock().await;
            self.check_epoch(epoch)?;
            let AuthState::Authenticated {
                mut user,
                token,
                permissions,
                server_url,
            } = self.auth_state.current()
            else {
                return Err(AuthError::NotAuthenticated);
            };
            self.auth_storage
                .set_auto_login(&user.id, enabled)
                .await
                .map_err(|e| AuthError::Internal(e.to_string()))?;
            let access_token = token.access_token.clone();
            user.preferences.auto_login_enabled = enabled;
            self.auth_state.authenticate(
                *user,
                token,
                *permissions,
                server_url,
            );
            if !enabled {
                *self.device_trust_expires_at.lock().await = None;
            }
            self.save_current_auth_locked().await?;
            access_token
        };
        if matches!(scope, AutoLoginScope::UserDefault) {
            self.check_epoch(epoch)?;
            self.api_client
                .put_with_access_token::<_, serde_json::Value>(
                    v1::users::CURRENT_PREFERENCES,
                    &json!({"auto_login_enabled": enabled}),
                    &access_token,
                )
                .await
                .map_err(|e| {
                    AuthError::Network(NetworkError::RequestFailed(
                        e.to_string(),
                    ))
                })?;
            self.check_epoch(epoch)?;
        }
        Ok(())
    }

    /// Backwards-compatible helper that applies the user-default scope.
    pub async fn set_auto_login(&self, enabled: bool) -> AuthResult<()> {
        self.set_auto_login_scope(enabled, AutoLoginScope::UserDefault)
            .await
    }

    async fn get_known_device_users(
        &self,
    ) -> AuthResult<Option<Vec<UserListItemDto>>> {
        let identity = self.get_or_create_device_identity().await?;
        let device_info = Self::device_info_for_identity(&identity);
        let response: KnownDeviceProfilesResponse = self
            .post_device_json(
                v1::auth::device::KNOWN_USERS,
                &KnownDeviceProfilesRequest {
                    device_info: Some(device_info),
                },
                false,
                Some(identity.id),
            )
            .await?;

        if !response.known_device || response.users.is_empty() {
            return Ok(None);
        }

        let users = response
            .users
            .into_iter()
            .map(|user| UserListItemDto {
                id: user.id,
                username: user.username,
                display_name: user.display_name,
                avatar_url: user.avatar_url,
                has_pin: user.has_pin,
                last_login: None,
            })
            .collect::<Vec<_>>();

        if let Err(e) = self
            .auth_storage
            .save_user_summaries_for_server(self.api_client.scope_key(), &users)
            .await
        {
            warn!("Failed to save known-device user summaries: {}", e);
        }

        Ok(Some(users))
    }

    /// Get all users (for user selection screen)
    ///
    /// This method sends stable device info to get appropriate user information
    /// based on whether the backend recognizes this device.
    pub async fn get_all_users(&self) -> AuthResult<Vec<UserListItemDto>> {
        // Check if we have an active auth token
        let has_auth = self.auth_state.with_state(|state| {
            matches!(state, AuthState::Authenticated { .. })
        });

        let users: Vec<UserListItemDto> = if has_auth {
            // Use authenticated endpoint and update local cache
            let fetched: Vec<UserListItemDto> =
                self.api_client.get(v1::users::LIST_AUTH).await.map_err(
                    |e| {
                        AuthError::Network(NetworkError::RequestFailed(
                            e.to_string(),
                        ))
                    },
                )?;
            if let Err(e) = self
                .auth_storage
                .save_user_summaries_for_server(
                    self.api_client.scope_key(),
                    &fetched,
                )
                .await
            {
                warn!("Failed to save user summaries: {}", e);
            }
            fetched
        } else {
            // The connection lifecycle's probe answered before the login
            // flow asked (D6: its probe is the only reachability check), so
            // only this lookup's own failure decides whether cached users
            // stand in as an offline hint.
            match self.get_known_device_users().await {
                Ok(Some(users)) => return Ok(users),
                Ok(None) => Vec::new(),
                Err(err) => {
                    warn!("Known-device user lookup failed: {}", err);
                    let msg = err.to_string().to_ascii_lowercase();
                    let looks_like_connectivity = msg.contains("timeout")
                        || msg.contains("timed out")
                        || msg.contains("dns")
                        || msg.contains("failed to resolve")
                        || msg.contains("connection refused")
                        || msg.contains("connection reset")
                        || msg.contains("no route to host")
                        || msg.contains("network unreachable")
                        || msg.contains("host unreachable");

                    if looks_like_connectivity {
                        match self
                            .auth_storage
                            .load_user_summaries_for_server(
                                self.api_client.scope_key(),
                            )
                            .await
                        {
                            Ok(users) => users,
                            Err(e) => {
                                warn!(
                                    "Failed to load cached user summaries during offline fallback: {}",
                                    e
                                );
                                Vec::new()
                            }
                        }
                    } else {
                        // Not a connectivity error: treat this as a hard failure and clear any stale cache
                        if let Err(e) = self
                            .auth_storage
                            .clear_user_summaries_for_server(
                                self.api_client.scope_key(),
                            )
                            .await
                        {
                            warn!(
                                "Failed to clear cached user summaries after a known-device lookup error: {}",
                                e
                            );
                        }
                        Vec::new()
                    }
                }
            }
        };

        Ok(users)
    }

    /// Clear the user cache for the current server base URL
    pub async fn clear_current_server_user_cache(&self) -> AuthResult<()> {
        self.check_epoch(self.session_epoch.load(Ordering::SeqCst))?;
        self.auth_storage
            .clear_user_summaries_for_server(self.api_client.scope_key())
            .await
            .map_err(|e| {
                AuthError::Storage(StorageError::WriteFailed(
                    std::io::Error::other(format!(
                        "Failed to clear server-scoped user cache: {}",
                        e
                    )),
                ))
            })
    }

    /// Clear local auth, remembered-device, and fallback caches for recovery.
    pub async fn reset_local_auth_state(&self) -> AuthResult<()> {
        let _commit = self.session_commit.lock().await;
        self.check_epoch(self.session_epoch.load(Ordering::SeqCst))?;
        let _setup = self.device_setup.lock().await;
        self.session_epoch.fetch_add(1, Ordering::SeqCst);
        self.api_client.set_token(None).await;
        self.auth_state.logout();
        {
            let mut guard = self.device_trust_expires_at.lock().await;
            *guard = None;
        }

        let base_url = self.api_client.scope_key().to_string();
        let mut errors = Vec::new();

        if let Err(err) = self.clear_keychain().await {
            errors.push(format!("auth cache: {}", err));
        }
        if let Err(err) = self
            .auth_storage
            .clear_user_summaries_for_server(&base_url)
            .await
        {
            errors.push(format!("user cache: {}", err));
        }
        if let Err(err) = self
            .auth_storage
            .clear_device_sessions_for_server(&base_url)
            .await
        {
            errors.push(format!("device sessions: {}", err));
        }
        if let Err(err) = self.auth_storage.clear_auto_login_preferences().await
        {
            errors.push(format!("auto-login preferences: {}", err));
        }
        if let Err(err) = self.auth_storage.clear_device_key().await {
            errors.push(format!("device key: {}", err));
        }
        if let Err(err) = self.auth_storage.disable_admin_pin_unlock().await {
            errors.push(format!("admin PIN unlock: {}", err));
        }
        let mut identity = self.identity.lock().await;
        *identity = None;
        if let Err(err) = tokio::fs::remove_file(&self.identity_path).await {
            if err.kind() != std::io::ErrorKind::NotFound {
                errors.push(format!("device identity: {}", err));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(AuthError::Storage(StorageError::WriteFailed(
                std::io::Error::other(format!(
                    "Failed to clear all local auth state: {}",
                    errors.join(", ")
                )),
            )))
        }
    }

    /// Derive a deterministic client-side PIN proof (PHC string) scoped to the provided salt.
    ///
    /// Construction:
    /// - password material = pin || user_salt (server-managed)
    /// - Argon2id params: m=64MiB, t=3, p=1, outlen=32
    /// - Argon2 salt = user_salt
    fn derive_client_pin_proof(
        pin: &str,
        user_salt: &[u8],
    ) -> AuthResult<String> {
        use argon2::password_hash::{PasswordHasher, SaltString};
        use argon2::{Algorithm, Argon2, Params, ParamsBuilder, Version};

        if user_salt.is_empty() {
            return Err(AuthError::Internal("missing PIN salt".to_string()));
        }

        // Password material: pin || user_salt bytes
        let mut material = Vec::with_capacity(pin.len() + user_salt.len());
        material.extend_from_slice(pin.as_bytes());
        material.extend_from_slice(user_salt);

        let salt = SaltString::encode_b64(user_salt).map_err(|_| {
            AuthError::Internal("invalid PIN salt payload".to_string())
        })?;

        let params: Params = ParamsBuilder::new()
            .m_cost(64 * 1024)
            .t_cost(3)
            .p_cost(1)
            .output_len(32)
            .build()
            .map_err(|_| {
                AuthError::Internal("invalid Argon2 parameters".to_string())
            })?;
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);

        let phc = argon2
            .hash_password(&material, &salt)
            .map_err(|_| {
                AuthError::Internal("failed to derive PIN proof".to_string())
            })?
            .to_string();
        Ok(phc)
    }

    /// Enable admin PIN unlock.
    ///
    /// Server policy currently disables admin PIN unlock: PIN sessions are
    /// playback-scoped and admin operations require full password auth.
    pub async fn enable_admin_pin_unlock(&self) -> AuthResult<()> {
        Err(AuthError::Internal(
            "Admin PIN unlock is disabled; use password authentication for admin actions".to_string(),
        ))
    }

    /// Disable admin PIN unlock.
    pub async fn disable_admin_pin_unlock(&self) -> AuthResult<()> {
        Ok(())
    }

    /// Get access to auth state store (for subscriptions)
    pub fn auth_state(&self) -> &AuthStateStore {
        &self.auth_state
    }
}

/// Get device name from system
fn get_device_name() -> String {
    #[cfg(target_os = "linux")]
    if crate::webos::profile().is_some() {
        return "LG TV".to_owned();
    }

    #[cfg(target_os = "macos")]
    {
        // Try to get computer name on macOS
        if let Ok(output) = std::process::Command::new("scutil")
            .arg("--get")
            .arg("ComputerName")
            .output()
        {
            if let Ok(name) = String::from_utf8(output.stdout) {
                let name = name.trim();
                if !name.is_empty() {
                    return format!("Mac · {name}");
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        // Try to get hostname on Linux
        if let Ok(hostname) = std::fs::read_to_string("/etc/hostname") {
            let hostname = hostname.trim();
            if !hostname.is_empty() {
                return format!("Linux desktop · {hostname}");
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        // Try to get computer name on Windows
        if let Ok(output) = std::process::Command::new("hostname").output() {
            if let Ok(name) = String::from_utf8(output.stdout) {
                let name = name.trim();
                if !name.is_empty() {
                    return format!("Windows desktop · {name}");
                }
            }
        }
    }

    // Fallback to generic name
    format!("{} Device", get_current_platform().as_ref())
}

/// Get the current platform
async fn device_fingerprint() -> AuthResult<String> {
    #[cfg(target_os = "linux")]
    if crate::webos::profile().is_some() {
        return crate::webos::public_id()
            .map_err(|e| AuthError::Internal(e.to_string()));
    }
    generate_hardware_fingerprint()
        .await
        .map_err(|e| AuthError::Internal(e.to_string()))
}

fn get_current_platform() -> Platform {
    #[cfg(target_os = "linux")]
    if crate::webos::profile().is_some() {
        return Platform::WebOS;
    }

    #[cfg(target_os = "macos")]
    return Platform::MacOS;

    #[cfg(target_os = "linux")]
    return Platform::Linux;

    #[cfg(target_os = "windows")]
    return Platform::Windows;

    #[cfg(not(any(
        target_os = "macos",
        target_os = "linux",
        target_os = "windows"
    )))]
    return Platform::Unknown;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::UserListItemDto;
    use crate::storage::AUTH_CACHE_FILE;
    use sha2::{Digest, Sha256};
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn derive_pin_proof_requires_non_empty_salt() {
        let result = AuthManager::derive_client_pin_proof("1234", &[]);
        assert!(result.is_err(), "empty salt should be rejected");
    }

    #[test]
    fn derive_pin_proof_varies_with_salt() {
        let salt_a = vec![0xAA; 16];
        let salt_b = vec![0xBB; 16];

        let proof_a = AuthManager::derive_client_pin_proof("2580", &salt_a)
            .expect("proof for salt A");
        let proof_a_repeat =
            AuthManager::derive_client_pin_proof("2580", &salt_a)
                .expect("repeat proof for salt A");
        let proof_b = AuthManager::derive_client_pin_proof("2580", &salt_b)
            .expect("proof for salt B");

        assert_eq!(
            proof_a, proof_a_repeat,
            "same salt should yield deterministic proof"
        );
        assert_ne!(
            proof_a, proof_b,
            "different salts must produce distinct proofs"
        );
    }

    // Minimal HTTP 401 responder for a single request
    async fn spawn_unauthorized_server() -> (String, tokio::task::JoinHandle<()>)
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            if let Ok((mut socket, _peer)) = listener.accept().await {
                // Read and discard request
                let mut buf = [0u8; 1024];
                let _ = socket.read(&mut buf).await;
                // Respond with 401 Unauthorized and minimal body
                let resp = b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = socket.write_all(resp).await;
                let _ = socket.shutdown().await;
            }
        });
        (format!("http://{}", addr), handle)
    }

    fn server_hash(base_url: &str) -> String {
        let normalized = base_url.trim().trim_end_matches('/').to_lowercase();
        let mut hasher = Sha256::new();
        hasher.update(normalized.as_bytes());
        let digest = hasher.finalize();
        let mut out = String::with_capacity(digest.len() * 2);
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{:02x}", b);
        }
        out
    }

    #[derive(Debug, Clone)]
    struct CapturedRequest {
        path: String,
        headers: std::collections::HashMap<String, String>,
        body: serde_json::Value,
    }

    #[derive(Debug, Clone)]
    struct DeviceAuthMock {
        user: User,
        permissions: UserPermissions,
        session_id: Uuid,
        device_session_id: Uuid,
        challenge_id: Uuid,
        challenge_nonce: Vec<u8>,
        pin_salt: Vec<u8>,
        login_pin_configured: bool,
        requires_code: bool,
        pin_enrollment: Option<EnrollmentPurpose>,
    }

    fn test_user(user_id: Uuid) -> User {
        User {
            id: user_id,
            username: "alice".to_string(),
            display_name: "Alice".to_string(),
            avatar_url: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            last_login: None,
            is_active: true,
            email: None,
            preferences: Default::default(),
        }
    }

    fn test_permissions(user_id: Uuid) -> UserPermissions {
        UserPermissions {
            user_id,
            roles: Vec::new(),
            permissions: std::collections::HashMap::new(),
            permission_details: None,
        }
    }

    async fn read_http_request(
        socket: &mut tokio::net::TcpStream,
    ) -> CapturedRequest {
        let mut buffer = Vec::new();
        let mut temp = [0u8; 1024];
        loop {
            let n = socket.read(&mut temp).await.expect("read request");
            if n == 0 {
                break;
            }
            buffer.extend_from_slice(&temp[..n]);
            if let Some(header_end) = find_header_end(&buffer) {
                let headers = String::from_utf8_lossy(&buffer[..header_end]);
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                if buffer.len() >= header_end + 4 + content_length {
                    break;
                }
            }
        }

        let header_end = find_header_end(&buffer).expect("headers complete");
        let header_text = String::from_utf8_lossy(&buffer[..header_end]);
        let mut lines = header_text.lines();
        let request_line = lines.next().expect("request line");
        let path = request_line
            .split_whitespace()
            .nth(1)
            .expect("request path")
            .to_string();
        let headers = lines
            .filter_map(|line| {
                let (name, value) = line.split_once(':')?;
                Some((
                    name.trim().to_ascii_lowercase(),
                    value.trim().to_string(),
                ))
            })
            .collect::<std::collections::HashMap<_, _>>();
        let body_bytes = &buffer[header_end + 4..];
        let body = if body_bytes.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(body_bytes)
                .unwrap_or(serde_json::Value::Null)
        };

        CapturedRequest {
            path,
            headers,
            body,
        }
    }

    fn find_header_end(buffer: &[u8]) -> Option<usize> {
        buffer.windows(4).position(|window| window == b"\r\n\r\n")
    }

    async fn write_json_response(
        socket: &mut tokio::net::TcpStream,
        status: &str,
        body: serde_json::Value,
    ) {
        let body = serde_json::to_vec(&body).expect("serialize response");
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        socket
            .write_all(response.as_bytes())
            .await
            .expect("write response headers");
        socket.write_all(&body).await.expect("write response body");
        let _ = socket.shutdown().await;
    }

    fn device_auth_token_json(mock: &DeviceAuthMock) -> serde_json::Value {
        serde_json::json!({
            "access_token": "access-token",
            "session_token": "access-token",
            "refresh_token": "refresh-token",
            "expires_in": 900,
            "session_id": mock.session_id,
            "device_session_id": mock.device_session_id,
            "user_id": mock.user.id,
            "scope": "full",
            "device_registration": {
                "id": mock.device_session_id,
                "user_id": mock.user.id,
                "device_id": mock.user.id,
                "device_name": "Test Device",
                "platform": "linux",
                "app_version": "1.0.0",
                "pin_configured": mock.login_pin_configured,
                "registered_at": Utc::now(),
                "last_used_at": Utc::now(),
                "expires_at": Utc::now(),
                "revoked": false,
                "revoked_by": null,
                "revoked_at": null
            },
            "requires_pin_setup": !mock.login_pin_configured,
            "pin_enrollment": mock.pin_enrollment
        })
    }

    fn enrollment_status(
        mock: &DeviceAuthMock,
        trusted: bool,
    ) -> EnrollmentStatus {
        EnrollmentStatus {
            server_id: Uuid::from_u128(7),
            user_id: mock.user.id,
            session_id: mock.session_id,
            device_id: mock.device_session_id,
            account_has_pin: mock.login_pin_configured || trusted,
            trusted,
            remaining_attempts: 3,
            locked_until: None,
            pin_policy: Default::default(),
            device_trust_policy: Default::default(),
            operation: Some(ferrex_core::api::types::device_enrollment::EnrollmentOperation {
                challenge_id: mock.challenge_id,
                purpose: mock.pin_enrollment.expect("expected PIN enrollment"),
                state: if trusted { "succeeded" } else { "pending" }.into(),
                expires_at: Utc::now() + chrono::Duration::minutes(2),
            }),
        }
    }

    async fn spawn_device_auth_mock(
        mock: DeviceAuthMock,
        expected_requests: usize,
    ) -> (
        String,
        std::sync::Arc<tokio::sync::Mutex<Vec<CapturedRequest>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind device auth mock");
        let addr = listener.local_addr().unwrap();
        let captured = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let captured_for_task = std::sync::Arc::clone(&captured);
        let handle = tokio::spawn(async move {
            for _ in 0..expected_requests {
                let Ok((mut socket, _peer)) = listener.accept().await else {
                    break;
                };
                let request = read_http_request(&mut socket).await;
                let path_without_query = request
                    .path
                    .split('?')
                    .next()
                    .unwrap_or(request.path.as_str())
                    .to_string();
                let challenge = mock.requires_code
                    && path_without_query == v1::auth::device::LOGIN
                    && request.body.get("two_factor_code").is_none();
                captured_for_task.lock().await.push(request);
                if challenge {
                    write_json_response(
                        &mut socket,
                        "428 Precondition Required",
                        json!({"status": "error", "error": "Enter a code"}),
                    )
                    .await;
                    continue;
                }

                let body = match path_without_query.as_str() {
                    v1::auth::device::LOGIN => serde_json::json!({
                        "status": "success",
                        "data": device_auth_token_json(&mock)
                    }),
                    v1::auth::device::ENROLLMENT_CHALLENGE => json!({
                        "status": "success",
                        "data": {
                            "challenge_id": mock.challenge_id,
                            "nonce": BASE64.encode(&mock.challenge_nonce),
                            "pin_salt": BASE64.encode(&mock.pin_salt),
                            "expires_at": Utc::now() + chrono::Duration::minutes(2),
                            "status": enrollment_status(&mock, false),
                        }
                    }),
                    v1::auth::device::ENROLLMENT => json!({
                        "status": "success",
                        "data": enrollment_status(&mock, true),
                    }),
                    v1::auth::device::PIN_CHALLENGE => serde_json::json!({
                        "status": "success",
                        "data": {
                            "challenge_id": mock.challenge_id,
                            "nonce": BASE64.encode(&mock.challenge_nonce),
                            "expires_in_secs": 120,
                            "pin_salt": BASE64.encode(&mock.pin_salt)
                        }
                    }),
                    v1::auth::device::PIN_LOGIN => serde_json::json!({
                        "status": "success",
                        "data": device_auth_token_json(&mock)
                    }),
                    v1::users::CURRENT => serde_json::to_value(
                        ApiResponse::success(mock.user.clone()),
                    )
                    .expect("user response"),
                    v1::roles::MY_PERMISSIONS => serde_json::to_value(
                        ApiResponse::success(mock.permissions.clone()),
                    )
                    .expect("permissions response"),
                    _ => serde_json::json!({
                        "status": "error",
                        "error": format!("unexpected path {path_without_query}")
                    }),
                };
                let status = if body["status"] == "error" {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                write_json_response(&mut socket, status, body).await;
            }
        });

        (format!("http://{}", addr), captured, handle)
    }

    fn manager_with_temp_storage(
        base_url: String,
        storage: AuthStorage,
        client_device_id: Uuid,
    ) -> AuthManager {
        let client = ApiClient::new(base_url);
        let identity_path = storage.cache_path().with_file_name("device.json");
        let manager =
            AuthManager::with_context(client, Arc::new(storage), identity_path);
        *manager.identity.try_lock().unwrap() = Some(DeviceIdentity {
            id: client_device_id,
            fingerprint: "test-hardware-fingerprint".into(),
            created_at: Utc::now(),
            name: "Test device".into(),
        });
        manager
    }

    #[tokio::test]
    async fn unauthenticated_401_clears_server_scoped_user_cache() {
        let (base_url, _server_handle) = spawn_unauthorized_server().await;

        // Create auth storage in a temp directory
        let tmp = TempDir::new().unwrap();
        let cache_path = tmp.path().join(AUTH_CACHE_FILE);
        let storage = AuthStorage::with_cache_path(cache_path);

        // Pre-seed server-scoped user cache with one user
        let seed = vec![UserListItemDto {
            id: Uuid::now_v7(),
            username: "cached".into(),
            display_name: "Cached User".into(),
            avatar_url: None,
            has_pin: true,
            last_login: Some(Utc::now()),
        }];
        storage
            .save_user_summaries_for_server(&base_url, &seed)
            .await
            .unwrap();

        // Sanity: cache file exists
        let expected_cache = storage
            .cache_path()
            .parent()
            .unwrap()
            .join("servers")
            .join(server_hash(&base_url))
            .join("users_cache.json");
        assert!(expected_cache.exists());

        // Build ApiClient pointing to the unauthorized server
        let client = ApiClient::new(base_url.clone());
        let identity_path = storage.cache_path().with_file_name("device.json");
        let manager =
            AuthManager::with_context(client, Arc::new(storage), identity_path);

        // Call get_all_users while unauthenticated (default state)
        let users = manager.get_all_users().await.unwrap();
        assert!(users.is_empty(), "expected empty list after HTTP 401");

        // The server-scoped cache file should have been cleared
        assert!(
            !expected_cache.exists(),
            "server-scoped cache file should be removed on 401"
        );
    }

    #[tokio::test]
    async fn device_login_sends_device_contract_and_stores_session() {
        let user_id = Uuid::now_v7();
        let client_device_id = Uuid::now_v7();
        let device_session_id = Uuid::now_v7();
        let mock = DeviceAuthMock {
            user: test_user(user_id),
            permissions: test_permissions(user_id),
            session_id: Uuid::now_v7(),
            device_session_id,
            challenge_id: Uuid::now_v7(),
            challenge_nonce: vec![1, 2, 3, 4],
            pin_salt: vec![5; 16],
            login_pin_configured: true,
            requires_code: false,
            pin_enrollment: None,
        };
        let (base_url, captured, handle) =
            spawn_device_auth_mock(mock, 3).await;
        let tmp = TempDir::new().unwrap();
        let storage =
            AuthStorage::with_cache_path(tmp.path().join(AUTH_CACHE_FILE));
        let manager = manager_with_temp_storage(
            base_url.clone(),
            storage,
            client_device_id,
        );

        let result = manager
            .authenticate_device(
                "alice".to_string(),
                "correct horse".to_string(),
                true,
            )
            .await
            .expect("device login succeeds");
        handle.await.expect("mock server completes");

        assert_eq!(result.user.id, user_id);
        assert!(result.device_has_pin);
        assert_eq!(
            manager.current_device_session_id().await.unwrap(),
            Some(device_session_id)
        );
        assert!(
            manager
                .auth_storage
                .is_auto_login_enabled(&user_id)
                .await
                .unwrap(),
            "remember=true stores device-local auto-login only after login"
        );

        let stored_session = manager
            .auth_storage
            .load_device_session_for_server(&base_url, user_id)
            .await
            .unwrap()
            .expect("device session stored");
        assert_eq!(stored_session.client_device_id, client_device_id);
        assert_eq!(stored_session.device_session_id, device_session_id);

        let requests = captured.lock().await;
        let login_request = requests
            .iter()
            .find(|request| request.path == v1::auth::device::LOGIN)
            .expect("login request captured");
        assert_eq!(
            login_request.headers.get("x-device-id"),
            Some(&client_device_id.to_string())
        );
        assert_eq!(login_request.body["username"], "alice");
        assert_eq!(login_request.body["remember_device"], true);
        assert_eq!(
            login_request.body["device_info"]["device_id"],
            client_device_id.to_string()
        );
        assert_eq!(
            login_request.body["device_info"]["hardware_id"],
            "test-hardware-fingerprint"
        );
        assert_eq!(login_request.body["device_key_alg"], "ed25519");
        let public_key = login_request.body["device_public_key"]
            .as_str()
            .expect("public key present");
        assert_eq!(BASE64.decode(public_key).unwrap().len(), 32);
    }

    #[tokio::test]
    async fn a_factor_challenge_saves_no_login_until_the_code_is_accepted() {
        use crate::{adapter::AuthManagerAdapter, service::AuthService};
        let user_id = Uuid::now_v7();
        let mock = DeviceAuthMock {
            user: test_user(user_id),
            permissions: test_permissions(user_id),
            session_id: Uuid::now_v7(),
            device_session_id: Uuid::now_v7(),
            challenge_id: Uuid::now_v7(),
            challenge_nonce: vec![1, 2, 3, 4],
            pin_salt: vec![5; 16],
            login_pin_configured: false,
            requires_code: true,
            pin_enrollment: Some(EnrollmentPurpose::CreateIfAbsent),
        };
        let (base_url, captured, handle) =
            spawn_device_auth_mock(mock, 6).await;
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join(AUTH_CACHE_FILE);
        let manager = Arc::new(manager_with_temp_storage(
            base_url,
            AuthStorage::with_cache_path(path.clone()),
            Uuid::now_v7(),
        ));
        let adapter = AuthManagerAdapter::new(manager.clone());
        let login = |code| {
            adapter.authenticate_device_named(
                DeviceSignIn::Password {
                    username: "alice".into(),
                    password: "password".into(),
                    two_factor_code: code,
                },
                true,
                "Test desktop".into(),
            )
        };
        assert!(login(None).await.unwrap().is_none());
        assert!(!path.exists());
        assert!(manager.get_current_user().await.is_none());
        assert!(
            manager
                .stored_device_session_id_for_user(user_id)
                .await
                .unwrap()
                .is_none()
        );

        let signed_in = login(Some("023456".into())).await.unwrap().unwrap();
        assert_eq!(signed_in.user.id, user_id);
        assert_eq!(
            signed_in.pin_enrollment,
            Some(EnrollmentPurpose::CreateIfAbsent)
        );
        adapter
            .enroll_device_pin("2851".into(), signed_in.pin_enrollment.unwrap())
            .await
            .unwrap();
        handle.await.unwrap();
        let requests = captured.lock().await;
        assert!(requests[0].body.get("two_factor_code").is_none());
        assert_eq!(requests[1].body["two_factor_code"], "023456");
        assert_eq!(
            requests[1].body["device_public_key"],
            requests[0].body["device_public_key"]
        );
        assert_eq!(requests[4].body["purpose"], "create_if_absent");
        assert_eq!(requests[5].path, v1::auth::device::ENROLLMENT);
    }

    #[tokio::test]
    async fn provider_login_binds_existing_pin_without_replacing_it() {
        let user_id = Uuid::now_v7();
        let device_session_id = Uuid::now_v7();
        let challenge_id = Uuid::now_v7();
        let mock = DeviceAuthMock {
            user: test_user(user_id),
            permissions: test_permissions(user_id),
            session_id: Uuid::now_v7(),
            device_session_id,
            challenge_id,
            challenge_nonce: vec![1, 2, 3, 4],
            pin_salt: vec![5; 16],
            login_pin_configured: true,
            requires_code: false,
            pin_enrollment: Some(EnrollmentPurpose::VerifyExisting),
        };
        let (base_url, captured, handle) =
            spawn_device_auth_mock(mock, 5).await;
        let tmp = TempDir::new().unwrap();
        let manager = manager_with_temp_storage(
            base_url,
            AuthStorage::with_cache_path(tmp.path().join(AUTH_CACHE_FILE)),
            Uuid::now_v7(),
        );
        let result = manager
            .authenticate_device_named(
                DeviceSignIn::Provider {
                    oidc_code: "player-code".into(),
                },
                true,
                None,
            )
            .await
            .unwrap();
        assert!(!result.device_has_pin);
        assert_eq!(
            result.pin_enrollment,
            Some(EnrollmentPurpose::VerifyExisting)
        );
        manager
            .enroll_device_pin("2851".into(), result.pin_enrollment.unwrap())
            .await
            .unwrap();
        handle.await.unwrap();
        let requests = captured.lock().await;
        assert_eq!(requests[0].body["oidc_code"], "player-code");
        assert!(requests[0].body.get("password").is_none());
        let challenge = &requests[3];
        let enroll = &requests[4];
        assert_eq!(challenge.path, v1::auth::device::ENROLLMENT_CHALLENGE);
        assert_eq!(challenge.body["purpose"], "verify_existing");
        assert_eq!(enroll.path, v1::auth::device::ENROLLMENT);
        for request in [challenge, enroll] {
            assert_eq!(request.headers["authorization"], "Bearer access-token");
            assert_eq!(
                request.body["device_id"],
                device_session_id.to_string()
            );
        }
        assert_eq!(enroll.body["challenge_id"], challenge_id.to_string());
        assert!(enroll.body["device_signature"].is_string());
        assert!(enroll.body.get("pin").is_none());
        assert_eq!(
            enroll.body["client_proof"],
            AuthManager::derive_client_pin_proof("2851", &[5; 16]).unwrap()
        );
        assert!(
            manager
                .check_cached_device_status(user_id)
                .await
                .unwrap()
                .has_pin
        );
    }

    #[tokio::test]
    async fn remember_false_does_not_persist_auto_login_or_public_key() {
        let user_id = Uuid::now_v7();
        let client_device_id = Uuid::now_v7();
        let mock = DeviceAuthMock {
            user: test_user(user_id),
            permissions: test_permissions(user_id),
            session_id: Uuid::now_v7(),
            device_session_id: Uuid::now_v7(),
            challenge_id: Uuid::now_v7(),
            challenge_nonce: vec![1, 2, 3, 4],
            pin_salt: vec![5; 16],
            login_pin_configured: true,
            requires_code: false,
            pin_enrollment: None,
        };
        let (base_url, captured, handle) =
            spawn_device_auth_mock(mock, 3).await;
        let tmp = TempDir::new().unwrap();
        let cache_path = tmp.path().join(AUTH_CACHE_FILE);
        let storage = AuthStorage::with_cache_path(cache_path.clone());
        let manager =
            manager_with_temp_storage(base_url, storage, client_device_id);

        let result = manager
            .authenticate_device(
                "alice".to_string(),
                "password".to_string(),
                false,
            )
            .await
            .expect("unremembered device login succeeds");
        assert!(!result.device_has_pin);
        handle.await.expect("mock server completes");

        assert!(
            !manager
                .auth_storage
                .is_auto_login_enabled(&user_id)
                .await
                .unwrap()
        );
        assert!(
            !cache_path.exists(),
            "remember=false must not persist refresh auth cache"
        );

        let requests = captured.lock().await;
        let login_request = requests
            .iter()
            .find(|request| request.path == v1::auth::device::LOGIN)
            .expect("login request captured");
        assert_eq!(login_request.body["remember_device"], false);
        assert!(login_request.body.get("device_public_key").is_none());
        assert!(login_request.body.get("device_key_alg").is_none());
    }

    #[tokio::test]
    async fn pin_login_uses_server_device_session_challenge_and_signature() {
        let user_id = Uuid::now_v7();
        let client_device_id = Uuid::now_v7();
        let device_session_id = Uuid::now_v7();
        let challenge_id = Uuid::now_v7();
        let mock = DeviceAuthMock {
            user: test_user(user_id),
            permissions: test_permissions(user_id),
            session_id: Uuid::now_v7(),
            device_session_id,
            challenge_id,
            challenge_nonce: vec![9, 8, 7, 6],
            pin_salt: vec![0xAB; 16],
            login_pin_configured: true,
            requires_code: false,
            pin_enrollment: None,
        };
        let (base_url, captured, handle) =
            spawn_device_auth_mock(mock, 4).await;
        let tmp = TempDir::new().unwrap();
        let storage =
            AuthStorage::with_cache_path(tmp.path().join(AUTH_CACHE_FILE));
        let manager = manager_with_temp_storage(
            base_url.clone(),
            storage,
            client_device_id,
        );
        manager.ensure_device_signing_key().await.unwrap();
        manager
            .auth_storage
            .save_device_session_for_server(
                &base_url,
                user_id,
                client_device_id,
                device_session_id,
            )
            .await
            .unwrap();

        let result = manager
            .authenticate_pin(user_id, "1234".to_string())
            .await
            .expect("pin login succeeds");
        handle.await.expect("mock server completes");

        assert_eq!(result.user.id, user_id);
        assert!(result.device_has_pin);

        let requests = captured.lock().await;
        let challenge_request = requests
            .iter()
            .find(|request| request.path == v1::auth::device::PIN_CHALLENGE)
            .expect("challenge request captured");
        assert_eq!(
            challenge_request.body["device_id"],
            device_session_id.to_string()
        );
        assert_eq!(
            challenge_request.headers.get("x-device-id"),
            Some(&client_device_id.to_string())
        );

        let pin_request = requests
            .iter()
            .find(|request| request.path == v1::auth::device::PIN_LOGIN)
            .expect("pin login request captured");
        assert_eq!(
            pin_request.body["device_id"],
            device_session_id.to_string()
        );
        assert_eq!(pin_request.body["challenge_id"], challenge_id.to_string());
        assert_ne!(pin_request.body["client_proof"], "1234");
        assert!(
            pin_request.body["client_proof"]
                .as_str()
                .unwrap()
                .starts_with("$argon2id$")
        );
        assert_eq!(
            BASE64
                .decode(pin_request.body["device_signature"].as_str().unwrap())
                .unwrap()
                .len(),
            64
        );
    }

    #[tokio::test]
    async fn missing_device_key_hides_pin_and_clears_stale_session() {
        let user_id = Uuid::now_v7();
        let client_device_id = Uuid::now_v7();
        let base_url = "http://127.0.0.1:9".to_string();
        let tmp = TempDir::new().unwrap();
        let storage =
            AuthStorage::with_cache_path(tmp.path().join(AUTH_CACHE_FILE));
        storage
            .save_user_summaries_for_server(
                &base_url,
                &[UserListItemDto {
                    id: user_id,
                    username: "alice".into(),
                    display_name: "Alice".into(),
                    avatar_url: None,
                    has_pin: true,
                    last_login: Some(Utc::now()),
                }],
            )
            .await
            .unwrap();
        storage
            .save_device_session_for_server(
                &base_url,
                user_id,
                client_device_id,
                Uuid::now_v7(),
            )
            .await
            .unwrap();
        let manager = manager_with_temp_storage(
            base_url.clone(),
            storage,
            client_device_id,
        );

        let status = manager
            .check_device_auth(user_id)
            .await
            .expect("status fallback succeeds");
        assert!(!status.device_registered);
        assert!(!status.has_pin);
        assert!(
            manager
                .auth_storage
                .load_device_session_for_server(&base_url, user_id)
                .await
                .unwrap()
                .is_none(),
            "missing/corrupt key should clear stale server session mapping"
        );
    }
}

#[cfg(test)]
mod session_tests;
