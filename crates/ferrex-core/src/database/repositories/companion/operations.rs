//! Pause authorization is not a channel pause. Only a bound receiver's observed
//! effect can invoke the existing transactional channel/watch transition.
use super::*;
use crate::database::repositories::channels::PostgresChannelRepository;
use crate::{
    api::types::{channels::*, companion::operations::*},
    application::channels::apply_channel_command,
    domain::companion::operations::*,
    error::MediaError,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Authorization {
    id: Uuid,
    at: DateTime<Utc>,
    observation: ChannelPlaybackObservation,
}
struct Operation {
    request: SubmitPause,
    digest: String,
    controller: Uuid,
    receiver: Uuid,
    receipt: PauseReceipt,
    authorization: Option<Authorization>,
    report: Option<Value>,
}
fn channel_error(error: MediaError) -> CompanionError {
    match error {
        MediaError::Conflict(reason)
            if reason == PERSONAL_CHANNEL_UPGRADE_REQUIRED =>
        {
            CompanionError::Conflict(PERSONAL_CHANNEL_UPGRADE_REQUIRED)
        }
        MediaError::NotFound(_) => CompanionError::NotFound,
        MediaError::Conflict(_) | MediaError::InvalidMedia(_) => {
            CompanionError::Conflict("channel_context_changed")
        }
        other => CompanionError::Channel(other),
    }
}
fn require_finite_pause_document(document: &Value) -> Result<()> {
    if document.get("kind").is_some_and(|kind| kind != "finite")
        || document
            .pointer("/definition/schema_version")
            .and_then(Value::as_u64)
            .is_some_and(|version| version != 1)
    {
        return Err(CompanionError::Conflict(
            PERSONAL_CHANNEL_UPGRADE_REQUIRED,
        ));
    }
    Ok(())
}

fn digest(value: &Value) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(value)?)))
}

