//! Enrollment persistence shares the account authentication transaction.
use super::connection::AuthConnection;
use chrono::{DateTime, Utc};
use uuid::Uuid;

pub(crate) struct EnrollmentRow {
    pub id: Uuid,
    pub server_id: Uuid,
    pub user_id: Uuid,
    pub session_id: Uuid,
    pub device_id: Uuid,
    pub public_key: String,
    pub purpose: String,
    pub nonce: Vec<u8>,
    pub pin_version: Option<DateTime<Utc>>,
    pub pin_salt: Vec<u8>,
    pub state: String,
    pub expires_at: DateTime<Utc>,
    pub retained_until: DateTime<Utc>,
}
pub(crate) struct EnrollmentRepository(pub AuthConnection);
impl EnrollmentRepository {
    pub async fn lock_identity(
        &self,
        user: Uuid,
        session: Uuid,
    ) -> anyhow::Result<()> {
        sqlx::query!(
            "SELECT user_id FROM user_credentials WHERE user_id=$1 FOR UPDATE",
            user
        )
        .fetch_optional(&mut *self.0.acquire().await?)
        .await?;
        sqlx::query!("SELECT id FROM auth_sessions WHERE id=$1 AND user_id=$2 FOR UPDATE",session,user)
            .fetch_optional(&mut *self.0.acquire().await?).await?;
        sqlx::query!("SELECT d.id FROM auth_device_sessions d JOIN auth_sessions s ON s.device_session_id=d.id WHERE s.id=$1 AND s.user_id=$2 FOR UPDATE OF d",session,user)
            .fetch_optional(&mut *self.0.acquire().await?).await?;
        Ok(())
    }
    pub async fn server_id(&self) -> anyhow::Result<Uuid> {
        Ok(sqlx::query_scalar!(
            "SELECT server_id FROM content_access_server WHERE singleton=true"
        )
        .fetch_one(&mut *self.0.acquire().await?)
        .await?)
    }
    pub async fn get(&self, id: Uuid) -> anyhow::Result<Option<EnrollmentRow>> {
        Ok(sqlx::query_as!(EnrollmentRow, "SELECT id,server_id,user_id,session_id,device_id,public_key,purpose,nonce,pin_version,pin_salt,state,expires_at,retained_until FROM auth_device_enrollments WHERE id=$1 FOR UPDATE",id)
            .fetch_optional(&mut *self.0.acquire().await?).await?)
    }
    pub async fn insert(&self, r: &EnrollmentRow) -> anyhow::Result<()> {
        sqlx::query!("INSERT INTO auth_device_enrollments(id,server_id,user_id,session_id,device_id,public_key,purpose,nonce,pin_version,pin_salt,state,expires_at,retained_until) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)",r.id,r.server_id,r.user_id,r.session_id,r.device_id,r.public_key,r.purpose,r.nonce,r.pin_version,r.pin_salt,r.state,r.expires_at,r.retained_until)
            .execute(&mut *self.0.acquire().await?).await?;
        Ok(())
    }
    pub async fn finish(&self, id: Uuid, state: &str) -> anyhow::Result<()> {
        sqlx::query!(
            "UPDATE auth_device_enrollments SET state=$2 WHERE id=$1",
            id,
            state
        )
        .execute(&mut *self.0.acquire().await?)
        .await?;
        Ok(())
    }
    pub async fn available(
        &self,
        user: Uuid,
        now: DateTime<Utc>,
    ) -> anyhow::Result<bool> {
        sqlx::query!("DELETE FROM auth_device_enrollments WHERE user_id=$1 AND retained_until <= $2",user,now)
            .execute(&mut *self.0.acquire().await?).await?;
        let count=sqlx::query_scalar!("SELECT count(*) FROM auth_device_enrollments WHERE user_id=$1 AND expires_at > $2",user,now)
            .fetch_one(&mut *self.0.acquire().await?).await?.unwrap_or(0);
        Ok(count < 32)
    }
}
