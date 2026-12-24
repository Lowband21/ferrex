//! Phone-reviewed TV authorization. Every credential mutation joins the existing
//! user transaction; bearer values leave it only after a successful commit.
use super::tv_authorization_proof::*;
use super::{AuthenticationError, AuthenticationService, TokenBundle};
use crate::api::types::tv_authorization::*;
use crate::domain::users::auth::{
    domain::{
        aggregates::{DeviceSession, DeviceSessionClientMetadata},
        services::{AuthEventContext, DeviceTrustService},
        value_objects::{DeviceFingerprint, RevocationReason, SessionScope},
    },
    infrastructure::repositories::{
        connection::{AuthConnection, AuthTransaction},
        tv_authorization_repository::{TvRepository, TvRow},
    },
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, Duration, Utc};
use rand::{TryRngCore, rngs::OsRng};
use std::{net::IpAddr, sync::Arc};
use tokio::sync::Mutex;
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum TvAuthError {
    #[error("invalid_request")]
    Invalid,
    #[error("authorization_unavailable")]
    Unavailable,
    #[error("authorization_not_found")]
    NotFound,
    #[error("authorization_conflict")]
    Conflict,
    #[error("authorization_denied")]
    Forbidden,
    #[error("rate_limited")]
    Limited(u32),
}
impl From<anyhow::Error> for TvAuthError {
    fn from(_: anyhow::Error) -> Self {
        Self::Unavailable
    }
}
impl From<sqlx::Error> for TvAuthError {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}
impl From<AuthenticationError> for TvAuthError {
    fn from(_: AuthenticationError) -> Self {
        Self::Forbidden
    }
}
impl From<&'static str> for TvAuthError {
    fn from(_: &'static str) -> Self {
        Self::Invalid
    }
}
type Result<T> = std::result::Result<T, TvAuthError>;
#[derive(Clone, Copy)]
pub struct TvActor {
    pub user_id: Uuid,
    pub session_id: Uuid,
}
pub enum TvRedemption {
    Delivered {
        status: TvStatus,
        bundle: TokenBundle,
        device: DeviceSession,
    },
    Consumed(TvStatus),
}
fn random() -> Result<[u8; 32]> {
    let mut b = [0; 32];
    OsRng
        .try_fill_bytes(&mut b)
        .map_err(|_| TvAuthError::Unavailable)?;
    Ok(b)
}
fn status(r: &TvRow) -> Result<TvStatus> {
    Ok(TvStatus {
        challenge_id: r.id,
        state: serde_json::from_value(serde_json::Value::String(
            r.state.clone(),
        ))
        .map_err(|_| TvAuthError::Unavailable)?,
        revision: r.revision.to_string(),
        expires_at: r.expires_at,
        recovery_until: r.recovery_until,
        poll_interval_seconds: 5,
    })
}
fn device(r: &TvRow) -> Result<TvDevice> {
    serde_json::from_value(r.device.clone())
        .map_err(|_| TvAuthError::Unavailable)
}
fn id_valid(id: Uuid, now: DateTime<Utc>) -> Result<()> {
    if id.get_version_num() != 7 {
        return Err(TvAuthError::Invalid);
    }
    let timestamp = id.get_timestamp().ok_or(TvAuthError::Invalid)?.to_unix();
    let ms = (timestamp.0 as i64) * 1000 + i64::from(timestamp.1 / 1_000_000);
    if ms > now.timestamp_millis() + 30_000
        || ms < now.timestamp_millis() - 86_400_000
    {
        return Err(TvAuthError::Invalid);
    }
    Ok(())
}
async fn commit(tx: AuthTransaction) -> Result<()> {
    tx.lock()
        .await
        .take()
        .ok_or(TvAuthError::Unavailable)?
        .commit()
        .await?;
    Ok(())
}
impl AuthenticationService {
    fn tv_pool(&self) -> Result<&sqlx::PgPool> {
        self.transaction_pool
            .as_ref()
            .ok_or(TvAuthError::Unavailable)
    }
    async fn tv_transaction(&self) -> Result<(TvRepository, AuthTransaction)> {
        let tx = Arc::new(Mutex::new(Some(crate::domain::users::auth::infrastructure::repositories::connection::CommittedAuthTransaction::new(self.tv_pool()?.begin().await?, self.revocations.clone()))));
        Ok((TvRepository(AuthConnection::Transaction(tx.clone())), tx))
    }
    fn tv_hash(&self, domain: &str, value: &[u8]) -> String {
        self.crypto.hash_token(&format!(
            "Ferrex-TV-{domain}-v1:{}",
            STANDARD.encode(value)
        ))
    }
    fn tv_peer(&self, ip: IpAddr) -> String {
        let b = match ip {
            IpAddr::V4(v) => {
                let mut b = vec![4];
                b.extend(v.octets());
                b
            }
            IpAddr::V6(v) => {
                if let Some(v) = v.to_ipv4_mapped() {
                    let mut b = vec![4];
                    b.extend(v.octets());
                    b
                } else {
                    let mut b = vec![6];
                    b.extend(v.octets());
                    b
                }
            }
        };
        self.tv_hash("peer", &b)
    }
    async fn tv_charge(
        &self,
        ip: IpAddr,
        extra: Vec<(String, i64, i64)>,
    ) -> Result<()> {
        let (repo, tx) = self.tv_transaction().await?;
        repo.capacity_lock().await?;
        let now = repo.now().await?;
        repo.cleanup(now).await?;
        let allowed = repo
            .charge(
                &format!("invalid:{}", self.tv_peer(ip)),
                60,
                now + Duration::minutes(1),
                now,
            )
            .await?;
        let mut retry_after = if allowed { 0 } else { 60 };
        for (key, limit, secs) in extra {
            if !repo
                .charge(&key, limit, now + Duration::seconds(secs), now)
                .await?
            {
                retry_after = retry_after.max(secs as u32);
            }
        }
        commit(tx).await?;
        if retry_after == 0 {
            Ok(())
        } else {
            Err(TvAuthError::Limited(retry_after))
        }
    }
    pub async fn tv_capabilities(&self) -> Result<TvCapabilities> {
        let r = TvRepository(AuthConnection::Pool(self.tv_pool()?.clone()));
        Ok(TvCapabilities {
            protocol_version: 1,
            enabled: true,
            server_id: r.server_id().await?,
            proof_format: "ferrex-tv-proof-v1".into(),
            key_algorithm: "ed25519".into(),
            challenge_ttl_seconds: 300,
            poll_interval_seconds: 5,
            native_client_verified: false,
        })
    }
    fn tv_code(&self, r: &TvRow) -> String {
        let mut bytes = r.server_id.as_bytes().to_vec();
        bytes.extend(r.id.as_bytes());
        bytes.extend(&r.code_nonce);
        let hash = self.tv_hash("human-code", &bytes);
        let digest = tv_digest(hash.as_bytes());
        let mut n =
            u64::from_be_bytes(digest[..8].try_into().expect("eight bytes"));
        let alphabet = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
        let mut out = [0; 8];
        for c in &mut out {
            *c = alphabet[(n & 31) as usize];
            n >>= 5;
        }
        String::from_utf8(out.to_vec()).expect("ASCII")
    }
    fn tv_poll_proof(&self, r: &TvRow, secret: &str) -> Result<()> {
        let raw = tv_decode::<32>(secret)?;
        if !constant_time_eq::constant_time_eq(
            self.tv_hash("poll", &raw).as_bytes(),
            r.poll_hash.as_bytes(),
        ) {
            return Err(TvAuthError::NotFound);
        }
        Ok(())
    }
    fn tv_action_check(
        &self,
        r: &TvRow,
        id: Uuid,
        a: &TvAction,
        kind: &str,
    ) -> Result<String> {
        self.tv_poll_proof(r, &a.poll_secret)?;
        if a.server_id != r.server_id
            || a.create_id != r.create_id
            || a.request_digest != r.request_digest
        {
            return Err(TvAuthError::Invalid);
        }
        let msg = tv_action_proof(kind, id, a)?;
        tv_verify(&device(r)?.public_key, &a.signature, &msg)?;
        Ok(hex::encode(tv_digest(&msg)))
    }
    pub async fn tv_create(
        &self,
        ip: IpAddr,
        r: TvCreate,
        fingerprint: DeviceFingerprint,
    ) -> Result<TvCreated> {
        self.tv_charge(
            ip,
            vec![(format!("create:{}", self.tv_peer(ip)), 5, 300)],
        )
        .await?;
        let msg = tv_create_proof(&r)?;
        tv_verify(&r.device.public_key, &r.signature, &msg)?;
        let digest = hex::encode(tv_digest(&msg));
        let (repo, tx) = self.tv_transaction().await?;
        repo.capacity_lock().await?;
        let now = repo.now().await?;
        if repo.server_id().await? != r.server_id {
            return Err(TvAuthError::Invalid);
        }
        if let Some(mut old) = repo.by_create(r.create_id).await? {
            if old.request_digest != digest {
                return Err(TvAuthError::Conflict);
            }
            self.tv_poll_proof(&old, &r.poll_secret)?;
            Self::tv_expire(&mut old, now);
            repo.save(&old).await?;
            commit(tx).await?;
            return Ok(TvCreated {
                status: status(&old)?,
                code: (old.state == "pending").then(|| self.tv_code(&old)),
                request_digest: digest,
            });
        }
        id_valid(r.create_id, now)?;
        let issued = tv_decimal(&r.issued_at_ms)? as i64;
        if issued > now.timestamp_millis() + 30_000
            || issued < now.timestamp_millis() - 86_400_000
        {
            return Err(TvAuthError::Invalid);
        }
        if !repo.has_capacity(&r.device.public_key, now).await? {
            return Err(TvAuthError::Limited(300));
        }
        let mut row = TvRow {
            id: Uuid::now_v7(),
            create_id: r.create_id,
            server_id: r.server_id,
            device: serde_json::to_value(&r.device)
                .map_err(|_| TvAuthError::Invalid)?,
            fingerprint: fingerprint.as_str().into(),
            request_digest: digest.clone(),
            poll_hash: self.tv_hash("poll", &tv_decode::<32>(&r.poll_secret)?),
            code_nonce: random()?.to_vec(),
            code_hash: String::new(),
            state: "pending".into(),
            revision: 0,
            created_at: now,
            expires_at: now + Duration::minutes(5),
            retained_until: now + Duration::hours(48),
            owner_id: None,
            approver_session_id: None,
            approver_expires_at: None,
            decision_id: None,
            decision_digest: None,
            redeem_id: None,
            redeem_digest: None,
            issued_session_id: None,
            issued_device_id: None,
            issued_family_id: None,
            recovery_until: None,
            terminal_id: None,
            terminal_digest: None,
            next_poll_at: now,
        };
        let code = self.tv_code(&row);
        row.code_hash = self.tv_hash("code-lookup", code.as_bytes());
        repo.insert(&row).await?;
        commit(tx).await?;
        Ok(TvCreated {
            status: status(&row)?,
            code: Some(code),
            request_digest: digest,
        })
    }
    fn tv_expire(r: &mut TvRow, now: DateTime<Utc>) {
        if matches!(r.state.as_str(), "pending" | "approved")
            && r.expires_at <= now
        {
            r.state = "expired".into();
            r.revision += 1;
        }
    }
    async fn tv_actor(
        &self,
        a: TvActor,
        now: DateTime<Utc>,
    ) -> Result<DateTime<Utc>> {
        let u = self
            .user_repo
            .find_by_id(a.user_id)
            .await?
            .ok_or(TvAuthError::Forbidden)?;
        if !u.is_active() || u.is_locked() {
            return Err(TvAuthError::Forbidden);
        }
        let s = self
            .session_store
            .find_by_id(a.session_id)
            .await?
            .ok_or(TvAuthError::Forbidden)?;
        if s.user_id != a.user_id
            || s.scope != SessionScope::Full
            || s.revoked
            || s.expires_at <= now
        {
            return Err(TvAuthError::Forbidden);
        }
        if let Some(id) = s.device_session_id {
            let d = self
                .session_repo
                .find_by_id(id)
                .await?
                .ok_or(TvAuthError::Forbidden)?;
            if d.user_id() != a.user_id || d.is_revoked() || !d.is_trusted() {
                return Err(TvAuthError::Forbidden);
            }
        }
        Ok(s.expires_at)
    }
    async fn tv_admit(
        &self,
        owner: Uuid,
        r: &TvRow,
    ) -> Result<Option<DeviceSession>> {
        let d = device(r)?;
        let fp = DeviceFingerprint::from_hash(r.fingerprint.clone())
            .map_err(|_| TvAuthError::Invalid)?;
        let all = self.session_repo.find_by_user_id(owner).await?;
        // Refuse identity/key reuse even when altered metadata changes the fingerprint.
        // The same device presenting both its registered ID and key is not reuse: the
        // fingerprint includes the app's User-Agent, so every app update changes it.
        let mut registered = None;
        let mut conflicts = 0;
        for existing in all {
            let same_id = existing
                .metadata()
                .get("device_id")
                .and_then(|v| v.as_str())
                .and_then(|v| Uuid::parse_str(v).ok())
                == Some(d.device_id);
            let same_key =
                existing.device_public_key() == Some(d.public_key.as_str());
            if !same_id && !same_key {
                continue;
            }
            // Neither a revoked record (no trust left) nor a keyless one (left by a
            // username/password sign-in; no key to protect) blocks approval or is
            // reused: the approved TV gets its own keyed record, as a password sign-in
            // on a revoked device gets a new one.
            if existing.is_revoked() || existing.device_public_key().is_none() {
                continue;
            }
            if !same_id
                || !same_key
                || existing.device_key_alg() != Some("ed25519")
            {
                // Every conflict is logged before refusing, so none hides behind another.
                conflicts += 1;
                tracing::warn!(
                    record = %existing.id(),
                    same_id,
                    same_key,
                    "TV sign-in refused: device ID or key belongs to another device record"
                );
                continue;
            }
            registered.get_or_insert(existing);
        }
        if conflicts > 0 {
            return Err(TvAuthError::Forbidden);
        }
        let old = self
            .session_repo
            .find_by_user_and_fingerprint(owner, &fp)
            .await?
            .filter(|old| !old.is_revoked());
        if let Some(ref old) = old
            && (old.device_key_alg() != Some("ed25519")
                || old.device_public_key() != Some(d.public_key.as_str())
                || old.metadata().get("device_id").and_then(|v| v.as_str())
                    != Some(d.device_id.to_string().as_str()))
        {
            tracing::warn!(
                record = %old.id(),
                has_key = old.device_public_key().is_some(),
                "TV sign-in refused: device fingerprint belongs to another device record"
            );
            return Err(TvAuthError::Forbidden);
        }
        // Every live session holding this key also holds this ID (checked above), so
        // the device is re-admitted on its existing record rather than registered again.
        let old = old.or(registered);
        let user = self
            .user_repo
            .find_by_id(owner)
            .await?
            .ok_or(TvAuthError::Forbidden)?;
        if !user.is_active() || user.is_locked() {
            return Err(TvAuthError::Forbidden);
        }
        tracing::info!(
            existing_record = ?old.as_ref().map(|o| o.id()),
            "TV sign-in admitted (no existing record: a new one is registered)"
        );
        Ok(old)
    }
    pub async fn tv_review(
        &self,
        ip: IpAddr,
        a: TvActor,
        code: &str,
    ) -> Result<TvReview> {
        self.tv_charge(
            ip,
            vec![
                (format!("lookup-ip:{}", self.tv_peer(ip)), 10, 600),
                (
                    format!(
                        "lookup-user:{}",
                        self.tv_hash("account", a.user_id.as_bytes())
                    ),
                    10,
                    600,
                ),
            ],
        )
        .await?;
        if code.len() != 8
            || !code
                .bytes()
                .all(|b| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(&b))
        {
            return Err(TvAuthError::NotFound);
        }
        let (service, tx) = self.begin_user_transaction(a.user_id).await?;
        let repo = TvRepository(AuthConnection::Transaction(tx.clone()));
        let now = repo.now().await?;
        let expiry = service.tv_actor(a, now).await?;
        let r = repo
            .by_code(&self.tv_hash("code-lookup", code.as_bytes()))
            .await?
            .ok_or(TvAuthError::NotFound)?;
        if r.state != "pending" || r.expires_at <= now {
            return Err(TvAuthError::NotFound);
        }
        let handle = STANDARD.encode(random()?);
        if !repo
            .review(
                &self.tv_hash("review", handle.as_bytes()),
                &r,
                a.user_id,
                a.session_id,
                expiry.min(r.expires_at),
            )
            .await?
        {
            return Err(TvAuthError::Limited(300));
        }
        commit(tx).await?;
        Ok(TvReview {
            status: status(&r)?,
            account_id: a.user_id,
            device: device(&r)?,
            request_digest: r.request_digest,
            review_handle: handle,
        })
    }
    pub async fn tv_decide(
        &self,
        ip: IpAddr,
        a: TvActor,
        id: Uuid,
        d: TvDecision,
    ) -> Result<TvStatus> {
        self.tv_charge(
            ip,
            vec![(
                format!(
                    "decision:{}",
                    self.tv_hash("account", a.user_id.as_bytes())
                ),
                5,
                300,
            )],
        )
        .await?;
        let (service, tx) = self.begin_user_transaction(a.user_id).await?;
        let repo = TvRepository(AuthConnection::Transaction(tx.clone()));
        let now = repo.now().await?;
        let expiry = service.tv_actor(a, now).await?;
        let mut r = repo.get(id).await?.ok_or(TvAuthError::NotFound)?;
        let digest = self.tv_hash(
            "decision",
            &serde_json::to_vec(&d).map_err(|_| TvAuthError::Invalid)?,
        );
        if r.decision_id == Some(d.decision_id) {
            if r.owner_id != Some(a.user_id)
                || r.approver_session_id != Some(a.session_id)
                || r.decision_digest.as_deref() != Some(&digest)
            {
                return Err(TvAuthError::Conflict);
            }
            return status(&r);
        }
        id_valid(d.decision_id, now)?;
        if r.state != "pending"
            || r.expires_at <= now
            || d.request_digest != r.request_digest
            || tv_decimal(&d.expected_revision)? != r.revision as u64
            || !repo
                .reviewed(
                    &self.tv_hash("review", d.review_handle.as_bytes()),
                    &r,
                    a.user_id,
                    a.session_id,
                    now,
                )
                .await?
        {
            return Err(TvAuthError::Conflict);
        }
        if d.approve {
            service.tv_admit(a.user_id, &r).await?;
        }
        r.state = if d.approve { "approved" } else { "denied" }.into();
        r.revision += 1;
        r.owner_id = Some(a.user_id);
        r.approver_session_id = Some(a.session_id);
        r.approver_expires_at = Some(expiry);
        r.expires_at = r.expires_at.min(expiry);
        r.decision_id = Some(d.decision_id);
        r.decision_digest = Some(digest);
        repo.save(&r).await?;
        commit(tx).await?;
        status(&r)
    }
    pub async fn tv_decision_status(
        &self,
        ip: IpAddr,
        a: TvActor,
        id: Uuid,
    ) -> Result<TvStatus> {
        self.tv_charge(ip, vec![]).await?;
        let (service, tx) = self.begin_user_transaction(a.user_id).await?;
        let repo = TvRepository(AuthConnection::Transaction(tx.clone()));
        let now = repo.now().await?;
        service.tv_actor(a, now).await?;
        let mut r = repo.get(id).await?.ok_or(TvAuthError::NotFound)?;
        if r.owner_id != Some(a.user_id)
            || r.approver_session_id != Some(a.session_id)
        {
            return Err(TvAuthError::NotFound);
        }
        Self::tv_expire(&mut r, now);
        repo.save(&r).await?;
        commit(tx).await?;
        status(&r)
    }
    // First read only discovers the immutable owner. Its transaction is dropped
    // before taking the user lock; no path upgrades a held request lock to owner.
    async fn tv_owner(&self, id: Uuid) -> Result<Option<Uuid>> {
        let repo = TvRepository(AuthConnection::Pool(self.tv_pool()?.clone()));
        Ok(repo.get(id).await?.ok_or(TvAuthError::NotFound)?.owner_id)
    }
    pub async fn tv_poll(
        &self,
        ip: IpAddr,
        id: Uuid,
        p: TvPoll,
    ) -> Result<TvStatus> {
        self.tv_charge(ip, vec![]).await?;
        let owner = self.tv_owner(id).await?;
        let (service, repo, tx) = if let Some(owner) = owner {
            let (s, t) = self.begin_user_transaction(owner).await?;
            let r = TvRepository(AuthConnection::Transaction(t.clone()));
            (Some(s), r, t)
        } else {
            let (r, t) = self.tv_transaction().await?;
            (None, r, t)
        };
        let now = repo.now().await?;
        let mut r = repo.get(id).await?.ok_or(TvAuthError::NotFound)?;
        self.tv_poll_proof(&r, &p.poll_secret)?;
        // An approval raced the ownerless lookup: retry with the established lock order.
        if r.owner_id != owner {
            return Err(TvAuthError::Conflict);
        }
        if r.next_poll_at > now {
            return Err(TvAuthError::Limited(5));
        }
        r.next_poll_at = now + Duration::seconds(5);
        Self::tv_expire(&mut r, now);
        if r.state == "approved" {
            let actor = TvActor {
                user_id: r.owner_id.ok_or(TvAuthError::Unavailable)?,
                session_id: r
                    .approver_session_id
                    .ok_or(TvAuthError::Unavailable)?,
            };
            if service
                .as_ref()
                .ok_or(TvAuthError::Unavailable)?
                .tv_actor(actor, now)
                .await
                .is_err()
            {
                r.state = "authority_unavailable".into();
                r.revision += 1;
            }
        }
        if r.state == "issued" && r.recovery_until.is_none_or(|t| t <= now) {
            return Err(TvAuthError::NotFound);
        }
        repo.save(&r).await?;
        commit(tx).await?;
        status(&r)
    }
    pub async fn tv_redeem(
        &self,
        ip: IpAddr,
        id: Uuid,
        a: TvAction,
        trust_duration: Duration,
        context: AuthEventContext,
    ) -> Result<TvRedemption> {
        self.tv_charge(ip, vec![]).await?;
        let owner = self.tv_owner(id).await?.ok_or(TvAuthError::Conflict)?;
        let (service, tx) = self.begin_user_transaction(owner).await?;
        let repo = TvRepository(AuthConnection::Transaction(tx.clone()));
        let now = repo.now().await?;
        let mut r = repo.get(id).await?.ok_or(TvAuthError::NotFound)?;
        let digest = self.tv_action_check(&r, id, &a, "redeem")?;
        if r.redeem_id == Some(a.action_id) {
            if r.redeem_digest.as_deref() != Some(&digest) {
                return Err(TvAuthError::Conflict);
            }
            if r.recovery_until.is_none_or(|t| t <= now) {
                return Err(TvAuthError::NotFound);
            }
            return Ok(TvRedemption::Consumed(status(&r)?));
        }
        id_valid(a.action_id, now)?;
        Self::tv_expire(&mut r, now);
        if r.state != "approved" {
            repo.save(&r).await?;
            commit(tx).await?;
            return Err(TvAuthError::Conflict);
        }
        if tv_decimal(&a.expected_revision)? != r.revision as u64 {
            return Err(TvAuthError::Conflict);
        }
        let actor = TvActor {
            user_id: owner,
            session_id: r
                .approver_session_id
                .ok_or(TvAuthError::Unavailable)?,
        };
        if service.tv_actor(actor, now).await.is_err() {
            r.state = "authority_unavailable".into();
            r.revision += 1;
            repo.save(&r).await?;
            commit(tx).await?;
            return Err(TvAuthError::Forbidden);
        }
        let old = service.tv_admit(owner, &r).await?;
        let d = device(&r)?;
        let metadata = DeviceSessionClientMetadata {
            platform: Some(d.platform.as_ref().to_owned()),
            app_version: Some(d.app_version.clone()),
            hardware_id: d.hardware_id.clone(),
            device_public_key: Some(d.public_key.clone()),
            device_key_alg: Some("ed25519".into()),
            trusted_until: d.remember_device.then(|| now + trust_duration),
            auto_login_enabled: Some(d.remember_device),
            metadata: Some(
                serde_json::json!({"device_id":d.device_id,"remember_device":d.remember_device}),
            ),
            ..Default::default()
        };
        let fingerprint = DeviceFingerprint::from_hash(r.fingerprint.clone())
            .map_err(|_| TvAuthError::Invalid)?;
        super::device_management::DeviceRegistry::new(
            self.tv_pool()?,
            &tx,
            &service,
        )
        .replace_matching(
            owner,
            // An approved TV can keep its keyed record across User-Agent updates.
            old.as_ref()
                .map(DeviceSession::device_fingerprint)
                .unwrap_or(&fingerprint),
            &d.device_name,
            &metadata,
        )
        .await?;
        let device_id = if let Some(old) = old {
            old.id()
        } else {
            let trust = DeviceTrustService::new(
                service.user_repo.clone(),
                service.session_repo.clone(),
                service.event_repo.clone().ok_or(TvAuthError::Unavailable)?,
                service.session_store.clone(),
                service.refresh_repo.clone(),
            );
            trust
                .register_device_with_metadata(
                    owner,
                    fingerprint,
                    d.device_name,
                    metadata,
                    Some(context),
                )
                .await
                .map_err(|_| TvAuthError::Forbidden)?
                .id()
        };
        let (bundle, device) = service
            .issue_full_device_session_inner(owner, device_id, trust_duration)
            .await?;
        r.state = "issued".into();
        r.revision += 1;
        r.redeem_id = Some(a.action_id);
        r.redeem_digest = Some(digest);
        r.issued_session_id = Some(bundle.session_record_id);
        r.issued_device_id = Some(device.id());
        r.issued_family_id = Some(bundle.refresh_token.family_id());
        r.recovery_until = Some(now + Duration::minutes(15));
        repo.save(&r).await?;
        commit(tx).await?;
        Ok(TvRedemption::Delivered {
            status: status(&r)?,
            bundle,
            device,
        })
    }
    pub async fn tv_cancel(
        &self,
        ip: IpAddr,
        id: Uuid,
        a: TvAction,
    ) -> Result<TvStatus> {
        self.tv_charge(ip, vec![]).await?;
        let owner = self.tv_owner(id).await?;
        let (repo, tx) = if let Some(o) = owner {
            let (_, t) = self.begin_user_transaction(o).await?;
            (TvRepository(AuthConnection::Transaction(t.clone())), t)
        } else {
            self.tv_transaction().await?
        };
        let now = repo.now().await?;
        let mut r = repo.get(id).await?.ok_or(TvAuthError::NotFound)?;
        let digest = self.tv_action_check(&r, id, &a, "cancel")?;
        if r.owner_id != owner {
            return Err(TvAuthError::Conflict);
        }
        if r.terminal_id == Some(a.action_id) {
            if r.terminal_digest.as_deref() != Some(&digest) {
                return Err(TvAuthError::Conflict);
            }
            return status(&r);
        }
        id_valid(a.action_id, now)?;
        if !matches!(r.state.as_str(), "pending" | "approved")
            || r.expires_at <= now
            || tv_decimal(&a.expected_revision)? != r.revision as u64
        {
            return Err(TvAuthError::Conflict);
        }
        r.state = "cancelled".into();
        r.revision += 1;
        r.terminal_id = Some(a.action_id);
        r.terminal_digest = Some(digest);
        repo.save(&r).await?;
        commit(tx).await?;
        status(&r)
    }
    pub async fn tv_abandon(
        &self,
        ip: IpAddr,
        id: Uuid,
        a: TvAction,
    ) -> Result<TvStatus> {
        self.tv_charge(ip, vec![]).await?;
        let owner = self.tv_owner(id).await?.ok_or(TvAuthError::Conflict)?;
        let (service, tx) = self.begin_user_transaction(owner).await?;
        let repo = TvRepository(AuthConnection::Transaction(tx.clone()));
        let now = repo.now().await?;
        let mut r = repo.get(id).await?.ok_or(TvAuthError::NotFound)?;
        let digest = self.tv_action_check(&r, id, &a, "abandon")?;
        if r.terminal_id == Some(a.action_id) {
            if r.terminal_digest.as_deref() != Some(&digest) {
                return Err(TvAuthError::Conflict);
            }
            return status(&r);
        }
        id_valid(a.action_id, now)?;
        if r.state != "issued"
            || a.original_redeem_id != r.redeem_id
            || r.recovery_until.is_none_or(|t| t <= now)
            || tv_decimal(&a.expected_revision)? != r.revision as u64
        {
            return Err(TvAuthError::Conflict);
        }
        let family = r.issued_family_id.ok_or(TvAuthError::Unavailable)?;
        let reason = RevocationReason::TvDeliveryAbandoned;
        let mut sessions = service
            .refresh_repo
            .session_ids_for_family(owner, family)
            .await?;
        sessions.push(r.issued_session_id.ok_or(TvAuthError::Unavailable)?);
        sessions.sort();
        sessions.dedup();
        for session in sessions {
            service.session_store.revoke_by_id(session, reason).await?;
        }
        service.refresh_repo.revoke_family(family, reason).await?;
        let active = service
            .session_store
            .list_by_user(owner)
            .await?
            .iter()
            .any(|s| {
                s.device_session_id == r.issued_device_id
                    && s.scope == SessionScope::Full
                    && !s.revoked
                    && s.expires_at > now
            });
        r.state = "abandoned".into();
        r.revision += 1;
        r.terminal_id = Some(a.action_id);
        r.terminal_digest = Some(digest);
        repo.save(&r).await?;
        let mut transaction =
            tx.lock().await.take().ok_or(TvAuthError::Unavailable)?;
        if !active {
            crate::database::repositories::channels::PostgresChannelRepository::new(self.tv_pool()?.clone()).release_device_in_transaction(transaction.transaction_mut(),owner,device(&r)?.device_id).await.map_err(anyhow::Error::from)?;
        }
        transaction.commit().await?;
        status(&r)
    }
}
