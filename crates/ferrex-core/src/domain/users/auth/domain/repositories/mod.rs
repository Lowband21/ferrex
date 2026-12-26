use anyhow::Result;
use async_trait::async_trait;
use uuid::Uuid;

use crate::domain::users::auth::domain::aggregates::{
    DeviceSession, UserAuthentication,
};
use crate::domain::users::auth::domain::value_objects::{
    DeviceFingerprint, RefreshToken, RevocationReason, SessionScope,
};
use chrono::{DateTime, Utc};
use serde_json::Value;

#[async_trait]
pub trait UserAuthenticationRepository: Send + Sync {
    async fn find_by_id(
        &self,
        user_id: Uuid,
    ) -> Result<Option<UserAuthentication>>;
    async fn find_by_username(
        &self,
        username: &str,
    ) -> Result<Option<UserAuthentication>>;
    async fn save(&self, user_auth: &UserAuthentication) -> Result<()>;
}

#[async_trait]
pub trait DeviceSessionRepository: Send + Sync {
    async fn find_by_id(
        &self,
        session_id: Uuid,
    ) -> Result<Option<DeviceSession>>;
    async fn find_by_user_and_fingerprint(
        &self,
        user_id: Uuid,
        fingerprint: &DeviceFingerprint,
    ) -> Result<Option<DeviceSession>>;
    async fn find_by_user_id(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<DeviceSession>>;
    /// Only a new registration may allocate a name and create a row.
    async fn insert(&self, session: &DeviceSession) -> Result<()> {
        self.save(session).await?;
        Ok(())
    }
    /// Update an existing registration. Stale writes must not recreate it.
    async fn save(&self, session: &DeviceSession) -> Result<Option<Uuid>>;
    async fn exists_by_fingerprint(
        &self,
        fingerprint: &DeviceFingerprint,
    ) -> Result<bool>;
    async fn pin_status_by_fingerprint(
        &self,
        fingerprint: &DeviceFingerprint,
    ) -> Result<Vec<DevicePinStatus>>;
}

#[derive(Debug, Clone)]
pub struct DevicePinStatus {
    pub user_id: Uuid,
    pub has_pin: bool,
}

#[derive(Debug, Clone)]
pub struct RefreshTokenRecord {
    pub id: Uuid,
    pub user_id: Uuid,
    pub device_session_id: Option<Uuid>,
    pub session_id: Option<Uuid>,
    pub token: RefreshToken,
    pub revoked: bool,
    pub revoked_reason: Option<String>,
    pub used_count: i32,
    pub origin_scope: SessionScope,
}

#[async_trait]
pub trait RefreshTokenRepository: Send + Sync {
    async fn session_ids_for_family(
        &self,
        owner: Uuid,
        family: Uuid,
    ) -> Result<Vec<Uuid>>;
    #[allow(clippy::too_many_arguments)]
    async fn insert_refresh_token(
        &self,
        token_hash: &str,
        user_id: Uuid,
        device_session_id: Option<Uuid>,
        session_id: Option<Uuid>,
        issued_at: DateTime<Utc>,
        expires_at: DateTime<Utc>,
        family_id: Uuid,
        generation: i32,
        origin_scope: SessionScope,
    ) -> Result<Uuid>;

    async fn get_active_refresh_token(
        &self,
        token_hash: &str,
    ) -> Result<Option<RefreshTokenRecord>>;

