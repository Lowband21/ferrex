//! Retired-session facts. This module never refreshes a command, issues a permit,
//! changes a grant, or writes an auth/watch/queue row.
use super::*;

impl PostgresCompanionRepository {
    pub async fn recover_connected_command(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        request: RecoverCommand,
    ) -> Result<RetiredCommandFacts> {
        self.read_retired_connected_command_facts(
            actor,
            corpus,
            id,
            ReadRetiredCommandFacts {
                original_auth_session_id: request.original_auth_session_id,
                channel_start_outcome_version: None,
            },
        )
        .await
    }
    pub async fn read_retired_connected_command_facts(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        request: ReadRetiredCommandFacts,
    ) -> Result<RetiredCommandFacts> {
        let mut tx = self.connected_command_tx(actor).await?;
        let original = request.original_auth_session_id;
        let (stored, endpoint) = self
            .retired_command_authority(&mut tx, actor, corpus, id, original)
            .await?;
        if request
            .channel_start_outcome_version
            .is_some_and(|version| version != 1)
        {
            return Err(CompanionError::Conflict("unsupported_protocol"));
        }
        let last_receipt = stored.operation.receipt().clone();
        let facts = RetiredCommandFacts {
            version: PROTOCOL_VERSION,
            original_auth_session_id: original,
            endpoint,
            authority_retired: true,
            requires_fresh_selection: true,
            effect_unknown: !matches!(
                last_receipt.execution,
                Execution::Observed | Execution::FailedBeforeEffect
            ),
            last_receipt,
            target_failed_before_effect: stored
                .operation
                .target_failed_before_effect()
                .cloned(),
            channel_start_outcome: request
                .channel_start_outcome_version
                .and_then(|_| {
                    stored.operation.channel_start_outcome().filter(|outcome| {
                        matches!(
                            outcome,
                            ChannelStartOutcome::Waiting
                                | ChannelStartOutcome::Exhausted
                                | ChannelStartOutcome::NeedsAttention
                        )
                    })
                }),
        };
        Self::finish(tx, actor).await?;
        Ok(facts)
    }
    async fn retired_command_authority(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        original: Uuid,
    ) -> Result<(StoredCommand, RecoveredEndpoint)> {
        let endpoint = self
            .retired_operation_authority(tx, actor, corpus, id, original)
            .await?;
        let stored = Self::load_command(tx, actor.owner_id, id).await?;
        Self::command_content(tx, actor.owner_id, &stored).await?;
        Ok((stored, endpoint))
    }
    pub(crate) async fn retired_operation_authority(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        original: Uuid,
    ) -> Result<RecoveredEndpoint> {
        let current =
            Self::authority(tx, actor.owner_id, actor.auth_session_id).await?;
        if original == actor.auth_session_id
            || corpus.account_id() != actor.owner_id
        {
            return Err(CompanionError::NotFound);
        }
        let identity = sqlx::query("SELECT controller_session_id,receiver_session_id,endpoint_identity_version,origin_server_id,controller_device_session_id,controller_client_device_id,receiver_device_session_id,receiver_client_device_id FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
            .bind(actor.owner_id).bind(id).fetch_optional(&mut **tx).await?.ok_or(CompanionError::NotFound)?;
        if identity.try_get::<Option<i16>, _>("endpoint_identity_version")?
            != Some(1)
            || identity.try_get::<Option<Uuid>, _>("origin_server_id")?
                != Some(corpus.server_id())
        {
            return Err(CompanionError::NotFound);
        }
        let (endpoint, device, client) = if original
            == identity.try_get::<Uuid, _>("receiver_session_id")?
        {
            (
                RecoveredEndpoint::Receiver,
                identity
                    .try_get::<Option<Uuid>, _>("receiver_device_session_id")?,
                identity
                    .try_get::<Option<Uuid>, _>("receiver_client_device_id")?,
            )
        } else if original
            == identity.try_get::<Uuid, _>("controller_session_id")?
        {
            (
                RecoveredEndpoint::Controller,
                identity.try_get::<Option<Uuid>, _>(
                    "controller_device_session_id",
                )?,
                identity.try_get::<Option<Uuid>, _>(
                    "controller_client_device_id",
                )?,
            )
        } else {
            return Err(CompanionError::NotFound);
        };
        if device != Some(current.device) || client != Some(current.client) {
            return Err(CompanionError::NotFound);
        }
        let retired: Option<bool> = sqlx::query_scalar("SELECT revoked OR revoked_at IS NOT NULL OR expires_at<=clock_timestamp() FROM auth_sessions WHERE id=$1 AND user_id=$2 AND device_session_id=$3 AND scope='full' FOR SHARE")
            .bind(original).bind(actor.owner_id).bind(current.device).fetch_optional(&mut **tx).await?;
        if retired != Some(true) {
            return Err(CompanionError::NotFound);
        }
        // Used/revoked old rotation rows are valid lineage evidence. Neither
        // absent lineage nor another login on the same device is sufficient.
        let lineage = sqlx::query("SELECT session_id,family_id,generation,(NOT revoked AND used_count=0 AND expires_at>clock_timestamp()) AS active FROM auth_refresh_tokens WHERE user_id=$1 AND device_session_id=$2 AND session_id IN ($3,$4) AND origin_scope='full' FOR SHARE")
            .bind(actor.owner_id).bind(current.device).bind(original).bind(actor.auth_session_id).fetch_all(&mut **tx).await?;
        let mut old = Vec::new();
        let mut new = Vec::new();
        for row in lineage {
            let Some(family) = row.try_get::<Option<Uuid>, _>("family_id")?
            else {
                return Err(CompanionError::NotFound);
            };
            let Some(generation) = row
                .try_get::<Option<i32>, _>("generation")?
                .filter(|n| *n > 0)
            else {
                return Err(CompanionError::NotFound);
            };
            if row.try_get::<Option<Uuid>, _>("session_id")? == Some(original) {
                old.push((family, generation));
            } else if row.try_get::<bool, _>("active")? {
                new.push((family, generation));
            } else {
                return Err(CompanionError::NotFound);
            }
        }
        if old.len() != 1
            || new.len() != 1
            || old[0].0 != new[0].0
            || old[0].1 >= new[0].1
        {
            return Err(CompanionError::NotFound);
        }
        let current_corpus = crate::database::repositories::collections::channel_source::corpus_on(&mut **tx, actor.owner_id).await.map_err(domain_error)?;
        if current_corpus.server_id() != corpus.server_id()
            || current_corpus.policy_revision() != corpus.policy_revision()
            || current_corpus.corpus_revision() != corpus.corpus_revision()
            || current_corpus.library_ids() != corpus.library_ids()
        {
            return Err(CompanionError::NotFound);
        }
        Ok(endpoint)
    }
}

#[path = "connected_retirement.rs"]
mod retirement;
