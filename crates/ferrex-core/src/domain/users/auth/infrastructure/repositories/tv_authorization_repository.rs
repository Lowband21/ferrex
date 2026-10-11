//! Persistence used only within the existing auth transaction for owner mutations.
use super::connection::AuthConnection;
use anyhow::Result;
use chrono::{DateTime, Utc};
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct TvRow {
    pub id: Uuid,
    pub create_id: Uuid,
    pub server_id: Uuid,
    pub device: serde_json::Value,
    pub fingerprint: String,
    pub request_digest: String,
    pub poll_hash: String,
    pub code_nonce: Vec<u8>,
    pub code_hash: String,
    pub state: String,
    pub revision: i64,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub retained_until: DateTime<Utc>,
    pub owner_id: Option<Uuid>,
    pub approver_session_id: Option<Uuid>,
    pub approver_expires_at: Option<DateTime<Utc>>,
    pub decision_id: Option<Uuid>,
    pub decision_digest: Option<String>,
    pub redeem_id: Option<Uuid>,
    pub redeem_digest: Option<String>,
    pub issued_session_id: Option<Uuid>,
    pub issued_device_id: Option<Uuid>,
    pub issued_family_id: Option<Uuid>,
    pub recovery_until: Option<DateTime<Utc>>,
    pub terminal_id: Option<Uuid>,
    pub terminal_digest: Option<String>,
    pub next_poll_at: DateTime<Utc>,
}
pub(crate) struct TvRepository(pub AuthConnection);
impl TvRepository {
    pub async fn now(&self) -> Result<DateTime<Utc>> {
        Ok(sqlx::query_scalar!(r#"SELECT clock_timestamp() AS "now!""#)
            .fetch_one(&mut *self.0.acquire().await?)
            .await?)
    }
    pub async fn server_id(&self) -> Result<Uuid> {
        Ok(sqlx::query_scalar!(
            "SELECT server_id FROM content_access_server WHERE singleton = true"
        )
        .fetch_one(&mut *self.0.acquire().await?)
        .await?)
    }
    pub async fn capacity_lock(&self) -> Result<()> {
        sqlx::query!("SELECT singleton FROM tv_authorization_capacity WHERE singleton=true FOR UPDATE").fetch_one(&mut *self.0.acquire().await?).await?;
        Ok(())
    }
    pub async fn cleanup(&self, now: DateTime<Utc>) -> Result<()> {
        sqlx::query!("DELETE FROM tv_authorization_requests WHERE id IN (SELECT id FROM tv_authorization_requests WHERE retained_until <= $1 ORDER BY retained_until LIMIT 128 FOR UPDATE SKIP LOCKED)",now).execute(&mut *self.0.acquire().await?).await?;
        sqlx::query!("DELETE FROM tv_authorization_limits WHERE key IN (SELECT key FROM tv_authorization_limits WHERE expires_at <= $1 LIMIT 128)",now).execute(&mut *self.0.acquire().await?).await?;
        Ok(())
    }
    // Caller holds the short independent capacity transaction. Counters commit even
    // when proof/business validation subsequently rejects the request.
    pub async fn charge(
        &self,
        key: &str,
        limit: i64,
        until: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let count = sqlx::query_scalar!(
            r#"SELECT count(*) AS "count!" FROM tv_authorization_limits"#
        )
        .fetch_one(&mut *self.0.acquire().await?)
        .await?;
        let hits = sqlx::query_scalar!(
            "SELECT hits FROM tv_authorization_limits WHERE key=$1",
            key
        )
        .fetch_optional(&mut *self.0.acquire().await?)
        .await?;
        if hits.is_none() && count >= 16384 {
            return Ok(false);
        }
        let hits=sqlx::query_scalar!("INSERT INTO tv_authorization_limits(key,hits,expires_at) VALUES($1,1,$2) ON CONFLICT(key) DO UPDATE SET hits=CASE WHEN tv_authorization_limits.expires_at <= $3 THEN 1 ELSE tv_authorization_limits.hits+1 END, expires_at=CASE WHEN tv_authorization_limits.expires_at <= $3 THEN $2 ELSE tv_authorization_limits.expires_at END RETURNING hits",key,until,now).fetch_one(&mut *self.0.acquire().await?).await?;
        Ok(hits <= limit)
    }
    pub async fn has_capacity(
        &self,
        key: &str,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let r=sqlx::query!(r#"SELECT count(*) AS "total!", count(*) FILTER(WHERE state IN ('pending','approved') AND expires_at>$2) AS "active!", count(*) FILTER(WHERE state IN ('pending','approved') AND expires_at>$2 AND device->>'public_key'=$1) AS "per_key!" FROM tv_authorization_requests"#,key,now).fetch_one(&mut *self.0.acquire().await?).await?;
        Ok(r.total < 16384 && r.active < 1024 && r.per_key < 2)
    }
    pub async fn get(&self, id: Uuid) -> Result<Option<TvRow>> {
        Ok(sqlx::query_as!(TvRow,"SELECT id, create_id, server_id, device, fingerprint, request_digest, poll_hash, code_nonce, code_hash, state, revision, created_at, expires_at, retained_until, owner_id, approver_session_id, approver_expires_at, decision_id, decision_digest, redeem_id, redeem_digest, issued_session_id, issued_device_id, issued_family_id, recovery_until, terminal_id, terminal_digest, next_poll_at FROM tv_authorization_requests WHERE id=$1 FOR UPDATE",id).fetch_optional(&mut *self.0.acquire().await?).await?)
    }
    pub async fn by_create(&self, id: Uuid) -> Result<Option<TvRow>> {
        Ok(sqlx::query_as!(TvRow,"SELECT id, create_id, server_id, device, fingerprint, request_digest, poll_hash, code_nonce, code_hash, state, revision, created_at, expires_at, retained_until, owner_id, approver_session_id, approver_expires_at, decision_id, decision_digest, redeem_id, redeem_digest, issued_session_id, issued_device_id, issued_family_id, recovery_until, terminal_id, terminal_digest, next_poll_at FROM tv_authorization_requests WHERE create_id=$1 FOR UPDATE",id).fetch_optional(&mut *self.0.acquire().await?).await?)
    }
    pub async fn by_code(&self, id: &str) -> Result<Option<TvRow>> {
        Ok(sqlx::query_as!(TvRow,"SELECT id, create_id, server_id, device, fingerprint, request_digest, poll_hash, code_nonce, code_hash, state, revision, created_at, expires_at, retained_until, owner_id, approver_session_id, approver_expires_at, decision_id, decision_digest, redeem_id, redeem_digest, issued_session_id, issued_device_id, issued_family_id, recovery_until, terminal_id, terminal_digest, next_poll_at FROM tv_authorization_requests WHERE code_hash=$1 FOR UPDATE",id).fetch_optional(&mut *self.0.acquire().await?).await?)
    }
    pub async fn insert(&self, r: &TvRow) -> Result<()> {
        sqlx::query!("INSERT INTO tv_authorization_requests(id, create_id, server_id, device, fingerprint, request_digest, poll_hash, code_nonce, code_hash, state, revision, created_at, expires_at, retained_until, owner_id, approver_session_id, approver_expires_at, decision_id, decision_digest, redeem_id, redeem_digest, issued_session_id, issued_device_id, issued_family_id, recovery_until, terminal_id, terminal_digest, next_poll_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,$25,$26,$27,$28)",r.id,r.create_id,r.server_id,r.device,r.fingerprint,r.request_digest,r.poll_hash,r.code_nonce,r.code_hash,r.state,r.revision,r.created_at,r.expires_at,r.retained_until,r.owner_id,r.approver_session_id,r.approver_expires_at,r.decision_id,r.decision_digest,r.redeem_id,r.redeem_digest,r.issued_session_id,r.issued_device_id,r.issued_family_id,r.recovery_until,r.terminal_id,r.terminal_digest,r.next_poll_at).execute(&mut *self.0.acquire().await?).await?;
        Ok(())
    }
    pub async fn save(&self, r: &TvRow) -> Result<()> {
        sqlx::query!("UPDATE tv_authorization_requests SET state=$2,revision=$3,created_at=$4,expires_at=$5,retained_until=$6,owner_id=$7,approver_session_id=$8,approver_expires_at=$9,decision_id=$10,decision_digest=$11,redeem_id=$12,redeem_digest=$13,issued_session_id=$14,issued_device_id=$15,issued_family_id=$16,recovery_until=$17,terminal_id=$18,terminal_digest=$19,next_poll_at=$20 WHERE id=$1",r.id,r.state,r.revision,r.created_at,r.expires_at,r.retained_until,r.owner_id,r.approver_session_id,r.approver_expires_at,r.decision_id,r.decision_digest,r.redeem_id,r.redeem_digest,r.issued_session_id,r.issued_device_id,r.issued_family_id,r.recovery_until,r.terminal_id,r.terminal_digest,r.next_poll_at).execute(&mut *self.0.acquire().await?).await?;
        Ok(())
    }
    pub async fn review(
        &self,
        hash: &str,
        r: &TvRow,
        owner: Uuid,
        session: Uuid,
        expires: DateTime<Utc>,
    ) -> Result<bool> {
        // At most sixteen handles per request, therefore at most 262144 retained handles.
        sqlx::query!("DELETE FROM tv_authorization_reviews WHERE request_id=$1 AND expires_at <= $2",r.id,self.now().await?).execute(&mut *self.0.acquire().await?).await?;
        let count=sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM tv_authorization_reviews WHERE request_id=$1"#,r.id).fetch_one(&mut *self.0.acquire().await?).await?;
        if count >= 16 {
            return Ok(false);
        }
        sqlx::query!("INSERT INTO tv_authorization_reviews(handle_hash,request_id,owner_id,session_id,revision,expires_at) VALUES($1,$2,$3,$4,$5,$6)",hash,r.id,owner,session,r.revision,expires).execute(&mut *self.0.acquire().await?).await?;
        Ok(true)
    }
    pub async fn reviewed(
        &self,
        hash: &str,
        r: &TvRow,
        owner: Uuid,
        session: Uuid,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM tv_authorization_reviews WHERE handle_hash=$1 AND request_id=$2 AND owner_id=$3 AND session_id=$4 AND revision=$5 AND expires_at>$6) AS "valid!""#,hash,r.id,owner,session,r.revision,now).fetch_one(&mut *self.0.acquire().await?).await?)
    }
}
