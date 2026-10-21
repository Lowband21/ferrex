//! Durable C1 presence. Account-row serialization protects caps/CAS/receipts;
//! auth and device share locks hold authorization through the commit boundary.
use chrono::{DateTime, Duration, Utc};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{api::types::companion::*, domain::companion::*};

type Tx<'a> = Transaction<'a, Postgres>;
type Result<T> = std::result::Result<T, CompanionError>;

#[derive(Debug, thiserror::Error)]
pub enum CompanionError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("session_unavailable")]
    Unauthorized,
    #[error("device_registration_required_or_ineligible")]
    Ineligible,
    #[error("not_found")]
    NotFound,
    #[error("{0}")]
    Conflict(&'static str),
    #[error("{code}")]
    PlaybackBlocked {
        code: &'static str,
        blocker: crate::api::types::companion::connected::PlaybackBlocker,
    },
    #[error("capacity_exceeded")]
    Capacity,
    #[error("companion_storage_unavailable")]
    Storage(#[from] sqlx::Error),
    #[error("channel_storage_unavailable")]
    Channel(#[from] crate::error::MediaError),
    #[error("companion_storage_invalid")]
    Encoding(#[from] serde_json::Error),
}

struct Authority {
    device: Uuid,
    client: Uuid,
    name: String,
    expires: DateTime<Utc>,
}
struct ReceiverRow {
    incarnation: Uuid,
    device_session_id: Uuid,
    auth_session_id: Uuid,
    client_device_id: Uuid,
    device_name: String,
    platform: String,
    sequence: i64,
    expires_at: DateTime<Utc>,
    withdrawn: bool,
    is_current: bool,
}
struct GrantRow {
    id: Uuid,
    controller_session_id: Uuid,
    controller_device_session_id: Uuid,
    controller_client_device_id: Uuid,
    target_incarnation: Uuid,
    revision: i64,
    expires_at: DateTime<Utc>,
    revoked: bool,
    scope: String,
}

#[derive(Debug, Clone)]
pub struct PostgresCompanionRepository {
    pool: PgPool,
    // Deliberately empty in new(). Integration enables only composed receivers.
    connected_controls:
        Vec<crate::api::types::companion::connected::ActionKind>,
    connected_queue_enabled: bool,
    connected_idle_starts: bool,
    connected_ordinary_replacements: bool,
    connected_channel_starts: bool,
    connected_channel_replacements: bool,
    connected_next_episode: bool,
    connected_channel_controls: bool,
    connected_transfers_enabled: bool,
    connected_channel_next: bool,
}

impl PostgresCompanionRepository {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            connected_controls: vec![],
            connected_queue_enabled: false,
            connected_idle_starts: false,
            connected_ordinary_replacements: false,
            connected_channel_starts: false,
            connected_channel_replacements: false,
            connected_next_episode: false,
            connected_channel_controls: false,
            connected_transfers_enabled: false,
            connected_channel_next: false,
        }
    }

    async fn now(tx: &mut Tx<'_>) -> Result<DateTime<Utc>> {
        Ok(sqlx::query_scalar!("SELECT clock_timestamp() AS \"now!\"")
            .fetch_one(&mut **tx)
            .await?)
    }

    async fn begin(&self, actor: CompanionActor) -> Result<Tx<'_>> {
        Self::begin_on(self.pool.begin().await?, actor).await
    }

    async fn begin_on(mut tx: Tx<'_>, actor: CompanionActor) -> Result<Tx<'_>> {
        // All companion operations take this lock first, including reads. It
        // also conflicts with account disable/delete, before endpoint locks.
        let user = sqlx::query!("SELECT is_active, COALESCE(is_locked,false) AS \"is_locked!\", locked_until FROM users WHERE id=$1 FOR UPDATE", actor.owner_id)
            .fetch_optional(&mut *tx).await?.ok_or(CompanionError::Unauthorized)?;
        let now = Self::now(&mut tx).await?;
        if !user.is_active
            || user.is_locked
            || user.locked_until.is_some_and(|t| t > now)
        {
            return Err(CompanionError::Unauthorized);
        }
        Self::authority(&mut tx, actor.owner_id, actor.auth_session_id).await?;
        Ok(tx)
    }

    async fn finish(mut tx: Tx<'_>, actor: CompanionActor) -> Result<()> {
        Self::authority(&mut tx, actor.owner_id, actor.auth_session_id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn authority(
        tx: &mut Tx<'_>,
        owner: Uuid,
        session: Uuid,
    ) -> Result<Authority> {
        let row = sqlx::query!(r#"SELECT s.expires_at, s.revoked, s.revoked_at,
            s.scope, d.id AS device, d.metadata, d.device_name,
            d.status::text AS "status!", d.revoked_at AS device_revoked,
            d.trusted_until, d.last_activity, d.locked_until
            FROM auth_sessions s JOIN auth_device_sessions d ON d.id=s.device_session_id AND d.user_id=s.user_id
            WHERE s.id=$1 AND s.user_id=$2 FOR SHARE OF s,d"#, session, owner)
            .fetch_optional(&mut **tx).await?.ok_or(CompanionError::Ineligible)?;
        let now = Self::now(tx).await?;
        if row.revoked || row.revoked_at.is_some() || row.expires_at <= now {
            return Err(CompanionError::Unauthorized);
        }
        if row.scope != "full"
            || !matches!(row.status.as_str(), "pending" | "trusted")
            || row.device_revoked.is_some()
            || row.locked_until.is_some_and(|t| t > now)
        {
            return Err(CompanionError::Ineligible);
        }
        // Remembered-device trust authorizes a later login, not the current
        // full session. Password logins without "remember device" remain
        // pending, and trust expiry must not shorten their session authority.
        let client = row
            .metadata
            .get("device_id")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
            .filter(|id| !id.is_nil())
            .ok_or(CompanionError::Ineligible)?;
        Ok(Authority {
            device: row.device,
            client,
            name: row.device_name.chars().take(128).collect(),
            expires: row.expires_at,
        })
    }

    pub async fn capabilities(
        &self,
        actor: CompanionActor,
    ) -> Result<CompanionCapabilities> {
        let mut tx = self.begin(actor).await?;
        let server_time = Self::now(&mut tx).await?;
        Self::finish(tx, actor).await?;
        Ok(CompanionCapabilities {
            version: PROTOCOL_VERSION,
            live_control_version: Some(live::VERSION),
            target_presence: true,
            selection_grants: true,
            command_actions: vec![],
            transfer: false,
            tv_code_login: false,
            heartbeat_seconds: HEARTBEAT_SECONDS,
            presence_seconds: PRESENCE_SECONDS,
            grant_seconds: GRANT_SECONDS,
            max_receivers: MAX_RECEIVERS,
            max_grants: MAX_GRANTS,
            request_window_seconds: REQUEST_SECONDS,
            max_receipts: MAX_RECEIPTS,
            server_time,
        })
    }

    async fn receiver(
        tx: &mut Tx<'_>,
        owner: Uuid,
        id: Uuid,
    ) -> Result<ReceiverRow> {
        Ok(sqlx::query_as!(ReceiverRow, "SELECT incarnation,device_session_id,auth_session_id,client_device_id,device_name,platform,sequence,expires_at,withdrawn,is_current FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2",owner,id)
            .fetch_optional(&mut **tx).await?.ok_or(CompanionError::NotFound)?)
    }
    async fn grant(tx: &mut Tx<'_>, owner: Uuid, id: Uuid) -> Result<GrantRow> {
        Ok(sqlx::query_as!(GrantRow, "SELECT id,controller_session_id,controller_device_session_id,controller_client_device_id,target_incarnation,revision,expires_at,revoked,scope FROM companion_grants WHERE owner_id=$1 AND id=$2",owner,id)
            .fetch_optional(&mut **tx).await?.ok_or(CompanionError::NotFound)?)
    }
    async fn presence(
        tx: &mut Tx<'_>,
        owner: Uuid,
        row: &ReceiverRow,
    ) -> Result<ReceiverPresence> {
        let now = Self::now(tx).await?;
        let state = if row.withdrawn || !row.is_current {
            PresenceState::Withdrawn
        } else if row.expires_at <= now {
            PresenceState::Stale
        } else {
            match Self::authority(tx, owner, row.auth_session_id).await {
                Ok(a)
                    if a.device == row.device_session_id
                        && a.client == row.client_device_id =>
                {
                    PresenceState::Fresh
                }
                Ok(_)
                | Err(
                    CompanionError::Unauthorized | CompanionError::Ineligible,
                ) => PresenceState::Revoked,
                Err(e) => return Err(e),
            }
        };
        Ok(ReceiverPresence {
            incarnation: row.incarnation,
            device_session_id: row.device_session_id,
            client_device_id: row.client_device_id,
            device_name: row.device_name.clone(),
            platform: serde_json::from_value(Value::String(
                row.platform.clone(),
            ))?,
            sequence: row.sequence,
            expires_at: row.expires_at,
            state,
        })
    }
    async fn selection(
        tx: &mut Tx<'_>,
        owner: Uuid,
        row: &GrantRow,
    ) -> Result<SelectionGrant> {
        let controller =
            Self::authority(tx, owner, row.controller_session_id).await?;
        if controller.device != row.controller_device_session_id
            || controller.client != row.controller_client_device_id
        {
            return Err(CompanionError::Ineligible);
        }
        let target_row =
            Self::receiver(tx, owner, row.target_incarnation).await?;
        let target = Self::presence(tx, owner, &target_row).await?;
        let now = Self::now(tx).await?;
        let state = if row.revoked {
            SelectionState::Revoked
        } else if row.expires_at <= now {
            SelectionState::Expired
        } else if target.state != PresenceState::Fresh {
            SelectionState::TargetUnavailable
        } else {
            SelectionState::Active
        };
        let allowed_actions = if state == SelectionState::Active {
            if row.scope == "pause" {
                vec!["read_target".to_string(), "pause".to_string()]
            } else {
                vec!["read_target".to_string()]
            }
        } else {
            vec![]
        };
        Ok(SelectionGrant {
            grant_id: row.id,
            revision: row.revision,
            target,
            allowed_actions,
            expires_at: row.expires_at,
            state,
        })
    }

    async fn receipt<T: DeserializeOwned>(
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        id: Uuid,
        issued: DateTime<Utc>,
        kind: &str,
        payload: &Value,
    ) -> Result<Option<T>> {
        let now = Self::now(tx).await?;
        let request_created = if id.get_version_num() == 7 {
            id.get_timestamp().and_then(|t| {
                let (secs, nanos) = t.to_unix();
                DateTime::from_timestamp(i64::try_from(secs).ok()?, nanos)
            })
        } else {
            None
        };
        if request_created.is_none_or(|t| {
            t > now + Duration::seconds(5)
                || t <= now - Duration::seconds(REQUEST_SECONDS)
        }) || issued > now
            || issued <= now - Duration::seconds(REQUEST_SECONDS)
        {
            return Err(CompanionError::Invalid("request_expired_or_invalid"));
        }
        let old = sqlx::query!("SELECT kind,payload,response FROM companion_receipts WHERE owner_id=$1 AND auth_session_id=$2 AND request_id=$3",actor.owner_id,actor.auth_session_id,id)
            .fetch_optional(&mut **tx).await?;
        if let Some(old) = old {
            if old.kind != kind || old.payload != *payload {
                return Err(CompanionError::Conflict("request_id_reused"));
            }
            return Ok(Some(serde_json::from_value(old.response)?));
        }
        // Only expired request windows can be cleaned. A cap prevents unbounded
        // creation between cleanups; live caps are serialized by the account lock.
        sqlx::query!("DELETE FROM companion_receipts WHERE (owner_id,auth_session_id,request_id) IN (SELECT owner_id,auth_session_id,request_id FROM companion_receipts WHERE owner_id=$1 AND retained_until < $2 LIMIT 128)",actor.owner_id,now).execute(&mut **tx).await?;
        sqlx::query("DELETE FROM companion_receivers WHERE incarnation IN (SELECT r.incarnation FROM companion_receivers r WHERE r.owner_id=$1 AND r.expires_at < $2 AND NOT (r.is_current AND EXISTS(SELECT 1 FROM companion_receiver_executors e WHERE e.owner_id=r.owner_id AND e.incarnation=r.incarnation)) AND NOT EXISTS(SELECT 1 FROM companion_connected_operations o WHERE o.owner_id=r.owner_id AND o.incarnation=r.incarnation AND (o.execution IN ('pending','authorized','unknown') OR o.retained_until>clock_timestamp())) AND NOT EXISTS(SELECT 1 FROM companion_playback_sessions s WHERE s.owner_id=r.owner_id AND s.owner_incarnation=r.incarnation AND s.updated_at>clock_timestamp()-interval '7 days') LIMIT 128)")
            .bind(actor.owner_id).bind(now-Duration::seconds(REQUEST_SECONDS*2)).execute(&mut **tx).await?;
        sqlx::query!("DELETE FROM companion_grants WHERE id IN (SELECT id FROM companion_grants WHERE owner_id=$1 AND expires_at < $2 LIMIT 128)",actor.owner_id,now-Duration::seconds(REQUEST_SECONDS*2)).execute(&mut **tx).await?;
        let count = sqlx::query_scalar!("SELECT count(*) AS \"count!\" FROM companion_receipts WHERE owner_id=$1",actor.owner_id).fetch_one(&mut **tx).await?;
        if count >= MAX_RECEIPTS {
            return Err(CompanionError::Capacity);
        }
        Ok(None)
    }
    async fn save_receipt<T: Serialize>(
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        id: Uuid,
        issued: DateTime<Utc>,
        kind: &str,
        payload: Value,
        response: &T,
    ) -> Result<()> {
        let response = serde_json::to_value(response)?;
        let until = issued + Duration::seconds(REQUEST_SECONDS * 2);
        sqlx::query!("INSERT INTO companion_receipts(owner_id,auth_session_id,request_id,kind,payload,response,retained_until) VALUES($1,$2,$3,$4,$5,$6,$7)",actor.owner_id,actor.auth_session_id,id,kind,payload,response,until).execute(&mut **tx).await?;
        Ok(())
    }

    pub async fn register(
        &self,
        actor: CompanionActor,
        request: RegisterReceiver,
    ) -> Result<ReceiverPresence> {
        if request.protocol_version != PROTOCOL_VERSION
            || !request.supported_actions.is_empty()
        {
            return Err(CompanionError::Invalid(
                "unsupported_receiver_protocol",
            ));
        }
        let mut tx = self.begin(actor).await?;
        let payload = serde_json::to_value(&request)?;
        if let Some(old) = Self::receipt::<ReceiverPresence>(
            &mut tx,
            actor,
            request.request_id,
            request.issued_at,
            "register",
            &payload,
        )
        .await?
        {
            let row = Self::receiver(&mut tx, actor.owner_id, old.incarnation)
                .await?;
            let current = Self::presence(&mut tx, actor.owner_id, &row).await?;
            Self::finish(tx, actor).await?;
            return Ok(current);
        }
        let a = Self::authority(&mut tx, actor.owner_id, actor.auth_session_id)
            .await?;
        let current = sqlx::query_scalar!("SELECT incarnation FROM companion_receivers WHERE owner_id=$1 AND device_session_id=$2 AND is_current",actor.owner_id,a.device).fetch_optional(&mut *tx).await?;
        if current != request.expected_incarnation {
            return Err(CompanionError::Conflict("incarnation_changed"));
        }
        let now = Self::now(&mut tx).await?;
        let count = sqlx::query_scalar!("SELECT count(*) AS \"count!\" FROM companion_receivers WHERE owner_id=$1 AND device_session_id<>$2 AND is_current AND NOT withdrawn AND expires_at>$3",actor.owner_id,a.device,now).fetch_one(&mut *tx).await?;
        if count >= MAX_RECEIVERS {
            return Err(CompanionError::Capacity);
        }
        sqlx::query!("UPDATE companion_receivers SET is_current=false WHERE owner_id=$1 AND device_session_id=$2 AND is_current",actor.owner_id,a.device).execute(&mut *tx).await?;
        let id = Uuid::now_v7();
        let expires =
            (now + Duration::seconds(PRESENCE_SECONDS)).min(a.expires);
        let platform = serde_json::to_value(&request.platform)?
            .as_str()
            .ok_or(CompanionError::Invalid("platform"))?
            .to_owned();
        sqlx::query!("INSERT INTO companion_receivers(incarnation,owner_id,device_session_id,auth_session_id,client_device_id,device_name,platform,expires_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8)",id,actor.owner_id,a.device,actor.auth_session_id,a.client,a.name,platform,expires).execute(&mut *tx).await?;
        let row = Self::receiver(&mut tx, actor.owner_id, id).await?;
        let result = Self::presence(&mut tx, actor.owner_id, &row).await?;
        Self::save_receipt(
            &mut tx,
            actor,
            request.request_id,
            request.issued_at,
            "register",
            payload,
            &result,
        )
        .await?;
        Self::finish(tx, actor).await?;
        Ok(result)
    }

    /// Recover only this authenticated device's CAS input after process/login
    /// loss. This does not renew, rebind or replace the prior receiver.
    pub async fn current_receiver(
        &self,
        actor: CompanionActor,
    ) -> Result<Option<ReceiverPresence>> {
        let mut tx = self.begin(actor).await?;
        let own =
            Self::authority(&mut tx, actor.owner_id, actor.auth_session_id)
                .await?;
        let id = sqlx::query_scalar!("SELECT incarnation FROM companion_receivers WHERE owner_id=$1 AND device_session_id=$2 AND is_current",actor.owner_id,own.device)
            .fetch_optional(&mut *tx).await?;
        let result = if let Some(id) = id {
            let row = Self::receiver(&mut tx, actor.owner_id, id).await?;
            Some(Self::presence(&mut tx, actor.owner_id, &row).await?)
        } else {
            None
        };
        Self::finish(tx, actor).await?;
        Ok(result)
    }

    /// Original registration receipt is historical, never a renewed lease.
    pub async fn registration(
        &self,
        actor: CompanionActor,
        request_id: Uuid,
    ) -> Result<ReceiverPresence> {
        let mut tx = self.begin(actor).await?;
        let value = sqlx::query_scalar!("SELECT response FROM companion_receipts WHERE owner_id=$1 AND auth_session_id=$2 AND request_id=$3 AND kind='register'",actor.owner_id,actor.auth_session_id,request_id).fetch_optional(&mut *tx).await?.ok_or(CompanionError::NotFound)?;
        let old: ReceiverPresence = serde_json::from_value(value)?;
        let row =
            Self::receiver(&mut tx, actor.owner_id, old.incarnation).await?;
        let result = Self::presence(&mut tx, actor.owner_id, &row).await?;
        Self::finish(tx, actor).await?;
        Ok(result)
    }

    pub async fn heartbeat(
        &self,
        actor: CompanionActor,
        id: Uuid,
        sequence: i64,
    ) -> Result<ReceiverPresence> {
        if sequence < 1 {
            return Err(CompanionError::Invalid("invalid_sequence"));
        }
        let mut tx = self.begin(actor).await?;
        let mut row = Self::receiver(&mut tx, actor.owner_id, id).await?;
        if row.auth_session_id != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        if Self::presence(&mut tx, actor.owner_id, &row).await?.state
            != PresenceState::Fresh
        {
            return Err(CompanionError::Conflict("receiver_unavailable"));
        }
        if sequence < row.sequence {
            return Err(CompanionError::Conflict("stale_sequence"));
        }
        if sequence > row.sequence {
            let a =
                Self::authority(&mut tx, actor.owner_id, actor.auth_session_id)
                    .await?;
            let expires = (Self::now(&mut tx).await?
                + Duration::seconds(PRESENCE_SECONDS))
            .min(a.expires);
            sqlx::query!("UPDATE companion_receivers SET sequence=$2,expires_at=$3 WHERE incarnation=$1",id,sequence,expires).execute(&mut *tx).await?;
            row.sequence = sequence;
            row.expires_at = expires;
        }
        let result = Self::presence(&mut tx, actor.owner_id, &row).await?;
        Self::finish(tx, actor).await?;
        Ok(result)
    }

    pub async fn withdraw(
        &self,
        actor: CompanionActor,
        id: Uuid,
    ) -> Result<()> {
        let mut tx = self.begin(actor).await?;
        let row = Self::receiver(&mut tx, actor.owner_id, id).await?;
        if row.auth_session_id != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        sqlx::query!("UPDATE companion_receivers SET withdrawn=true WHERE incarnation=$1",id).execute(&mut *tx).await?;
        Self::finish(tx, actor).await?;
        Ok(())
    }

    pub async fn targets(
        &self,
        actor: CompanionActor,
    ) -> Result<Vec<ReceiverPresence>> {
        let mut tx = self.begin(actor).await?;
        let now = Self::now(&mut tx).await?;
        let ids = sqlx::query_scalar!("SELECT incarnation FROM companion_receivers WHERE owner_id=$1 AND is_current AND NOT withdrawn AND expires_at>$2 ORDER BY incarnation LIMIT 16",actor.owner_id,now).fetch_all(&mut *tx).await?;
        let mut result = Vec::new();
        for id in ids {
            let row = Self::receiver(&mut tx, actor.owner_id, id).await?;
            let target = Self::presence(&mut tx, actor.owner_id, &row).await?;
            if target.state == PresenceState::Fresh {
                result.push(target);
            }
        }
        Self::finish(tx, actor).await?;
        Ok(result)
    }

    pub async fn select(
        &self,
        actor: CompanionActor,
        request: SelectTarget,
    ) -> Result<SelectionGrant> {
        let mut tx = self.begin(actor).await?;
        let payload = serde_json::to_value(&request)?;
        if let Some(old) = Self::receipt::<SelectionGrant>(
            &mut tx,
            actor,
            request.request_id,
            request.issued_at,
            "select",
            &payload,
        )
        .await?
        {
            let row =
                Self::grant(&mut tx, actor.owner_id, old.grant_id).await?;
            let current =
                Self::selection(&mut tx, actor.owner_id, &row).await?;
            Self::finish(tx, actor).await?;
            return Ok(current);
        }
        let target = Self::receiver(
            &mut tx,
            actor.owner_id,
            request.expected_incarnation,
        )
        .await?;
        if target.device_session_id != request.target_device_session_id {
            return Err(CompanionError::NotFound);
        }
        if Self::presence(&mut tx, actor.owner_id, &target)
            .await?
            .state
            != PresenceState::Fresh
        {
            return Err(CompanionError::Conflict("receiver_unavailable"));
        }
        let controller =
            Self::authority(&mut tx, actor.owner_id, actor.auth_session_id)
                .await?;
        let receiver =
            Self::authority(&mut tx, actor.owner_id, target.auth_session_id)
                .await?;
        let now = Self::now(&mut tx).await?;
        let count = sqlx::query_scalar!("SELECT count(*) AS \"count!\" FROM companion_grants WHERE owner_id=$1 AND NOT revoked AND expires_at>$2",actor.owner_id,now).fetch_one(&mut *tx).await?;
        if count >= MAX_GRANTS {
            return Err(CompanionError::Capacity);
        }
        let id = Uuid::now_v7();
        let expires = (now + Duration::seconds(GRANT_SECONDS))
            .min(controller.expires)
            .min(receiver.expires);
        sqlx::query!("INSERT INTO companion_grants(id,owner_id,controller_session_id,controller_device_session_id,controller_client_device_id,target_incarnation,expires_at) VALUES($1,$2,$3,$4,$5,$6,$7)",id,actor.owner_id,actor.auth_session_id,controller.device,controller.client,target.incarnation,expires).execute(&mut *tx).await?;
        let row = Self::grant(&mut tx, actor.owner_id, id).await?;
        let result = Self::selection(&mut tx, actor.owner_id, &row).await?;
        Self::save_receipt(
            &mut tx,
            actor,
            request.request_id,
            request.issued_at,
            "select",
            payload,
            &result,
        )
        .await?;
        Self::finish(tx, actor).await?;
        Ok(result)
    }

    pub async fn read_grant(
        &self,
        actor: CompanionActor,
        id: Uuid,
    ) -> Result<SelectionGrant> {
        let mut tx = self.begin(actor).await?;
        let row = Self::grant(&mut tx, actor.owner_id, id).await?;
        if row.controller_session_id != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        let result = Self::selection(&mut tx, actor.owner_id, &row).await?;
        Self::finish(tx, actor).await?;
        Ok(result)
    }

    pub async fn renew(
        &self,
        actor: CompanionActor,
        id: Uuid,
        request: RenewSelection,
    ) -> Result<SelectionGrant> {
        let mut tx = self.begin(actor).await?;
        let payload = serde_json::json!({"grant_id": id, "request": request});
        if let Some(old) = Self::receipt::<SelectionGrant>(
            &mut tx,
            actor,
            request.request_id,
            request.issued_at,
            "renew",
            &payload,
        )
        .await?
        {
            let row =
                Self::grant(&mut tx, actor.owner_id, old.grant_id).await?;
            let current =
                Self::selection(&mut tx, actor.owner_id, &row).await?;
            Self::finish(tx, actor).await?;
            return Ok(current);
        }
        let row = Self::grant(&mut tx, actor.owner_id, id).await?;
        if row.controller_session_id != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        if row.revision != request.expected_revision
            || Self::selection(&mut tx, actor.owner_id, &row).await?.state
                != SelectionState::Active
        {
            return Err(CompanionError::Conflict(
                "selection_changed_or_unavailable",
            ));
        }
        let target =
            Self::receiver(&mut tx, actor.owner_id, row.target_incarnation)
                .await?;
        let receiver =
            Self::authority(&mut tx, actor.owner_id, target.auth_session_id)
                .await?;
        let controller =
            Self::authority(&mut tx, actor.owner_id, actor.auth_session_id)
                .await?;
        let expires = (Self::now(&mut tx).await?
            + Duration::seconds(GRANT_SECONDS))
        .min(controller.expires)
        .min(receiver.expires);
        sqlx::query!("UPDATE companion_grants SET revision=revision+1,expires_at=$2 WHERE id=$1",id,expires).execute(&mut *tx).await?;
        let row = Self::grant(&mut tx, actor.owner_id, id).await?;
        let result = Self::selection(&mut tx, actor.owner_id, &row).await?;
        Self::save_receipt(
            &mut tx,
            actor,
            request.request_id,
            request.issued_at,
            "renew",
            payload,
            &result,
        )
        .await?;
        Self::finish(tx, actor).await?;
        Ok(result)
    }

    pub async fn revoke(&self, actor: CompanionActor, id: Uuid) -> Result<()> {
        let mut tx = self.begin(actor).await?;
        let row = Self::grant(&mut tx, actor.owner_id, id).await?;
        let target =
            Self::receiver(&mut tx, actor.owner_id, row.target_incarnation)
                .await?;
        if row.controller_session_id != actor.auth_session_id
            && target.auth_session_id != actor.auth_session_id
        {
            return Err(CompanionError::NotFound);
        }
        sqlx::query!("UPDATE companion_grants SET revoked=true,revision=revision+1 WHERE id=$1 AND NOT revoked",id).execute(&mut *tx).await?;
        Self::finish(tx, actor).await?;
        Ok(())
    }
}

pub mod operations;

pub mod connected;
