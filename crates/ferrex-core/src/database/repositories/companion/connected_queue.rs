//! Durable queue documents. Domain token ownership remains repositories/channels.
use super::*;
use crate::domain::companion::connected::queue::ConnectedQueue;
use crate::domain::content_access::AuthorizedCorpus;

impl PostgresCompanionRepository {
    // Persistence can be exercised before the production EOF/native composition
    // is released. No running handler or production builder can enable it yet.
    #[cfg(feature = "test-utils")]
    pub fn with_connected_queue_for_tests(mut self) -> Self {
        self.connected_queue_enabled = true;
        self
    }
    pub(super) fn is_connected_queue_action(action: &Action) -> bool {
        matches!(
            action,
            Action::PlaySelected {
                placement: Placement::Next,
                ..
            } | Action::QueueRemove { .. }
                | Action::QueueMove { .. }
        )
    }
    pub(super) async fn apply_connected_queue_action(
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        incarnation: Uuid,
        request: &SubmitCommand,
    ) -> Result<(u64, Uuid)> {
        let owner = corpus.account_id();
        let mut queue =
            Self::load_connected_queue(tx, owner, incarnation).await?;
        let before = queue.snapshot().revision;
        let entry_id = match &request.action {
            Action::PlaySelected {
                target,
                placement: Placement::Next,
            } => {
                let target =
                    Self::typed_queue_target(tx, corpus, target).await?;
                let entry_id = Uuid::now_v7();
                queue
                    .append(
                        before,
                        QueueEntry {
                            entry_id,
                            operation_id: request.operation_id,
                            target,
                        },
                    )
                    .map_err(admission)?;
                entry_id
            }
            Action::QueueRemove {
                entry_id,
                expected_queue_revision,
            } => {
                queue
                    .remove(*expected_queue_revision, *entry_id)
                    .map_err(admission)?;
                *entry_id
            }
            Action::QueueMove {
                entry_id,
                before_entry_id,
                expected_queue_revision,
            } => {
                queue
                    .move_before(
                        *expected_queue_revision,
                        *entry_id,
                        *before_entry_id,
                    )
                    .map_err(admission)?;
                *entry_id
            }
            _ => return Err(CompanionError::Conflict("unsupported_action")),
        };
        Self::save_connected_queue(tx, owner, incarnation, before, &queue)
            .await?;
        Ok((queue.snapshot().revision, entry_id))
    }
    pub(super) async fn typed_queue_target(
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        target: &StartTarget,
    ) -> Result<StartTarget> {
        let StartTarget::OrdinaryMedia { media_id, intent } = target else {
            let (id, kind) = match target {
                StartTarget::FiniteChannel { channel_id } => {
                    (*channel_id, "finite")
                }
                StartTarget::PersonalChannel { channel_id } => {
                    (*channel_id, "personal")
                }
                _ => unreachable!(),
            };
            let allowed: bool = sqlx::query_scalar!("SELECT EXISTS(SELECT 1 FROM readable_channels WHERE owner_id=$1 AND id=$2 AND COALESCE(document->>'kind','finite')=$3 AND NOT COALESCE((document#>>'{definition,archived}')::boolean,false)) AS \"exists!\"",
                corpus.account_id(), id, kind).fetch_one(&mut **tx).await?;
            return if allowed {
                Ok(target.clone())
            } else {
                Err(CompanionError::NotFound)
            };
        };
        // These new inputs are canonical typed reference IDs, never file aliases.
        // Resolve ownership/file/provider identity without the watch writer's
        // legacy alias-cleanup footprint or an untyped UUID permission predicate.
        let libraries: Vec<Uuid> =
            corpus.library_ids().iter().map(|id| id.0).collect();
        let allowed: bool = match media_id {
            ferrex_model::MediaID::Movie(_) => {
                sqlx::query_scalar!(
                    "SELECT EXISTS(SELECT 1 FROM movie_references m JOIN media_files f ON f.id=m.file_id WHERE m.id=$1 AND m.library_id=ANY($2::uuid[]) AND (m.tmdb_id>0 OR m.local_watch_id>0) AND f.library_id=m.library_id AND f.media_id=m.id AND f.media_type='movie' AND f.is_available) AS \"exists!\"",
                    media_id.as_uuid(),
                    &libraries
                )
                .fetch_one(&mut **tx)
                .await?
            }
            ferrex_model::MediaID::Episode(_) => {
                sqlx::query_scalar!(
                    "SELECT EXISTS(SELECT 1 FROM episode_references e JOIN series s ON s.id=e.series_id JOIN season_references r ON r.id=e.season_id JOIN media_files f ON f.id=e.file_id WHERE e.id=$1 AND s.library_id=ANY($2::uuid[]) AND e.tmdb_series_id IS NOT DISTINCT FROM s.tmdb_id AND (s.tmdb_id>0 OR s.local_watch_id>0) AND e.season_number>=0 AND e.episode_number>0 AND r.series_id=s.id AND r.library_id=s.library_id AND r.season_number=e.season_number AND r.tmdb_series_id IS NOT DISTINCT FROM e.tmdb_series_id AND f.library_id=s.library_id AND (f.media_id=e.id OR EXISTS (SELECT 1 FROM episode_file_memberships m WHERE m.file_id=f.id AND m.episode_id=e.id)) AND f.media_type='episode' AND f.is_available) AS \"exists!\"",
                    media_id.as_uuid(),
                    &libraries
                )
                .fetch_one(&mut **tx)
                .await?
            }
            _ => return Err(CompanionError::Conflict("unsupported_action")),
        };
        if !allowed {
            return Err(CompanionError::NotFound);
        }
        Ok(StartTarget::OrdinaryMedia {
            media_id: *media_id,
            intent: *intent,
        })
    }
    pub async fn read_connected_queue(
        &self,
        actor: CompanionActor,
        grant_id: Uuid,
    ) -> Result<QueueSnapshot> {
        let mut tx = self.connected_command_tx(actor).await?;
        let grant = self.connected_grant_on(&mut tx, actor, grant_id).await?;
        let snapshot = Self::queue_snapshot_on(
            &mut tx,
            actor.owner_id,
            grant.target_incarnation,
        )
        .await?;
        Self::finish(tx, actor).await?;
        Ok(snapshot)
    }
    pub async fn read_own_connected_queue(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
    ) -> Result<QueueSnapshot> {
        let mut tx = self.connected_command_tx(actor).await?;
        Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        let snapshot =
            Self::queue_snapshot_on(&mut tx, actor.owner_id, incarnation)
                .await?;
        Self::finish(tx, actor).await?;
        Ok(snapshot)
    }
    pub(super) async fn queue_snapshot_on(
        tx: &mut Tx<'_>,
        owner: Uuid,
        incarnation: Uuid,
    ) -> Result<QueueSnapshot> {
        let queue = Self::load_connected_queue(tx, owner, incarnation).await?;
        let mut snapshot = queue.snapshot();
        let loading: bool = sqlx::query_scalar!("SELECT EXISTS(SELECT 1 FROM companion_active_execution_claims WHERE owner_id=$1 AND incarnation=$2 AND kind='queue_boundary' AND execution IN ('pending','authorized','unknown')) AS \"exists!\"",
            owner, incarnation).fetch_one(&mut **tx).await?;
        snapshot.boundary_pending |= loading;
        let corpus = crate::database::repositories::collections::channel_source::corpus_on(&mut **tx, owner).await.map_err(super::commands::domain_error)?;
        for entry in &snapshot.entries {
            if !matches!(entry.target, StartTarget::OrdinaryMedia { .. }) {
                return Err(CompanionError::Conflict(
                    "queue_evidence_unavailable",
                ));
            }
            match Self::typed_queue_target(tx, &corpus, &entry.target).await {
                Ok(_) => (),
                Err(
                    CompanionError::NotFound
                    | CompanionError::Conflict(_)
                    | CompanionError::Invalid(_),
                ) => snapshot.unavailable_entry_ids.push(entry.entry_id),
                Err(error) => return Err(error),
            }
        }
        Ok(snapshot)
    }
    pub(crate) async fn initialize_connected_queue(
        tx: &mut Tx<'_>,
        owner: Uuid,
        incarnation: Uuid,
    ) -> Result<()> {
        // Queue storage is needed only by durable operations, never presence.
        sqlx::query!("DELETE FROM companion_connected_queues q WHERE q.owner_id=$1 AND q.continuation_token_id IS NULL AND q.active_operation_id IS NULL AND jsonb_array_length(q.document->'entries')=0 AND (q.revision=1 OR q.updated_at<clock_timestamp()-interval '7 days') AND NOT EXISTS(SELECT 1 FROM companion_connected_operations o WHERE o.owner_id=q.owner_id AND o.incarnation=q.incarnation) AND NOT EXISTS(SELECT 1 FROM companion_receivers r WHERE r.owner_id=q.owner_id AND r.incarnation=q.incarnation AND r.is_current AND r.expires_at>clock_timestamp())",
            owner).execute(&mut **tx).await?;
        let queue = ConnectedQueue::default();
        sqlx::query!("INSERT INTO companion_connected_queues(owner_id,incarnation,revision,document) SELECT $1,$2,1,$3 WHERE NOT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND incarnation=$2) ON CONFLICT(owner_id,incarnation) DO NOTHING",
            owner, incarnation, serde_json::to_value(queue)?).execute(&mut **tx).await?;
        Ok(())
    }
    pub(super) async fn load_connected_queue(
        tx: &mut Tx<'_>,
        owner: Uuid,
        incarnation: Uuid,
    ) -> Result<ConnectedQueue> {
        let exists: bool = sqlx::query_scalar!("SELECT EXISTS(SELECT 1 FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2) AS \"exists!\"",
            owner, incarnation).fetch_one(&mut **tx).await?;
        if !exists {
            Self::initialize_connected_queue(tx, owner, incarnation).await?;
        }
        let value: Value = sqlx::query_scalar!("SELECT document FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2 FOR UPDATE",
            owner, incarnation).fetch_optional(&mut **tx).await?.ok_or(CompanionError::Conflict("queue_evidence_unavailable"))?;
        Ok(serde_json::from_value(value)?)
    }
    pub(super) async fn save_connected_queue(
        tx: &mut Tx<'_>,
        owner: Uuid,
        incarnation: Uuid,
        expected_revision: u64,
        queue: &ConnectedQueue,
    ) -> Result<()> {
        let result = sqlx::query!("UPDATE companion_connected_queues SET revision=$4,document=$5,continuation_token_id=$6,active_operation_id=$7,updated_at=clock_timestamp() WHERE owner_id=$1 AND incarnation=$2 AND revision=$3",
            owner, incarnation, i64::try_from(expected_revision).map_err(|_| CompanionError::Invalid("invalid_queue_revision"))?, queue.snapshot().revision as i64, serde_json::to_value(queue)?, queue.retained_token_id(), queue.boundary_operation_id()).execute(&mut **tx).await?;
        if result.rows_affected() != 1 {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        Ok(())
    }
    pub(super) async fn prune_connected_history(
        tx: &mut Tx<'_>,
        owner: Uuid,
    ) -> Result<()> {
        Box::pin(Self::retain_queued_recovery_consumption(tx, owner)).await?;
        // Keep all immutable phases of a pending/unknown chain, as well as any
        // token still unconsumed or referenced by a live queue/phase elsewhere.
        sqlx::query!("DELETE FROM companion_connected_domain_attempts a USING companion_connected_operations o WHERE a.owner_id=$1 AND o.owner_id=a.owner_id AND o.id=a.operation_id AND o.retained_until<clock_timestamp() AND o.execution NOT IN ('pending','authorized','unknown') AND a.first_fact IS NOT NULL AND NOT EXISTS(SELECT 1 FROM companion_connected_domain_attempts b WHERE b.owner_id=a.owner_id AND b.operation_id=a.operation_id AND b.first_fact IS NULL) AND NOT EXISTS(SELECT 1 FROM companion_connected_domain_attempts b WHERE b.owner_id=a.owner_id AND b.origin_operation_id=a.operation_id) AND NOT companion_connected_operation_in_queue(a.owner_id,a.operation_id) AND NOT companion_connected_token_live(a.owner_id,a.input_token_id) AND NOT companion_connected_token_live(a.owner_id,a.output_token_id)",
            owner).execute(&mut **tx).await?;
        Self::prune_connected_transfer_pairs(tx, owner).await?;
        sqlx::query!("DELETE FROM companion_connected_operations o WHERE o.owner_id=$1 AND o.kind<>'transfer' AND o.retained_until<clock_timestamp() AND o.execution NOT IN ('pending','authorized','unknown') AND NOT companion_connected_operation_in_queue(o.owner_id,o.id) AND NOT EXISTS(SELECT 1 FROM companion_connected_domain_attempts a WHERE a.owner_id=o.owner_id AND (a.operation_id=o.id OR a.origin_operation_id=o.id)) AND NOT (o.kind='queue_boundary' AND EXISTS(SELECT 1 FROM watch_viewings w WHERE w.owner_id=o.owner_id AND NOT w.playback_closed AND w.delivery_id::text=COALESCE(o.request#>>'{snapshot,context,binding,delivery_id}',o.request#>>'{snapshot,context,ticket,directive_id}',o.request#>>'{snapshot,context,ticket,ticket,directive_id}')))",
            owner).execute(&mut **tx).await?;
        Ok(())
    }
}