impl PostgresCompanionRepository {
    /// `begin` already holds this user's FOR UPDATE lock, which excludes the
    /// owner-before-mode channel writer. Inspect the active document before the
    /// finite context decoder or reducer can erase its personal binding.
    async fn require_finite_pause_context(
        tx: &mut Tx<'_>,
        owner: Uuid,
    ) -> Result<()> {
        let document = sqlx::query_scalar!(
            "SELECT c.document AS \"document!: Value\" FROM channel_modes m JOIN readable_channels c ON c.owner_id=m.owner_id AND c.id::text=m.document->>'active_channel_id' WHERE m.owner_id=$1",
            owner
        ).fetch_optional(&mut **tx).await?;
        if let Some(document) = document {
            require_finite_pause_document(&document)?;
        }
        Ok(())
    }
    pub fn pause_service_capabilities() -> PauseServiceCapabilities {
        PauseServiceCapabilities {
            protocol_version: 2,
            pause_lifecycle: true,
            native_pause_verified: false,
            authorization_seconds: EXECUTION_SECONDS,
        }
    }
    async fn protocol(
        tx: &mut Tx<'_>,
        owner: Uuid,
        inc: Uuid,
    ) -> Result<(i16, i64)> {
        let r=sqlx::query!("SELECT protocol_version,control_epoch FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2",owner,inc)
            .fetch_optional(&mut **tx).await?.ok_or(CompanionError::NotFound)?;
        Ok((r.protocol_version, r.control_epoch))
    }
    async fn own_receiver(
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        inc: Uuid,
    ) -> Result<ReceiverRow> {
        let row = Self::receiver(tx, actor.owner_id, inc).await?;
        if row.auth_session_id != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        if Self::presence(tx, actor.owner_id, &row).await?.state
            != PresenceState::Fresh
        {
            return Err(CompanionError::Conflict("receiver_unavailable"));
        }
        Ok(row)
    }
    /// Protocol declaration is an authenticated adapter claim, not native QA.
    /// Repeating the same negotiation is harmless; downgrade requires a new incarnation.
    pub async fn negotiate_pause(
        &self,
        actor: CompanionActor,
        inc: Uuid,
        request: ReceiverProtocol,
    ) -> Result<PauseServiceCapabilities> {
        if request.version != 2 || request.actions != vec![PauseIntent::Pause] {
            return Err(CompanionError::Invalid(
                "unsupported_receiver_protocol",
            ));
        }
        let mut tx = self.begin(actor).await?;
        Self::own_receiver(&mut tx, actor, inc).await?;
        sqlx::query!("UPDATE companion_receivers SET protocol_version=2 WHERE owner_id=$1 AND incarnation=$2",actor.owner_id,inc).execute(&mut *tx).await?;
        Self::finish(tx, actor).await?;
        Ok(Self::pause_service_capabilities())
    }
    pub async fn pause_grant(
        &self,
        actor: CompanionActor,
        r: PauseGrantRequest,
    ) -> Result<SelectionGrant> {
        let mut tx = self.begin(actor).await?;
        let payload = serde_json::to_value(&r)?;
        if let Some(old) = Self::receipt::<SelectionGrant>(
            &mut tx,
            actor,
            r.request_id,
            r.issued_at,
            "pause_grant",
            &payload,
        )
        .await?
        {
            let row =
                Self::grant(&mut tx, actor.owner_id, old.grant_id).await?;
            let result = Self::selection(&mut tx, actor.owner_id, &row).await?;
            Self::finish(tx, actor).await?;
            return Ok(result);
        }
        let selected =
            Self::grant(&mut tx, actor.owner_id, r.selection_grant_id).await?;
        if selected.controller_session_id != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        if selected.scope != "read_target"
            || selected.revision != r.expected_revision
            || Self::selection(&mut tx, actor.owner_id, &selected)
                .await?
                .state
                != SelectionState::Active
        {
            return Err(CompanionError::Conflict(
                "selection_changed_or_unavailable",
            ));
        }
        if Self::protocol(&mut tx, actor.owner_id, selected.target_incarnation)
            .await?
            .0
            != 2
        {
            return Err(CompanionError::Conflict(
                "receiver_protocol_unavailable",
            ));
        }
        let now = Self::now(&mut tx).await?;
        let count=sqlx::query_scalar!("SELECT count(*) AS \"count!\" FROM companion_grants WHERE owner_id=$1 AND NOT revoked AND expires_at>$2",actor.owner_id,now).fetch_one(&mut *tx).await?;
        if count >= MAX_GRANTS {
            return Err(CompanionError::Capacity);
        }
        let id = Uuid::now_v7();
        sqlx::query!("INSERT INTO companion_grants(id,owner_id,controller_session_id,controller_device_session_id,controller_client_device_id,target_incarnation,expires_at,scope) VALUES($1,$2,$3,$4,$5,$6,$7,'pause')",id,actor.owner_id,actor.auth_session_id,selected.controller_device_session_id,selected.controller_client_device_id,selected.target_incarnation,selected.expires_at).execute(&mut *tx).await?;
        let row = Self::grant(&mut tx, actor.owner_id, id).await?;
        let result = Self::selection(&mut tx, actor.owner_id, &row).await?;
        Self::save_receipt(
            &mut tx,
            actor,
            r.request_id,
            r.issued_at,
            "pause_grant",
            payload,
            &result,
        )
        .await?;
        Self::finish(tx, actor).await?;
        Ok(result)
    }
    async fn snapshot(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        inc: Uuid,
    ) -> Result<PauseContext> {
        let target = Self::receiver(tx, owner, inc).await?;
        if Self::presence(tx, owner, &target).await?.state
            != PresenceState::Fresh
        {
            return Err(CompanionError::Conflict("receiver_unavailable"));
        }
        let (_, epoch) = Self::protocol(tx, owner, inc).await?;
        Self::require_finite_pause_context(tx, owner).await?;
        let (mode, session) = PostgresChannelRepository::new(self.pool.clone())
            .companion_context(tx, owner)
            .await
            .map_err(channel_error)?;
        if mode.device_id != Some(target.client_device_id)
            || session.status != ChannelSessionStatus::Playing
        {
            return Err(CompanionError::Conflict(
                "active_receiver_channel_required",
            ));
        }
        let ticket = session
            .ticket
            .ok_or(CompanionError::Conflict("active_ticket_required"))?;
        if ticket.lease_epoch.is_some() {
            return Err(CompanionError::Conflict("unsupported_lease"));
        }
        Ok(PauseContext {
            control_epoch: epoch,
            mode_revision: mode.revision,
            session_revision: session.revision,
            ticket,
        })
    }
    pub async fn selected_channel_context(
        &self,
        actor: CompanionActor,
        grant: Uuid,
    ) -> Result<PauseContext> {
        let mut tx = self.begin(actor).await?;
        let row = Self::grant(&mut tx, actor.owner_id, grant).await?;
        if row.controller_session_id != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        if Self::selection(&mut tx, actor.owner_id, &row).await?.state
            != SelectionState::Active
        {
            return Err(CompanionError::Conflict("selection_unavailable"));
        }
        let result = self
            .snapshot(&mut tx, actor.owner_id, row.target_incarnation)
            .await?;
        Self::finish(tx, actor).await?;
        Ok(result)
    }
    async fn operation_unfiltered(
        tx: &mut Tx<'_>,
        owner: Uuid,
        id: Uuid,
    ) -> Result<Operation> {
        let r=sqlx::query!("SELECT request,digest,controller_session_id,receiver_session_id,receipt,authorization_record,observed_report FROM companion_operations WHERE owner_id=$1 AND id=$2",owner,id).fetch_optional(&mut **tx).await?.ok_or(CompanionError::NotFound)?;
        let request: SubmitPause = serde_json::from_value(r.request)?;
        Ok(Operation {
            request,
            digest: r.digest,
            controller: r.controller_session_id,
            receiver: r.receiver_session_id,
            receipt: serde_json::from_value(r.receipt)?,
            authorization: r
                .authorization_record
                .map(serde_json::from_value)
                .transpose()?,
            report: r.observed_report,
        })
    }
    async fn operation(
        tx: &mut Tx<'_>,
        owner: Uuid,
        id: Uuid,
    ) -> Result<Operation> {
        let op = Self::operation_unfiltered(tx, owner, id).await?;
        let readable = sqlx::query_scalar!(
            "SELECT content_account_can_read_media($1,$2) AS \"readable!\"",
            owner,
            op.request.context.ticket.media_id.as_uuid()
        )
        .fetch_one(&mut **tx)
        .await?;
        if !readable {
            return Err(CompanionError::NotFound);
        }
        Ok(op)
    }
    async fn save_operation(
        tx: &mut Tx<'_>,
        owner: Uuid,
        op: &mut Operation,
    ) -> Result<()> {
        sqlx::query!("INSERT INTO companion_operation_sequences(owner_id) VALUES($1) ON CONFLICT DO NOTHING",owner).execute(&mut **tx).await?;
        let seq=sqlx::query_scalar!("UPDATE companion_operation_sequences SET sequence=sequence+1 WHERE owner_id=$1 RETURNING sequence",owner).fetch_one(&mut **tx).await?;
        op.receipt.sequence = seq;
        let receipt = serde_json::to_value(&op.receipt)?;
        let auth = op
            .authorization
            .as_ref()
            .map(serde_json::to_value)
            .transpose()?;
        sqlx::query!("UPDATE companion_operations SET receipt=$3,authorization_record=$4,observed_report=$5,updated_at=clock_timestamp() WHERE owner_id=$1 AND id=$2",owner,op.request.operation_id,receipt,auth,op.report).execute(&mut **tx).await?;
        sqlx::query!("INSERT INTO companion_operation_events(owner_id,sequence,incarnation,operation_id) VALUES($1,$2,$3,$4)",owner,seq,op.request.incarnation,op.request.operation_id).execute(&mut **tx).await?;
        Ok(())
    }
    async fn refresh_operation(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        op: &mut Operation,
    ) -> Result<()> {
        let current =
            match self.snapshot(tx, owner, op.request.incarnation).await {
                Ok(c) => c == op.request.context,
                Err(
                    CompanionError::NotFound
                    | CompanionError::Conflict(_)
                    | CompanionError::Unauthorized
                    | CompanionError::Ineligible,
                ) => false,
                Err(e) => return Err(e),
            };
        op.receipt.context_current = current;
        let previous = op.receipt.execution;
        let previous_reason = op.receipt.reason.clone();
        let now = Self::now(tx).await?;
        if matches!(
            previous,
            Execution::NotAuthorized
                | Execution::Authorized
                | Execution::Unknown
        ) {
            if !current {
                op.receipt.execution = if op.authorization.is_some() {
                    Execution::Unknown
                } else {
                    Execution::Superseded
                };
                op.receipt.reason = Some("context_changed".into());
            } else if now >= op.request.expires_at {
                op.receipt.execution = if op.authorization.is_some() {
                    Execution::Unknown
                } else {
                    Execution::Expired
                };
                op.receipt.reason = Some("deadline_elapsed".into());
            }
        }
        if previous != op.receipt.execution
            || previous_reason != op.receipt.reason
        {
            Self::save_operation(tx, owner, op).await?;
        }
        Ok(())
    }
    async fn controller_grant(
        tx: &mut Tx<'_>,
        owner: Uuid,
        op: &Operation,
    ) -> Result<()> {
        let grant = Self::grant(tx, owner, op.request.grant_id).await?;
        if grant.controller_session_id != op.controller
            || grant.target_incarnation != op.request.incarnation
            || grant.scope != "pause"
            || grant.revision != op.request.grant_revision
            || Self::selection(tx, owner, &grant).await?.state
                != SelectionState::Active
        {
            return Err(CompanionError::Conflict("pause_grant_unavailable"));
        }
        Ok(())
    }
    pub async fn submit_pause(
        &self,
        actor: CompanionActor,
        request: SubmitPause,
    ) -> Result<PauseReceipt> {
        let mut tx = self.begin(actor).await?;
        let now = Self::now(&mut tx).await?;
        let value = serde_json::to_value(&request)?;
        let hash = digest(&value)?;
        let old=sqlx::query_scalar!("SELECT digest FROM companion_operations WHERE owner_id=$1 AND id=$2",actor.owner_id,request.operation_id).fetch_optional(&mut *tx).await?;
        if let Some(old) = old {
            let mut op =
                Self::operation(&mut tx, actor.owner_id, request.operation_id)
                    .await?;
            if op.controller != actor.auth_session_id {
                return Err(CompanionError::NotFound);
            }
            if old != hash {
                return Err(CompanionError::Conflict("operation_id_reused"));
            }
            self.refresh_operation(&mut tx, actor.owner_id, &mut op)
                .await?;
            Self::finish(tx, actor).await?;
            return Ok(op.receipt);
        }
        let stamp = request.operation_id.get_timestamp().map(|t| t.to_unix().0);
        if request.operation_id.get_version_num() != 7
            || stamp.is_none_or(|s| {
                s > now.timestamp() as u64 + 5
                    || s < (now - Duration::seconds(REQUEST_SECONDS))
                        .timestamp() as u64
            })
            || request.issued_at > now
            || request.expires_at <= now
            || request.expires_at
                > request.issued_at + Duration::seconds(EXECUTION_SECONDS)
        {
            return Err(CompanionError::Invalid("operation_deadline_invalid"));
        }
        let target =
            Self::receiver(&mut tx, actor.owner_id, request.incarnation)
                .await?;
        if Self::protocol(&mut tx, actor.owner_id, request.incarnation)
            .await?
            .0
            != 2
        {
            return Err(CompanionError::Conflict(
                "receiver_protocol_unavailable",
            ));
        }
        if self
            .snapshot(&mut tx, actor.owner_id, request.incarnation)
            .await?
            != request.context
        {
            return Err(CompanionError::Conflict("channel_context_changed"));
        }
        let mut op = Operation {
            digest: hash.clone(),
            controller: actor.auth_session_id,
            receiver: target.auth_session_id,
            receipt: PauseReceipt {
                operation_id: request.operation_id,
                sequence: 0,
                accepted_at: now,
                authorized_at: None,
                observed_at: None,
                acceptance: Acceptance::Accepted,
                delivery: Delivery::Pending,
                execution: Execution::NotAuthorized,
                execution_id: None,
                expires_at: request.expires_at,
                context: request.context.clone(),
                context_current: true,
                reason: None,
                observation: None,
            },
            request,
            authorization: None,
            report: None,
        };
        Self::controller_grant(&mut tx, actor.owner_id, &op).await?;
        // Compact expired operations only after the UUID execution window is gone.
        sqlx::query!("DELETE FROM companion_operations WHERE owner_id=$1 AND id IN (SELECT id FROM companion_operations WHERE owner_id=$1 AND retained_until<$2 AND NOT (authorization_record IS NOT NULL AND receipt->>'execution' IN ('authorized','unknown') AND EXISTS(SELECT 1 FROM companion_receivers r WHERE r.owner_id=$1 AND r.incarnation=companion_operations.incarnation AND r.is_current)) LIMIT 128)",actor.owner_id,now).execute(&mut *tx).await?;
        let counts=sqlx::query!("SELECT count(*) AS \"total!\",count(*) FILTER(WHERE receipt->>'execution' IN ('authorized','unknown') OR (expires_at>$2 AND receipt->>'execution'='not_authorized')) AS \"pending!\" FROM companion_operations WHERE owner_id=$1",actor.owner_id,now).fetch_one(&mut *tx).await?;
        if counts.total >= MAX_OPERATION_ROWS || counts.pending >= MAX_PENDING {
            return Err(CompanionError::Capacity);
        }
        let until = now + Duration::days(OPERATION_RETENTION_DAYS);
        let receipt = serde_json::to_value(&op.receipt)?;
        sqlx::query!("INSERT INTO companion_operations(id,owner_id,controller_session_id,receiver_session_id,incarnation,grant_id,request,digest,created_at,expires_at,retained_until,receipt) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)",op.request.operation_id,actor.owner_id,actor.auth_session_id,op.receiver,op.request.incarnation,op.request.grant_id,value,hash,now,op.request.expires_at,until,receipt).execute(&mut *tx).await?;
        Self::save_operation(&mut tx, actor.owner_id, &mut op).await?;
        Self::finish(tx, actor).await?;
        Ok(op.receipt)
    }
    pub async fn pause_receipt(
        &self,
        actor: CompanionActor,
        id: Uuid,
    ) -> Result<PauseReceipt> {
        let mut tx = self.begin(actor).await?;
        let mut op = Self::operation(&mut tx, actor.owner_id, id).await?;
        if actor.auth_session_id != op.controller
            && actor.auth_session_id != op.receiver
        {
            return Err(CompanionError::NotFound);
        }
        self.refresh_operation(&mut tx, actor.owner_id, &mut op)
            .await?;
        Self::finish(tx, actor).await?;
        Ok(op.receipt)
    }
    pub async fn pause_events(
        &self,
        actor: CompanionActor,
        inc: Uuid,
        after: i64,
    ) -> Result<PauseEventPage> {
        if after < 0 {
            return Err(CompanionError::Invalid("invalid_sequence"));
        }
        let mut tx = self.begin(actor).await?;
        Self::own_receiver(&mut tx, actor, inc).await?;
        let ids=sqlx::query!("SELECT operation_id,sequence FROM companion_operation_events WHERE owner_id=$1 AND incarnation=$2 AND sequence>$3 ORDER BY sequence LIMIT 100",actor.owner_id,inc,after).fetch_all(&mut *tx).await?;
        let next_sequence = ids.last().map_or(after, |row| row.sequence);
        let mut out = Vec::new();
        for row in ids {
            let mut op = match Self::operation(
                &mut tx,
                actor.owner_id,
                row.operation_id,
            )
            .await
            {
                Ok(op) => op,
                Err(CompanionError::NotFound) => continue,
                Err(e) => return Err(e),
            };
            self.refresh_operation(&mut tx, actor.owner_id, &mut op)
                .await?;
            out.push(PauseDelivery {
                event_sequence: row.sequence,
                receipt: op.receipt,
                payload_digest: op.digest,
            });
        }
        Self::finish(tx, actor).await?;
        Ok(PauseEventPage {
            next_sequence,
            events: out,
        })
    }
    pub async fn pause_delivered(
        &self,
        actor: CompanionActor,
        id: Uuid,
        r: DeliveryAck,
    ) -> Result<PauseReceipt> {
        let mut tx = self.begin(actor).await?;
        let mut op = Self::operation(&mut tx, actor.owner_id, id).await?;
        if op.receiver != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        Self::own_receiver(&mut tx, actor, op.request.incarnation).await?;
        if op.digest != r.payload_digest {
            return Err(CompanionError::Conflict("delivery_digest_mismatch"));
        }
        self.refresh_operation(&mut tx, actor.owner_id, &mut op)
            .await?;
        if op.receipt.delivery == Delivery::Pending
            && op.receipt.execution == Execution::NotAuthorized
        {
            op.receipt.delivery = Delivery::Received;
            Self::save_operation(&mut tx, actor.owner_id, &mut op).await?;
        }
        Self::finish(tx, actor).await?;
        Ok(op.receipt)
    }
    pub async fn authorize_pause(
        &self,
        actor: CompanionActor,
        id: Uuid,
        r: AuthorizePause,
    ) -> Result<PauseAuthorization> {
        let mut tx = self.begin(actor).await?;
        let mut op = Self::operation(&mut tx, actor.owner_id, id).await?;
        if op.receiver != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        Self::own_receiver(&mut tx, actor, op.request.incarnation).await?;
        self.refresh_operation(&mut tx, actor.owner_id, &mut op)
            .await?;
        if op.receipt.execution != Execution::NotAuthorized
            || op.receipt.delivery != Delivery::Received
        {
            return Err(CompanionError::Conflict(
                "authorization_unavailable_read_receipt",
            ));
        }
        Self::controller_grant(&mut tx, actor.owner_id, &op).await?;
        let outstanding=sqlx::query_scalar!("SELECT count(*) AS \"count!\" FROM companion_operations WHERE owner_id=$1 AND incarnation=$2 AND authorization_record IS NOT NULL AND receipt->>'execution' IN ('authorized','unknown')",actor.owner_id,op.request.incarnation).fetch_one(&mut *tx).await?;
        if outstanding > 0 {
            return Err(CompanionError::Conflict("unresolved_receiver_effect"));
        }
        if r.observation.ticket != op.request.context.ticket
            || r.observation.local_engine_generation == 0
            || r.observation.event_sequence == 0
        {
            return Err(CompanionError::Conflict(
                "observation_identity_mismatch",
            ));
        }
        let receiver =
            Self::authority(&mut tx, actor.owner_id, actor.auth_session_id)
                .await?;
        Self::require_finite_pause_context(&mut tx, actor.owner_id).await?;
        let (mut mode, session) =
            PostgresChannelRepository::new(self.pool.clone())
                .companion_context(&mut tx, actor.owner_id)
                .await
                .map_err(channel_error)?;
        let req = ChannelCommandRequest {
            command_id: id,
            expected_mode_revision: mode.revision,
            expected_session_revision: Some(session.revision),
            expected_definition_revision: None,
            device_id: receiver.client,
            command: ChannelCommand::Pause {
                observation: r.observation.clone(),
            },
        };
        apply_channel_command(&mut mode, &mut [session], &req).map_err(
            |_| CompanionError::Conflict("invalid_channel_observation"),
        )?;
        let auth = Authorization {
            id: Uuid::now_v7(),
            at: Self::now(&mut tx).await?,
            observation: r.observation,
        };
        if auth.at >= op.request.expires_at {
            return Err(CompanionError::Conflict(
                "authorization_deadline_elapsed",
            ));
        }
        op.receipt.execution = Execution::Authorized;
        op.receipt.execution_id = Some(auth.id);
        op.receipt.authorized_at = Some(auth.at);
        op.authorization = Some(auth.clone());
        Self::save_operation(&mut tx, actor.owner_id, &mut op).await?;
        Self::finish(tx, actor).await?;
        Ok(PauseAuthorization {
            execution_id: auth.id,
            operation_id: id,
            incarnation: op.request.incarnation,
            expires_at: op.request.expires_at,
            context: op.request.context,
        })
    }
    pub async fn observed_pause(
        &self,
        actor: CompanionActor,
        id: Uuid,
        r: ObservedPause,
    ) -> Result<PauseReceipt> {
        let mut tx = self.begin(actor).await?;
        let mut op = Self::operation(&mut tx, actor.owner_id, id).await?;
        if op.receiver != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        let payload = serde_json::to_value(&r)?;
        if op.report.as_ref() == Some(&payload)
            && op.receipt.execution == Execution::Observed
        {
            Self::finish(tx, actor).await?;
            return Ok(op.receipt);
        }
        Self::own_receiver(&mut tx, actor, op.request.incarnation).await?;
        let auth = op
            .authorization
            .as_ref()
            .ok_or(CompanionError::Conflict("execution_not_authorized"))?;
        let now = Self::now(&mut tx).await?;
        if r.execution_id != auth.id
            || r.observation.ticket != op.request.context.ticket
            || r.observation.local_engine_generation
                != auth.observation.local_engine_generation
            || r.observation.event_sequence <= auth.observation.event_sequence
            || r.observed_at < auth.at
            || r.observed_at > now
            || r.observed_at > op.request.expires_at
        {
            return Err(CompanionError::Conflict(
                "effect_observation_mismatch",
            ));
        }
        if !matches!(
            op.receipt.execution,
            Execution::Authorized | Execution::Unknown
        ) || self
            .snapshot(&mut tx, actor.owner_id, op.request.incarnation)
            .await?
            != op.request.context
        {
            return Err(CompanionError::Conflict("effect_context_changed"));
        }
        let receiver =
            Self::authority(&mut tx, actor.owner_id, actor.auth_session_id)
                .await?;
        let request = ChannelCommandRequest {
            command_id: auth.id,
            expected_mode_revision: op.request.context.mode_revision,
            expected_session_revision: Some(
                op.request.context.session_revision,
            ),
            expected_definition_revision: None,
            device_id: receiver.client,
            command: ChannelCommand::Pause {
                observation: r.observation.clone(),
            },
        };
        PostgresChannelRepository::new(self.pool.clone())
            .command_in_transaction(&mut tx, actor.owner_id, request)
            .await
            .map_err(channel_error)?;
        op.receipt.execution = Execution::Observed;
        op.receipt.observation = Some(r.observation);
        op.receipt.observed_at = Some(r.observed_at);
        op.receipt.reason = None;
        op.receipt.context_current = false;
        op.report = Some(payload);
        Self::save_operation(&mut tx, actor.owner_id, &mut op).await?;
        Self::finish(tx, actor).await?;
        Ok(op.receipt)
    }
    pub async fn cancel_pause(
        &self,
        actor: CompanionActor,
        id: Uuid,
    ) -> Result<PauseReceipt> {
        let mut tx = self.begin(actor).await?;
        let mut op = Self::operation(&mut tx, actor.owner_id, id).await?;
        if op.controller != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        self.refresh_operation(&mut tx, actor.owner_id, &mut op)
            .await?;
        if op.receipt.execution == Execution::NotAuthorized {
            op.receipt.execution = Execution::CancelledBeforeAuthorization;
            Self::save_operation(&mut tx, actor.owner_id, &mut op).await?;
        }
        // Already authorized cancellation cannot claim rollback.
        Self::finish(tx, actor).await?;
        Ok(op.receipt)
    }
    pub async fn pause_failed_before_effect(
        &self,
        actor: CompanionActor,
        id: Uuid,
        r: PauseFailure,
    ) -> Result<PauseReceipt> {
        let mut tx = self.begin(actor).await?;
        let mut op = Self::operation(&mut tx, actor.owner_id, id).await?;
        if op.receiver != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        Self::own_receiver(&mut tx, actor, op.request.incarnation).await?;
        if op.receipt.execution_id != Some(r.execution_id) {
            return Err(CompanionError::Conflict(
                "execution_identity_mismatch",
            ));
        }
        if matches!(
            op.receipt.execution,
            Execution::Authorized | Execution::Unknown
        ) {
            op.receipt.execution = Execution::Failed;
            op.receipt.reason = Some("receiver_rejected_before_effect".into());
            Self::save_operation(&mut tx, actor.owner_id, &mut op).await?;
        }
        Self::finish(tx, actor).await?;
        Ok(op.receipt)
    }
    pub async fn local_supersession(
        &self,
        actor: CompanionActor,
        inc: Uuid,
        r: LocalSupersession,
    ) -> Result<i64> {
        let mut tx = self.begin(actor).await?;
        Self::own_receiver(&mut tx, actor, inc).await?;
        let row=sqlx::query!("SELECT control_epoch,local_sequence FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2",actor.owner_id,inc).fetch_one(&mut *tx).await?;
        if r.local_sequence == row.local_sequence
            && r.expected_control_epoch.checked_add(1)
                == Some(row.control_epoch)
        {
            Self::finish(tx, actor).await?;
            return Ok(row.control_epoch);
        }
        if r.local_sequence <= row.local_sequence
            || r.expected_control_epoch != row.control_epoch
        {
            return Err(CompanionError::Conflict("local_event_changed"));
        }
        let epoch=sqlx::query_scalar!("UPDATE companion_receivers SET control_epoch=control_epoch+1,local_sequence=$3 WHERE owner_id=$1 AND incarnation=$2 RETURNING control_epoch",actor.owner_id,inc,r.local_sequence).fetch_one(&mut *tx).await?;
        Self::supersede_connected_commands(&mut tx, actor.owner_id, inc)
            .await?;
        // Supersession is factual fencing, not implementation of a Stop/Skip.
        let ids=sqlx::query_scalar!("SELECT id FROM companion_operations WHERE owner_id=$1 AND incarnation=$2 AND receipt->>'execution' IN ('authorized','unknown')",actor.owner_id,inc).fetch_all(&mut *tx).await?;
        for id in ids {
            let mut op =
                Self::operation_unfiltered(&mut tx, actor.owner_id, id).await?;
            op.receipt.execution = Execution::Superseded;
            op.receipt.context_current = false;
            op.receipt.reason =
                Some("local_supersession_effect_unknown".into());
            Self::save_operation(&mut tx, actor.owner_id, &mut op).await?;
        }
        Self::finish(tx, actor).await?;
        Ok(epoch)
    }
}

#[cfg(test)]
mod personal_refusal_tests {
    use super::*;

    #[test]
    fn personal_pause_refuses_before_finite_context_and_preserves_stable_code()
    {
        for document in [
            serde_json::json!({"kind":"personal","definition":{"schema_version":2}}),
            serde_json::json!({"definition":{"schema_version":2}}),
        ] {
            assert!(matches!(
                require_finite_pause_document(&document),
                Err(CompanionError::Conflict(
                    PERSONAL_CHANNEL_UPGRADE_REQUIRED
                ))
            ));
        }
        assert!(
            require_finite_pause_document(
                &serde_json::json!({"definition":{"schema_version":1}})
            )
            .is_ok()
        );
        assert!(matches!(
            channel_error(MediaError::Conflict(
                PERSONAL_CHANNEL_UPGRADE_REQUIRED.into()
            )),
            CompanionError::Conflict(PERSONAL_CHANNEL_UPGRADE_REQUIRED)
        ));
    }
}