    async fn mark_used(
        &self,
        token_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()>;

    /// The session that a used-up renewal brought, if nobody has used it or
    /// renewed it yet. Nobody can until the transaction is over.
    async fn unused_session_after(
        &self,
        _used_up: &RefreshToken,
    ) -> Result<Option<Uuid>> {
        Ok(None)
    }

    async fn revoke_family(
        &self,
        family_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()>;

    async fn revoke_for_user(
        &self,
        user_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()>;

    async fn revoke_for_device(
        &self,
        device_session_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()>;

    async fn revoke_for_session(
        &self,
        session_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()>;
}

#[async_trait]
pub trait AuthSessionRepository: Send + Sync {
    async fn find_by_id(
        &self,
        session_id: Uuid,
    ) -> Result<Option<AuthSessionRecord>>;
    async fn insert_session(
        &self,
        user_id: Uuid,
        device_session_id: Option<Uuid>,
        scope: SessionScope,
        token_hash: &str,
        created_at: DateTime<Utc>,
        expires_at: DateTime<Utc>,
    ) -> Result<Uuid>;

    /// Record server-verified PIN and device possession for this exact login.
    /// Implementations must fail rather than issue a PIN login without provenance.
    async fn mark_pin_authenticated(
        &self,
        _session_id: Uuid,
        _user_id: Uuid,
        _device_session_id: Uuid,
    ) -> Result<()> {
        anyhow::bail!("PIN session provenance is not supported")
    }

    /// Notes that nobody has used a session yet. The first [`touch`] takes the
    /// note away, and until then the session needs one.
    ///
    /// [`touch`]: AuthSessionRepository::touch
    async fn mark_unused(&self, _session_id: Uuid) -> Result<()> {
        Ok(())
    }

    async fn revoke_by_hash(
        &self,
        token_hash: &str,
        reason: RevocationReason,
    ) -> Result<()>;

    /// Look up a session by token hash. The returned `needs_touch` is computed
    /// with the database clock using the same interval guard as [`touch`], so
    /// callers can skip the no-op UPDATE round trip for recently active sessions.
    ///
    /// [`touch`]: AuthSessionRepository::touch
    async fn find_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<AuthSessionLookup>>;

    /// Bump `last_activity`; implementations keep the minimum-interval guard
    /// so a stale `needs_touch` observed by a concurrent request is harmless.
    async fn touch(&self, session_id: Uuid) -> Result<()>;

    async fn list_by_user(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<AuthSessionRecord>>;

    async fn revoke_by_user(
        &self,
        user_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()>;

    async fn revoke_by_device(
        &self,
        device_session_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()>;

    async fn revoke_by_id(
        &self,
        session_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()>;

    /// Ends whatever somebody got to stream with that names neither a device
    /// nor the session that asked for it.
    async fn revoke_tickets(
        &self,
        user_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()>;

    /// The live (unrevoked, unexpired) native playback grant that this login
    /// issued for this media, if any; the latest-expiring one wins.
    async fn find_live_playback_grant(
        &self,
        _user_id: Uuid,
        _parent_session_id: Uuid,
        _media_id: Uuid,
    ) -> Result<Option<Uuid>> {
        anyhow::bail!("native playback grants are not supported")
    }

    /// Move a live grant's expiry forward to `expires_at` when its stored
    /// credential hash is `token_hash`. Never shortens, revives an expired
    /// grant or touches a revoked one; returns the resulting expiry, or `None`
    /// when no live grant matched.
    async fn extend_playback_grant(
        &self,
        _grant_id: Uuid,
        _token_hash: &str,
        _expires_at: DateTime<Utc>,
    ) -> Result<Option<DateTime<Utc>>> {
        anyhow::bail!("native playback grants are not supported")
    }

    /// Persist a new playback-scoped grant with its lookup binding.
    async fn insert_playback_grant(
        &self,
        _grant: PlaybackGrantRecord<'_>,
    ) -> Result<()> {
        anyhow::bail!("native playback grants are not supported")
    }
}

/// A native playback grant: a `SessionScope::Playback` row whose credential is
/// bound to one media file and the login (`parent_session_id`) that asked for it.
#[derive(Debug, Clone, Copy)]
pub struct PlaybackGrantRecord<'a> {
    pub id: Uuid,
    pub user_id: Uuid,
    pub device_session_id: Option<Uuid>,
    pub parent_session_id: Uuid,
    pub media_id: Uuid,
    pub token_hash: &'a str,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct DeviceChallengeRecord {
    pub id: Uuid,
    pub device_session_id: Uuid,
    pub nonce: Vec<u8>,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub used: bool,
}

#[async_trait]
pub trait DeviceChallengeRepository: Send + Sync {
    async fn insert_challenge(
        &self,
        device_session_id: Uuid,
        nonce: &[u8],
        expires_at: DateTime<Utc>,
    ) -> Result<Uuid>;

    async fn get(&self, id: Uuid) -> Result<Option<DeviceChallengeRecord>>;

    async fn mark_used(&self, id: Uuid) -> Result<()>;

    /// Atomically mark a challenge as used if it is unused and not expired,
    /// returning (device_session_id, nonce) on success.
    async fn consume_if_fresh(
        &self,
        id: Uuid,
    ) -> Result<Option<(Uuid, Vec<u8>)>>;
}

#[derive(Debug, Clone)]
pub struct AuthSessionRecord {
    pub id: Uuid,
    pub user_id: Uuid,
    pub device_session_id: Option<Uuid>,
    pub scope: SessionScope,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub last_activity: DateTime<Utc>,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub metadata: Value,
    pub revoked: bool,
}

/// A session row plus whether validating it should refresh `last_activity`.
#[derive(Debug, Clone)]
pub struct AuthSessionLookup {
    pub record: AuthSessionRecord,
    pub needs_touch: bool,
}

impl AuthSessionRecord {
    /// Private persisted provenance; never inferred from client or device metadata.
    pub fn is_pin_authenticated(&self) -> bool {
        self.scope == SessionScope::Playback
            && self.device_session_id.is_some()
            && self.metadata.get("ferrex_pin_login_v1")
                == Some(&Value::Bool(true))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthAuditEventKind {
    PasswordLoginSuccess,
    PasswordLoginFailure,
    PinLoginSuccess,
    PinLoginFailure,
    DeviceRegistered,
    DeviceRevoked,
    PinSet,
    PinRemoved,
    SessionCreated,
    SessionRevoked,
    AutoLogin,
}

impl AuthAuditEventKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::PasswordLoginSuccess => "password_login_success",
            Self::PasswordLoginFailure => "password_login_failure",
            Self::PinLoginSuccess => "pin_login_success",
            Self::PinLoginFailure => "pin_login_failure",
            Self::DeviceRegistered => "device_registered",
            Self::DeviceRevoked => "device_revoked",
            Self::PinSet => "pin_set",
            Self::PinRemoved => "pin_removed",
            Self::SessionCreated => "session_created",
            Self::SessionRevoked => "session_revoked",
            Self::AutoLogin => "auto_login",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AuthEventLog {
    pub event_type: AuthAuditEventKind,
    pub user_id: Option<Uuid>,
    pub device_session_id: Option<Uuid>,
    pub session_id: Option<Uuid>,
    pub success: bool,
    pub failure_reason: Option<String>,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub metadata: Value,
    pub occurred_at: DateTime<Utc>,
}

impl AuthEventLog {
    pub fn with_metadata(mut self, metadata: Value) -> Self {
        self.metadata = metadata;
        self
    }
}

#[async_trait]
pub trait AuthEventRepository: Send + Sync {
    async fn record(&self, events: Vec<AuthEventLog>) -> Result<()>;
}
