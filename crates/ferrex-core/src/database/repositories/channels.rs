//! Channel definitions, published programmes and account-scoped playback.
//! Each viewing keeps its own watch policy, even when screens share a clock.
mod access;
mod activity;
mod collection_source;
#[cfg(test)]
mod connected_hook_tests;
pub(crate) mod continuation;
mod directory;
mod independent_selection;
mod mixed_video;
mod personal;
mod personal_source;
mod presence;
mod programme;
pub use presence::ChannelPresence;
pub use programme::room::{
    ProgrammeReport, ProgrammeSeat, ProgrammeSeats, ProgrammeTransfer,
};
mod private;
pub use private::{PrivateChannelChange, PrivateProgramme};
pub(super) mod publication;
mod read;
mod screening;
pub use screening::ChannelProgramme;
mod shared;
pub use shared::{ChannelScreen, SharedChannelChange, SharedChannelPlan};
mod standard_desktop;
use crate::database::repositories::content_access::PostgresContentAccessRepository;
use crate::database::repository_ports::content_access::ContentAccessRepository;
use crate::{
    api::types::{channels::*, collections::*},
    application::channels::{
        CompletionDisposition, apply_channel_command_with_disposition,
        channel_content_hash, channel_lineup_hash, new_channel_session,
    },
    database::{
        repositories::{
            collections::PostgresCollectionRepository,
            watch_status::PostgresWatchStatusRepository,
        },
        repository_ports::collections::{
            CollectionItemIdentity, CollectionReadMode, CollectionRepository,
        },
    },
    domain::watch::UpdateProgressRequest,
    error::{MediaError, Result},
};
use chrono::{Duration, Utc};
use ferrex_model::{EpisodeID, MediaID, VideoMediaType};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct PostgresChannelRepository {
    pool: PgPool,
}
#[derive(Clone, Serialize, Deserialize)]
struct StoredChannel {
    definition: ChannelDefinition,
    session: ChannelSession,
}

impl PostgresChannelRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Factual acknowledgement on the existing normal transport. Never invokes
    /// a command, initializes mode, or falls back when the receipt is absent.
    pub async fn command_receipt_only_authorized(
        &self,
        owner: Uuid,
        authenticated_device_id: Uuid,
        original_request: Value,
        negotiation: ChannelNegotiation,
    ) -> Result<NegotiatedChannelCommandResponse> {
        let mut tx = self.source_transaction().await?;
        let corpus = crate::database::repositories::collections::channel_source::corpus_on(&mut tx, owner).await?;
        let response = self
            .command_receipt_only_in_transaction(
                &mut tx,
                &corpus,
                authenticated_device_id,
                &original_request,
                negotiation,
            )
            .await?;
        tx.commit().await?;
        Ok(response)
    }

    pub(crate) async fn command_receipt_only_in_transaction(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        authenticated_device_id: Uuid,
        original_request: &Value,
        negotiation: ChannelNegotiation,
    ) -> Result<NegotiatedChannelCommandResponse> {
        if negotiation.personal_channels_version
            != Some(PERSONAL_CHANNELS_VERSION)
        {
            return Err(conflict("channel_personal_upgrade_required"));
        }
        if negotiation.collection_source_version.is_some() {
            collection_source::negotiated(
                negotiation.collection_source_version,
            )?;
        }
        if authenticated_device_id.is_nil() {
            return Err(invalid("channel_registered_device_required"));
        }
        let command_id = original_request
            .get("command_id")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
            .filter(|id| !id.is_nil())
            .ok_or_else(|| invalid("channel_request_invalid"))?;
        let current =
            crate::database::repositories::collections::channel_source::corpus_on(&mut **tx, corpus.account_id())
                .await?;
        if current.server_id() != corpus.server_id()
            || current.policy_revision() != corpus.policy_revision()
            || current.corpus_revision() != corpus.corpus_revision()
            || current.library_ids() != corpus.library_ids()
        {
            return Err(conflict("channel_authority_changed"));
        }
        let saved: Option<(Value, Value, i64, i64)> = sqlx::query!(
            "SELECT request,response,content_policy_revision,content_corpus_revision FROM channel_receipts WHERE owner_id=$1 AND command_id=$2",
            current.account_id(),
            command_id,
        ).fetch_optional(&mut **tx).await?.map(|r| (r.request, r.response, r.content_policy_revision, r.content_corpus_revision));
        let (input, response, policy, catalog) = saved.ok_or_else(|| {
            MediaError::NotFound("channel_receipt_unavailable".into())
        })?;
        // Saved kind wins even when the active mode now belongs to the other
        // family. Parsing uses the original strict request type, not that mode.
        let personal =
            match (input.get("command"), input.get("personal_command")) {
                (Some(_), None) => false,
                (None, Some(_)) => true,
                _ => {
                    return Err(conflict("channel_receipt_reconcile_required"));
                }
            };
        let (payload, device, eof) = if personal {
            let request: PersonalChannelCommandRequest =
                serde_json::from_value(original_request.clone())
                    .map_err(|_| invalid("channel_request_invalid"))?;
            let eof = matches!(&request.command, PersonalChannelCommand::CompleteItem { ticket, observation, reason: PersonalCompletionReason::Eof }
                if ticket == &observation.ticket);
            (json!({"personal_command":request}), request.device_id, eof)
        } else {
            let request: ChannelCommandRequest =
                serde_json::from_value(original_request.clone())
                    .map_err(|_| invalid("channel_request_invalid"))?;
            let eof = matches!(&request.command, ChannelCommand::Advance { ticket, observation: Some(o), reason: ChannelAdvanceReason::Eof }
                if ticket == &o.ticket);
            (json!({"command":request}), request.device_id, eof)
        };
        if device != authenticated_device_id {
            return Err(conflict("channel_receipt_device_mismatch"));
        }
        // Some nested model structs accept unknown fields. Do not let typed
        // decoding erase a changed original payload before fingerprint checking.
        let saved_payload = if personal {
            input.get("personal_command")
        } else {
            input.get("command")
        };
        if saved_payload != Some(original_request) {
            return Err(conflict("channel_command_id_reused"));
        }
        let expected_input = match input.get("completion_disposition") {
            None => payload,
            Some(value) if value == "retain_continuation" && eof => {
                let mut payload = payload;
                payload
                    .as_object_mut()
                    .ok_or_else(|| invalid("channel_request_invalid"))?
                    .insert(
                        "completion_disposition".into(),
                        json!("retain_continuation"),
                    );
                payload
            }
            _ => return Err(conflict("channel_command_id_reused")),
        };
        if input != expected_input {
            return Err(conflict("channel_command_id_reused"));
        }
        // Preserve the canonical receipt's policy/corpus fence. This read mode
        // cannot turn previously inaccessible history into a fresh command.
        if policy != current.policy_revision()
            || catalog != current.corpus_revision()
        {
            return Err(conflict("channel_receipt_reconcile_required"));
        }
        publication::check_receipt(tx, current.account_id(), &response).await?;
        let (mode, mut receipt) = if personal {
            let saved: PersonalChannelCommandResponse =
                serde_json::from_value(response)?;
            if saved.receipt.command_id != command_id
                || saved.receipt.mode_revision != saved.mode.revision
                || saved.receipt.session_revision
                    != saved.session.as_ref().map(|s| s.revision)
            {
                return Err(conflict("channel_receipt_reconcile_required"));
            }
            (saved.mode, saved.receipt)
        } else {
            let saved: ChannelCommandResponse =
                serde_json::from_value(response)?;
            Self::disclose_command_on(&mut **tx, current.account_id(), &saved)
                .await?;
            let receipt = ChannelCommandReceipt {
                command_id,
                mode_revision: saved.mode.revision,
                session_revision: saved.session.as_ref().map(|s| s.revision),
                replayed: true,
                directive_current: false,
            };
            (saved.mode, receipt)
        };
        receipt.replayed = true;
        receipt.directive_current = false;
        Ok(NegotiatedChannelCommandResponse {
            mode,
            session: None,
            directive: None,
            receipt,
        })
    }

    pub async fn preview(
        &self,
        owner: Uuid,
        request: ChannelPreviewRequest,
    ) -> Result<ChannelPreview> {
        let access = PostgresContentAccessRepository::new(self.pool.clone());
        let corpus = access.resolve_corpus(owner).await?;
        if !corpus.permits_library(request.library_id)
            || request
                .additional_library_ids
                .iter()
                .any(|id| !corpus.permits_library(*id))
        {
            return Err(not_found());
        }
        if let ChannelSource::Manual { media_ids } = &request.source {
            for id in media_ids {
                if !access.ensure_media_access(&corpus, *id).await?
                    && super::catalog::PostgresCatalogRepository::new(
                        self.pool.clone(),
                    )
                    .collection_video(&corpus, *id)
                    .await?
                    .is_none()
                {
                    return Err(not_found());
                }
            }
        }

        let ids = match &request.source {
            ChannelSource::Manual { media_ids } => media_ids.clone(),
            ChannelSource::Filter { rule } => {
                if rule.watch_user_ids().iter().any(|id| *id != owner) {
                    return Err(invalid(
                        "watch filters must belong to the authenticated user",
                    ));
                }
                let mut rule = rule.clone();
                rule.predicate = CollectionRulePredicate::All {
                    clauses: vec![
                        rule.predicate,
                        CollectionRulePredicate::Field {
                            field: CollectionRuleField::LibraryId,
                            operator: CollectionRuleOperator::In,
                            value: CollectionRuleValue::Uuids(library_scope(
                                &request,
                            )),
                        },
                    ],
                };
                rule.limit.max_items =
                    Some(rule.limit.max_items.unwrap_or(50).min(50));
                PostgresCollectionRepository::new(self.pool.clone())
                    .preview_collection_rule(
                        PreviewCollectionRuleRequest {
                            rule,
                            page: CollectionPagination {
                                cursor: None,
                                limit: 50,
                            },
                        },
                        CollectionReadMode::Normal,
                    )
                    .await?
                    .items
                    .into_iter()
                    .map(|item| item.media_id)
                    .collect()
            }
            ChannelSource::Collection { .. } => {
                return Err(invalid("use negotiated collection-preview"));
            }
            ChannelSource::Proposal { .. } => {
                return Err(invalid(
                    "proposal authoring is not enabled; use validated proposal adapter",
                ));
            }
        };
        self.preview_resolved(owner, request, ids, Vec::new(), None)
            .await
    }

    /// Trusted server adapter entry point. Lab must verify proposal ownership,
    /// revision and provenance before supplying its ordered logical selections.
    /// This method still resolves every ID and all display metadata canonically.
    pub async fn preview_resolved(
        &self,
        owner: Uuid,
        request: ChannelPreviewRequest,
        ids: Vec<MediaID>,
        locked_media_ids: Vec<MediaID>,
        authoring_provenance: Option<Value>,
    ) -> Result<ChannelPreview> {
        if matches!(request.source, ChannelSource::Collection { .. }) {
            return Err(conflict("channel_source_upgrade_required"));
        }
        let access = PostgresContentAccessRepository::new(self.pool.clone());
        let corpus = access.resolve_corpus(owner).await?;
        if !corpus.permits_library(request.library_id)
            || request
                .additional_library_ids
                .iter()
                .any(|id| !corpus.permits_library(*id))
        {
            return Err(not_found());
        }
        if let ChannelSource::Manual { media_ids } = &request.source {
            for id in media_ids {
                if !access.ensure_media_access(&corpus, *id).await?
                    && super::catalog::PostgresCatalogRepository::new(
                        self.pool.clone(),
                    )
                    .collection_video(&corpus, *id)
                    .await?
                    .is_none()
                {
                    return Err(not_found());
                }
            }
        }

        if request.title.trim().is_empty() || request.title.len() > 200 {
            return Err(invalid("channel title must contain 1 to 200 bytes"));
        }
        if request.policy.max_entries == 0
            || request.policy.max_entries as usize > CHANNEL_MAX_ENTRIES
            || ids.len() > CHANNEL_MAX_ENTRIES
        {
            return Err(invalid(
                "channel limit and source selection must be at most 50 entries",
            ));
        }
        let scope = library_scope(&request);
        if scope.len() > 50 {
            return Err(invalid("at most 50 libraries may be selected"));
        }
        if matches!(request.source, ChannelSource::Proposal { .. })
            && !request.additional_library_ids.is_empty()
        {
            return Err(invalid(
                "proposal authority is limited to its primary library",
            ));
        }
        let locked: HashSet<_> = locked_media_ids.into_iter().collect();
        if locked.iter().any(|id| !ids.contains(id)) {
            return Err(invalid(
                "locked selections must be present in the proposal",
            ));
        }
        let library_count: i64 = sqlx::query_scalar!(
            r#"SELECT count(*) AS "count!" FROM libraries WHERE id=ANY($1)"#,
            &scope
        )
        .fetch_one(&self.pool)
        .await?;
        if library_count != scope.len() as i64 {
            return Err(MediaError::NotFound("library not found".into()));
        }
        let mut concrete = Vec::new();
        let mut warnings = Vec::new();
        let mut seen = HashSet::new();
        let mut groups = Vec::new();
        for source in ids {
            self.require_library(source, &scope).await?;
            let expanded: Vec<MediaID> = if let MediaID::Series(series_id) =
                source
            {
                let mut regular=sqlx::query_scalar!(r#"SELECT er.id FROM episode_references er
                    JOIN media_files mf ON mf.id=er.file_id
                    LEFT JOIN user_watch_progress wp ON wp.user_id=$2 AND wp.media_uuid=er.id
                    LEFT JOIN ferrex.profile_ranks($2) ranked ON ranked.id=er.id
                    WHERE er.series_id=$1 AND coalesce(ranked.included,er.season_number>0) AND mf.is_available AND mf.tombstoned_at IS NULL
                    AND NOT EXISTS(SELECT 1 FROM ferrex.completed_watch_titles c WHERE c.user_id=$2 AND c.media_uuid=er.id)
                    AND NOT EXISTS(SELECT 1 FROM ferrex.visible_episode_state es WHERE es.user_id=$2 AND es.tmdb_series_id=er.tmdb_series_id
                      AND es.season_number=er.season_number AND es.episode_number=er.episode_number AND es.is_completed)
                    ORDER BY (COALESCE(wp.position,0)>0) DESC,ranked.priority NULLS LAST, er.season_number,er.episode_number,er.id LIMIT 50"# , series_id.to_uuid(), owner).fetch_all(&self.pool).await?
                    .into_iter().map(|id| MediaID::Episode(EpisodeID(id))).collect::<Vec<_>>();
                if regular.is_empty() {
                    regular.extend(
                        mixed_video::expand(
                            &mut *self.pool.acquire().await?,
                            owner,
                            &[series_id.to_uuid()],
                            &scope,
                            50,
                        )
                        .await?
                        .into_iter()
                        .map(|(_, id)| id),
                    );
                }
                regular
            } else if matches!(source, MediaID::Season(_)) {
                return Err(invalid(
                    "select a series or exact episode, not a season",
                ));
            } else {
                vec![source]
            };
            if expanded.is_empty() {
                warnings.push(
                    "A selected series has no available unwatched episodes."
                        .into(),
                );
            }
            groups.push((source, expanded));
        }
        // Curated source order per round: long series cannot consume every slot
        // before a later movie or series receives its first occurrence.
        'materialize: for round in 0..CHANNEL_MAX_ENTRIES {
            for (source, expanded) in &groups {
                if let Some(media) = expanded.get(round) {
                    if seen.insert(*media) {
                        if concrete.len() == request.policy.max_entries as usize
                        {
                            warnings.push(
                                "Lineup was limited to the requested size."
                                    .into(),
                            );
                            break 'materialize;
                        }
                        concrete.push((*media, *source));
                    }
                }
            }
        }
        let resolver = PostgresCollectionRepository::new(self.pool.clone());
        let resolved = resolver
            .authorized(&corpus)?
            .resolve_collection_items(
                &concrete
                    .iter()
                    .map(|(id, _)| CollectionItemIdentity::new(*id))
                    .collect::<Vec<_>>(),
            )
            .await?;
        let media_ids: Vec<Uuid> =
            concrete.iter().map(|(id, _)| *id.as_uuid()).collect();
        let progress: HashMap<Uuid, (f32, f32)> = sqlx::query!("SELECT media_uuid,position,duration FROM user_watch_progress WHERE user_id=$1 AND media_uuid=ANY($2)", owner, &media_ids)
            .fetch_all(&self.pool).await?.into_iter().map(|row| (row.media_uuid, (row.position, row.duration))).collect();
        let mixed = resolved
            .iter()
            .filter(|item| item.catalog.is_some())
            .map(|item| *item.media_id.as_uuid())
            .collect::<Vec<_>>();
        let mut local_progress = HashMap::new();
        if !mixed.is_empty() {
            let mut conn = self.pool.acquire().await?;
            for (media, _) in
                super::catalog::PostgresCatalogRepository::collection_videos_on(
                    &mut conn, &corpus, &mixed,
                )
                .await?
            {
                local_progress.insert(
                    media.media_id,
                    (media.resume_position_ms, media.duration_ms),
                );
            }
        }
        let mut entries = Vec::new();
        for (item, (_, source)) in resolved.into_iter().zip(concrete) {
            if item.availability.status
                != CollectionMemberAvailabilityStatus::Available
            {
                warnings.push(format!(
                    "{} is unavailable and was omitted.",
                    item.title.unwrap_or_else(|| "A selected item".into())
                ));
                continue;
            }
            let progress = progress.get(item.media_id.as_uuid());
            let (position, duration) = local_progress
                .get(&item.media_id)
                .copied()
                .unwrap_or_else(|| {
                    (
                        progress.map(|p| seconds_ms(p.0)).unwrap_or(0),
                        progress.map(|p| seconds_ms(p.1)),
                    )
                });
            entries.push(ChannelEntry {
                occurrence_id: Uuid::now_v7(),
                media_id: item.media_id,
                title: item.title.unwrap_or_else(|| "Untitled".into()),
                duration_ms: duration,
                resume_position_ms: position,
                source_media_id: source,
                locked: locked.contains(&source),
            });
        }
        if entries.len() > request.policy.max_entries as usize {
            entries.truncate(request.policy.max_entries as usize);
            warnings.push("Lineup was limited to the requested size.".into());
        }
        if locked.iter().any(|id| {
            !entries
                .iter()
                .any(|entry| entry.source_media_id == *id && entry.locked)
        }) {
            return Err(invalid(
                "a locked selection has no retained playable occurrence; enlarge or revise the proposal",
            ));
        }
        if entries.is_empty() {
            warnings.push("This channel has no playable entries; adjust its selection before starting.".into());
        }
        // Versioned immutable preview identity includes canonical concrete occurrences.
        let content_hash = channel_content_hash(&json!({"schema_version":CHANNEL_SCHEMA_VERSION,"request":request,"lineup_hash":channel_lineup_hash(&entries).map_err(contract_error)?,"authoring_provenance":authoring_provenance})).map_err(contract_error)?;
        let expires = Utc::now() + Duration::minutes(30);
        let preview = ChannelPreview {
            preview_id: Uuid::now_v7(),
            schema_version: CHANNEL_SCHEMA_VERSION,
            expires_at: expires.timestamp(),
            content_hash,
            request,
            entries,
            warnings,
            authoring_provenance,
            collection_source: None,
        };
        let mut tx = self.pool.begin().await?;
        // Bounded expiring artifacts; do not retain a user's old previews forever.
        sqlx::query!("DELETE FROM channel_previews WHERE owner_id=$1 AND expires_at<now()" , owner).execute(&mut *tx).await?;
        sqlx::query!("INSERT INTO channel_previews(id,owner_id,document,expires_at) VALUES($1,$2,$3,$4)" , preview.preview_id, owner, serde_json::to_value(&preview)?, expires).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(preview)
    }

    async fn require_library(
        &self,
        media: MediaID,
        libraries: &[Uuid],
    ) -> Result<()> {
        let valid = match media {
            MediaID::Movie(_) => sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM movie_references WHERE id=$1 AND library_id=ANY($2)) AS "valid!""#, media.as_uuid(), libraries).fetch_one(&self.pool).await?,
            MediaID::Series(_) => sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM series WHERE id=$1 AND library_id=ANY($2)) AS "valid!""#, media.as_uuid(), libraries).fetch_one(&self.pool).await?,
            MediaID::Episode(_) => sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM episode_references er JOIN media_files mf ON mf.id=er.file_id WHERE er.id=$1 AND mf.library_id=ANY($2)) AS "valid!""#, media.as_uuid(), libraries).fetch_one(&self.pool).await?,
            MediaID::Season(_) => return Err(invalid("season selections are unsupported")),
        };
        if !valid
            && !mixed_video::permits(
                &mut *self.pool.acquire().await?,
                media,
                libraries,
            )
            .await?
        {
            return Err(invalid(
                "selected media is missing or outside the requested library",
            ));
        }
        Ok(())
    }

    pub async fn list(&self, owner: Uuid) -> Result<Vec<ChannelDefinition>> {
        self.list_qualified(owner, None).await
    }
    pub async fn get(
        &self,
        owner: Uuid,
        id: Uuid,
    ) -> Result<ChannelDefinition> {
        self.get_qualified(owner, id, None).await
    }
    pub async fn mode(&self, owner: Uuid) -> Result<ChannelModeResponse> {
        self.finite_mode(owner, false).await
    }
    async fn finite_mode(
        &self,
        owner: Uuid,
        personal_negotiated: bool,
    ) -> Result<ChannelModeResponse> {
        // Read only: opening the app never acquires a device or starts a player.
        let mut mode: ChannelMode = sqlx::query_scalar!(
            "SELECT document FROM channel_modes WHERE owner_id=$1",
            owner
        )
        .fetch_optional(&self.pool)
        .await?
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
        if !personal_negotiated {
            if let Some(id) = mode.active_channel_id {
                if self.is_personal_channel(owner, id).await? {
                    return Err(conflict("channel_personal_upgrade_required"));
                }
            }
        }
        let sessions: Vec<ChannelSession> = self
            .load_all(owner, None)
            .await?
            .into_iter()
            .map(|c| c.session)
            .collect();
        if mode
            .active_channel_id
            .is_some_and(|id| !sessions.iter().any(|s| s.channel_id == id))
        {
            mode.active_channel_id = None;
            mode.device_id = None;
        }
        Ok(ChannelModeResponse { mode, sessions })
    }
    pub async fn session(
        &self,
        owner: Uuid,
        id: Uuid,
    ) -> Result<ChannelSession> {
        self.load_all(owner, None)
            .await?
            .into_iter()
            .find(|c| c.definition.id == id)
            .map(|c| c.session)
            .ok_or_else(not_found)
    }
    pub async fn save(
        &self,
        owner: Uuid,
        request: SaveChannelRequest,
    ) -> Result<ChannelDefinition> {
        self.save_qualified(owner, request, None).await
    }
    pub async fn update(
        &self,
        owner: Uuid,
        id: Uuid,
        request: UpdateChannelRequest,
    ) -> Result<ChannelDefinition> {
        self.update_qualified(owner, id, request, None).await
    }
    async fn save_inner(
        &self,
        owner: Uuid,
        id: Option<Uuid>,
        preview_id: Uuid,
        command_id: Uuid,
        expected: Option<u64>,
        request: Value,
        source_version: Option<u16>,
    ) -> Result<ChannelDefinition> {
        use super::transaction_retry::{
            TransactionIsolation, retry_transaction,
        };
        retry_transaction(
            &self.pool,
            TransactionIsolation::RepeatableRead,
            "channel_retry",
            |tx| {
                let repository = self.clone();
                let request = request.clone();
                Box::pin(async move {
                    collection_source::bounded(repository.save_inner_on(
                        tx,
                        owner,
                        id,
                        preview_id,
                        command_id,
                        expected,
                        request,
                        source_version,
                    ))
                    .await
                })
            },
        )
        .await
    }

    async fn save_inner_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        id: Option<Uuid>,
        preview_id: Uuid,
        command_id: Uuid,
        expected: Option<u64>,
        request: Value,
        source_version: Option<u16>,
    ) -> Result<ChannelDefinition> {
        self.lock_mode(owner, tx).await?;
        if let Some(id) = id {
            publication::require_author(tx, owner, id).await?;
        }
        if let Some(response) = receipt(owner, command_id, &request, tx).await?
        {
            let definition = serde_json::from_value(response)?;
            let corpus = crate::database::repositories::collections::channel_source::corpus_on(tx, owner).await?;
            return self
                .disclose_definition_on(tx, &corpus, definition, source_version)
                .await;
        }
        let value: Value = sqlx::query_scalar!(r#"SELECT document FROM channel_previews WHERE id=$1 AND owner_id=$2 AND expires_at>now() AND content_account_can_read_channel_preview($2, document) FOR UPDATE"#, preview_id, owner).fetch_optional(&mut **tx).await?.ok_or_else(|| MediaError::Conflict("preview expired or is unavailable; preview again".into()))?;
        let preview: ChannelPreview = serde_json::from_value(value)?;
        let corpus = crate::database::repositories::collections::channel_source::corpus_on(tx, owner).await?;
        self.verify_collection_preview(tx, &corpus, &preview, source_version)
            .await?;
        Self::require_available_on(tx, &corpus, &preview.entries).await?;
        let stored = if let Some(id) = id {
            let mut stored = self
                .load_all(owner, Some(tx))
                .await?
                .into_iter()
                .find(|c| c.definition.id == id)
                .ok_or_else(not_found)?;
            if Some(stored.definition.revision) != expected {
                return Err(conflict("channel revision changed"));
            }
            stored.definition.revision += 1;
            stored.definition.collection_source_state = matches!(
                preview.request.source,
                ChannelSource::Collection { .. }
            )
            .then_some(CollectionSourceState::Available);
            stored.definition.preview = preview;
            // Existing playback stays pinned to its accepted lineup.
            stored
        } else {
            let definition = ChannelDefinition {
                id: Uuid::now_v7(),
                schema_version: CHANNEL_SCHEMA_VERSION,
                revision: 1,
                collection_source_state: matches!(
                    preview.request.source,
                    ChannelSource::Collection { .. }
                )
                .then_some(CollectionSourceState::Available),
                preview,
                archived: false,
            };
            let session = new_channel_session(&definition);
            StoredChannel {
                definition,
                session,
            }
        };
        self.store(owner, &stored, tx).await?;
        write_receipt(
            owner,
            command_id,
            request,
            serde_json::to_value(&stored.definition)?,
            tx,
        )
        .await?;

        Ok(stored.definition)
    }
    pub async fn archive(
        &self,
        owner: Uuid,
        id: Uuid,
        request: ArchiveChannelRequest,
    ) -> Result<ChannelDefinition> {
        use super::transaction_retry::{
            TransactionIsolation, retry_transaction,
        };
        retry_transaction(
            &self.pool,
            TransactionIsolation::ReadCommitted,
            "channel_retry",
            |tx| {
                let repository = self.clone();
                let request = request.clone();
                Box::pin(async move {
                    repository.archive_on(tx, owner, id, request).await
                })
            },
        )
        .await
    }

    async fn archive_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        id: Uuid,
        request: ArchiveChannelRequest,
    ) -> Result<ChannelDefinition> {
        let mode = self.lock_mode(owner, tx).await?;
        publication::require_author(tx, owner, id).await?;
        if mode.active_channel_id == Some(id) {
            return Err(conflict("exit this channel before archiving it"));
        }
        let mut stored = self
            .load_all(owner, Some(tx))
            .await?
            .into_iter()
            .find(|c| c.definition.id == id)
            .ok_or_else(not_found)?;
        if stored.definition.revision != request.expected_revision {
            return Err(conflict("channel revision changed"));
        }
        collection_source::negotiation_for(
            &stored.definition.preview.request.source,
            None,
        )?;
        stored.definition.archived = request.archived;
        stored.definition.revision += 1;
        self.store(owner, &stored, tx).await?;

        Ok(stored.definition)
    }

    pub async fn command(
        &self,
        owner: Uuid,
        request: ChannelCommandRequest,
    ) -> Result<ChannelCommandResponse> {
        use super::transaction_retry::{
            TransactionIsolation, retry_transaction,
        };
        retry_transaction(
            &self.pool,
            TransactionIsolation::ReadCommitted,
            "channel_retry",
            |tx| {
                let repository = self.clone();
                let request = request.clone();
                Box::pin(async move {
                    repository.command_in_transaction(tx, owner, request).await
                })
            },
        )
        .await
    }

    /// Configure source snapshots before the caller's first authority query.
    /// This is the existing personal/qualified finite transaction setup: repeatable
    /// read and a local five-second statement timeout. Caller alone commits.
    pub(crate) async fn source_command_transaction(
        &self,
    ) -> Result<Transaction<'_, Postgres>> {
        self.source_transaction().await
    }

    /// Trusted server composition only. Caller owns the transaction; the same
    /// owner-before-mode lock and channel validation apply to both entrypoints.
    pub(crate) async fn command_in_transaction(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        request: ChannelCommandRequest,
    ) -> Result<ChannelCommandResponse> {
        let mode = self.lock_mode(owner, tx).await?;
        if let Some(id) = mode.active_channel_id {
            if Self::personal_kind_on(tx, owner, id).await? {
                return Err(conflict(
                    "channel_personal_companion_upgrade_required",
                ));
            }
        }
        self.command_with_source_in_transaction(tx, owner, request, None)
            .await
    }

    /// Source-aware finite composition. Personal targets remain refused; `None`
    /// retains legacy source negotiation. Caller must establish source snapshot
    /// setup before any query (see `source_command_transaction`), then user FK →
    /// watch-account → auth/device → mode → corpus/source lock order. No commit occurs
    /// here, and a directive must not execute until the caller commits.
    pub(crate) async fn command_with_source_in_transaction(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        request: ChannelCommandRequest,
        source_version: Option<u16>,
    ) -> Result<ChannelCommandResponse> {
        self.command_with_source_disposition_in_transaction(
            tx,
            owner,
            request,
            source_version,
            CompletionDisposition::AdvanceNormally,
        )
        .await
    }

    async fn command_with_source_disposition_in_transaction(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        request: ChannelCommandRequest,
        source_version: Option<u16>,
        disposition: CompletionDisposition,
    ) -> Result<ChannelCommandResponse> {
        if source_version.is_some() {
            collection_source::negotiated(source_version)?;
        }
        let selection = self.lock_selection(owner, tx).await?;
        let mut mode = selection.mode.clone();
        let target = match &request.command {
            ChannelCommand::Start { channel_id }
            | ChannelCommand::Resume { channel_id }
            | ChannelCommand::AcquireIdle { channel_id }
            | ChannelCommand::TakeOver { channel_id }
            | ChannelCommand::Switch { channel_id, .. } => Some(*channel_id),
            ChannelCommand::ResumeRetained { ticket } => {
                Some(ticket.channel_id)
            }
            _ => mode.active_channel_id,
        };
        if let Some(id) = target {
            publication::prepare_playback(tx, owner, id).await?;
        }
        let takeover = matches!(
            request.command,
            ChannelCommand::TakeOver { .. }
                | ChannelCommand::AcquireIdle { .. }
        );
        for id in [
            target,
            if takeover {
                None
            } else {
                mode.active_channel_id
            },
        ]
        .into_iter()
        .flatten()
        {
            if Self::personal_kind_on(tx, owner, id).await? {
                return Err(conflict("channel_personal_upgrade_required"));
            }
        }
        let request_value = if disposition
            == CompletionDisposition::RetainContinuation
        {
            json!({"command":request,"completion_disposition":"retain_continuation"})
        } else {
            json!({"command":request})
        };
        let replay =
            receipt(owner, request.command_id, &request_value, tx).await?;
        if let ChannelCommand::Advance { ticket, .. }
        | ChannelCommand::NextItem { ticket, .. }
        | ChannelCommand::PreviousItem { ticket, .. } = &request.command
        {
            if !ticket_is_current_on(tx, owner, ticket.channel_id, serde_json::to_value(ticket)?).await?
                && accepted_advance_on(tx, owner, json!({"command":{"device_id":request.device_id,"command":{"ticket":ticket}}})).await? {
                if mode.device_id.is_some_and(|device| device != request.device_id) {
                    return Err(conflict("channel_playback_owned_by_another_device"));
                }
                let id = mode.active_channel_id.unwrap_or(ticket.channel_id);
                let session = self.load_all(owner, Some(tx)).await?.into_iter()
                    .find(|stored| stored.definition.id == id).map(|stored| stored.session);
                let directive = session.as_ref().filter(|s| mode.active_channel_id == Some(s.channel_id)
                    && mode.device_id == Some(request.device_id) && s.status == ChannelSessionStatus::Playing)
                    .and_then(|s| s.ticket.clone());
                let response = ChannelCommandResponse {mode, session, directive};
                Self::disclose_command_on(tx, owner, &response).await?;
                if replay.is_none() {
                    write_receipt(owner, request.command_id, request_value, serde_json::to_value(&response)?, tx).await?;
                }
                return Ok(response);
            }
        }
        if let Some(response) = replay {
            let response: ChannelCommandResponse =
                serde_json::from_value(response)?;
            if response.mode != mode {
                return Err(conflict("channel_receipt_reconcile_required"));
            }
            Self::disclose_command_on(tx, owner, &response).await?;
            return Ok(response);
        }
        // Keep the claim's distinct identity in the receipt even though the
        // validated transition shares the cursor-preserving takeover reducer.
        let mut request = request;
        if let ChannelCommand::AcquireIdle { channel_id } = request.command {
            selection
                .require_idle(request.expected_mode_revision)
                .map_err(conflict)?;
            request.command = ChannelCommand::TakeOver { channel_id };
        }
        // Cross-kind ownership is released inside this same transaction; target
        // decoding remains kind-specific and no old observation is invented.
        if takeover
            && mode.revision == request.expected_mode_revision
            && let Some(previous) =
                mode.active_channel_id.filter(|id| Some(*id) != target)
        {
            self.release_personal_on(tx, owner, previous).await?;
        }
        let mut stored =
            if disposition == CompletionDisposition::RetainContinuation {
                let id = mode.active_channel_id.ok_or_else(not_found)?;
                vec![self.connected_finite_on(tx, owner, id).await?]
            } else {
                self.load_all(owner, Some(tx)).await?
            };
        // A revoked lineup cannot be disclosed, but its owner must still be
        // able to release playback using the existing reducer and CAS checks.
        let hidden_exit = self
            .load_revoked_exit_on(
                tx,
                owner,
                &mode,
                &request,
                source_version,
                &mut stored,
            )
            .await?;
        let target = match &request.command {
            ChannelCommand::Start { channel_id }
            | ChannelCommand::Resume { channel_id }
            | ChannelCommand::AcquireIdle { channel_id }
            | ChannelCommand::TakeOver { channel_id }
            | ChannelCommand::Switch { channel_id, .. } => Some(*channel_id),
            ChannelCommand::ResumeRetained { ticket } => {
                Some(ticket.channel_id)
            }
            _ => None,
        };
        if let Some(id) = target {
            let item = stored
                .iter_mut()
                .find(|c| c.definition.id == id)
                .ok_or_else(not_found)?;
            if item.definition.archived {
                return Err(conflict("archived channels cannot start"));
            }
            let adopts_source =
                matches!(&request.command, ChannelCommand::Start { .. })
                    && mode.active_channel_id != Some(id)
                    && (!item.session.has_started
                        || item.session.status
                            == ChannelSessionStatus::Exhausted
                        || (item.session.status
                            == ChannelSessionStatus::Paused
                            && item.session.lineup.definition_revision
                                != item.definition.revision));
            if adopts_source {
                let corpus = crate::database::repositories::collections::channel_source::corpus_on(tx, owner).await?;
                self.verify_collection_preview(
                    tx,
                    &corpus,
                    &item.definition.preview,
                    source_version,
                )
                .await?;
            }
            if matches!(&request.command, ChannelCommand::Start { .. })
                && mode.active_channel_id != Some(id)
                && matches!(
                    item.session.status,
                    ChannelSessionStatus::Paused
                        | ChannelSessionStatus::Exhausted
                )
                && item.session.lineup.definition_revision
                    != item.definition.revision
            {
                if request.expected_definition_revision
                    != Some(item.definition.revision)
                {
                    return Err(conflict(
                        "channel definition changed; review the updated lineup before starting",
                    ));
                }
                let old_revision = item.session.revision;
                item.session = new_channel_session(&item.definition);
                item.session.revision = old_revision;
            }
            // Availability is evaluated for the acknowledged ticket below. A
            // disappeared first/current entry becomes NeedsAttention with a
            // scoped Skip action instead of preventing recovery before Start.
        }
        if let ChannelCommand::Advance {
            ticket,
            reason: ChannelAdvanceReason::Unavailable,
            ..
        } = &request.command
        {
            if Self::is_available_on(tx, owner, ticket.media_id).await? {
                return Err(invalid("item is available; use explicit skip"));
            }
        }
        let mut sessions: Vec<_> =
            stored.iter().map(|c| c.session.clone()).collect();
        let mut transition = apply_channel_command_with_disposition(
            &mut mode,
            &mut sessions,
            &request,
            disposition,
        )
        .map_err(contract_error)?;
        // A newly unavailable next occurrence stays visible for explicit recovery.
        // Retain its scoped ticket for Skip, but do not instruct the engine to load it.
        if let Some(ticket) = transition.response.directive.clone() {
            if !Self::is_available_on(tx, owner, ticket.media_id).await? {
                if let Some(session) =
                    sessions.iter_mut().find(|s| s.id == ticket.session_id)
                {
                    session.status = ChannelSessionStatus::NeedsAttention;
                    transition.response.session = Some(session.clone());
                }
                transition.response.directive = None;
            }
        }
        let activity_skip = if let ChannelCommand::Advance {
            ticket,
            reason: ChannelAdvanceReason::UserSkip,
            ..
        }
        | ChannelCommand::NextItem { ticket, .. } =
            &request.command
        {
            let previous = stored
                .iter()
                .find(|item| item.session.id == ticket.session_id)
                .ok_or_else(not_found)?;
            Some(activity::finite_skip(tx, owner, previous, ticket).await?)
        } else {
            None
        };
        if let Some(observation) = &transition.watch_observation {
            let previous = stored
                .iter()
                .find(|c| c.session.id == observation.ticket.session_id)
                .ok_or_else(not_found)?;
            let corpus=crate::database::repositories::collections::channel_source::corpus_on(tx,owner).await?;
            PostgresWatchStatusRepository::lock_watch_account(tx, owner)
                .await?;
            let duration =
                observation.duration_ms.or(previous.session.duration_ms);
            // Local video reports use the normal edition lease and playback
            // receipts. Only advance the channel here. A second writer would
            // count one watch twice and lose the exact edition.
            if mixed_video::catalog_delivery(tx,owner,observation.ticket.media_id).await? {
                crate::database::repositories::watch_status::ledger::record_channel_playback_on(
                    tx,owner,observation.ticket.channel_id
                ).await?;
            } else if let Some(viewing) = crate::database::repositories::watch_status::ledger::finite_viewing_on(
                tx,&corpus,&previous.session,&observation.ticket,request.device_id
            ).await? {
                use crate::database::repositories::watch_status::ledger::{
                    ConfirmedObservation, observe_on,
                };
                let eof = matches!(
                    request.command,
                    ChannelCommand::Advance {
                        reason: ChannelAdvanceReason::Eof,
                        ..
                    }
                );
                observe_on(tx,&corpus,viewing,&ConfirmedObservation {device_id:request.device_id,delivery_id:observation.ticket.directive_id,server_generation:observation.ticket.server_generation,
                    local_engine_generation:observation.local_engine_generation,event_sequence:observation.event_sequence,position_ms:observation.position_ms,duration_ms:duration,
                    intent:if eof {crate::domain::watch::WatchObservationIntent::Eof}else if matches!(request.command,ChannelCommand::NextItem {..}|ChannelCommand::PreviousItem {..}) {crate::domain::watch::WatchObservationIntent::Skip}else{crate::domain::watch::WatchObservationIntent::Heartbeat}}).await?;
            } else {
                use crate::database::repositories::watch_status::ledger;
                ledger::record_channel_playback_on(
                    tx,
                    owner,
                    observation.ticket.channel_id,
                )
                .await?;
                if let Some(duration) = duration.filter(|d| {
                    *d > 0
                        && !matches!(
                            request.command,
                            ChannelCommand::NextItem { .. }
                                | ChannelCommand::PreviousItem { .. }
                        )
                }) {
                    let media_type = match observation.ticket.media_id {
                        MediaID::Movie(_) => VideoMediaType::Movie,
                        MediaID::Episode(_) => VideoMediaType::Episode,
                        _ => {
                            return Err(invalid(
                                "only concrete movies and episodes can report playback",
                            ));
                        }
                    };
                    ledger::channel_progress_on(tx, true).await?;
                    PostgresWatchStatusRepository::new(self.pool.clone())
                        .update_watch_progress_in_transaction(
                            tx,
                            owner,
                            &UpdateProgressRequest {
                                media_id: *observation
                                    .ticket
                                    .media_id
                                    .as_uuid(),
                                media_type,
                                position: observation.position_ms as f32
                                    / 1000.,
                                duration: duration as f32 / 1000.,
                                episode: None,
                                last_media_uuid: None,
                            },
                        )
                        .await?;
                    ledger::channel_progress_on(tx, false).await?;
                }
            }
        }
        if let Some(ticket) = &transition.response.directive {
            let session = sessions
                .iter()
                .find(|s| s.id == ticket.session_id)
                .ok_or_else(not_found)?;
            let corpus=crate::database::repositories::collections::channel_source::corpus_on(tx,owner).await?;
            PostgresWatchStatusRepository::lock_watch_account(tx, owner)
                .await?;
            if !mixed_video::catalog_delivery(tx, owner, ticket.media_id)
                .await?
            {
                crate::database::repositories::watch_status::ledger::finite_viewing_on(tx,&corpus,session,ticket,request.device_id).await?;
            }
        }
        for (item, session) in stored.iter_mut().zip(sessions) {
            if item.session != session {
                item.session = session;
                self.store(owner, item, tx).await?;
            }
        }
        let renderer = match &request.command {
            ChannelCommand::Checkpoint { observation }
            | ChannelCommand::Pause { observation } => {
                Some(presence::Renderer::observed(&observation.ticket, &mode))
            }
            ChannelCommand::ApplyUpcoming { .. } => selection.renderer,
            _ => transition
                .response
                .directive
                .as_ref()
                .map(presence::Renderer::opening),
        };
        presence::save(tx, owner, &mode, renderer).await?;
        if hidden_exit {
            transition.response.session = None;
        }
        write_receipt(
            owner,
            request.command_id,
            request_value,
            serde_json::to_value(&transition.response)?,
            tx,
        )
        .await?;
        if let Some(scope) = activity_skip {
            activity::append_skip_on(tx, owner, request.command_id, &scope)
                .await?;
        }
        Ok(transition.response)
    }

    /// Locked, permission-filtered context for companion server composition.
    pub(crate) async fn companion_context(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
    ) -> Result<(ChannelMode, ChannelSession)> {
        let mode = self.lock_mode(owner, tx).await?;
        if let Some(id) = mode.active_channel_id {
            if Self::personal_kind_on(tx, owner, id).await? {
                return Err(conflict(
                    "channel_personal_companion_upgrade_required",
                ));
            }
        }
        let stored = self.load_all(owner, Some(tx)).await?;
        let session = stored
            .into_iter()
            .find(|item| Some(item.definition.id) == mode.active_channel_id)
            .map(|item| item.session)
            .ok_or_else(not_found)?;
        Ok((mode, session))
    }

    /// Logout fences queued commands, including Start authorized before first mode entry.
    /// It creates an inactive tombstone when needed, without watch or playback side effects.
    pub async fn release_user(&self, owner: Uuid) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        self.release_user_in_transaction(&mut tx, owner).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Revoke one client device without disturbing another active client.
    /// Inactive state still receives a fence against previously authorized Start.
    pub async fn release_device_in_transaction(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        client_device_id: Uuid,
    ) -> Result<()> {
        let mode = self.lock_mode(owner, tx).await?;
        if mode
            .device_id
            .is_some_and(|active| active != client_device_id)
        {
            return Ok(());
        }
        self.release_user_in_transaction(tx, owner).await
    }

    pub async fn release_user_in_transaction(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
    ) -> Result<()> {
        let mut mode = self.lock_mode(owner, tx).await?;
        let mut stored = self.load_all(owner, Some(tx)).await?;
        if let Some(item) = stored
            .iter_mut()
            .find(|c| Some(c.definition.id) == mode.active_channel_id)
        {
            if item.session.status == ChannelSessionStatus::Playing {
                item.session.status = ChannelSessionStatus::Paused;
            }
            item.session.ticket = None;
            item.session.revision = item
                .session
                .revision
                .checked_add(1)
                .ok_or_else(|| conflict("session revision exhausted"))?;
            self.store(owner, item, tx).await?;
        }
        if let Some(id) = mode.active_channel_id {
            self.release_personal_on(tx, owner, id).await?;
        }
        mode.active_channel_id = None;
        mode.device_id = None;
        mode.generation = mode
            .generation
            .checked_add(1)
            .ok_or_else(|| conflict("channel generation exhausted"))?;
        mode.revision = mode
            .revision
            .checked_add(1)
            .ok_or_else(|| conflict("channel mode revision exhausted"))?;
        presence::save(tx, owner, &mode, None).await?;
        Ok(())
    }

    async fn lock_mode(
        &self,
        owner: Uuid,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<ChannelMode> {
        Ok(self.lock_selection(owner, tx).await?.mode)
    }

    async fn lock_selection(
        &self,
        owner: Uuid,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<presence::Selection> {
        // All channel writers use users → watch account → mode → authority.
        // Acquire this before any snapshot read, including preview/save/follow.
        PostgresWatchStatusRepository::lock_watch_account(tx, owner).await?;
        sqlx::query!("INSERT INTO channel_modes(owner_id,document) VALUES($1,$2) ON CONFLICT(owner_id) DO NOTHING" , owner, serde_json::to_value(ChannelMode::default())?).execute(&mut **tx).await?;
        let value: Value = sqlx::query_scalar!(
            "SELECT document FROM channel_modes WHERE owner_id=$1 FOR UPDATE",
            owner
        )
        .fetch_one(&mut **tx)
        .await?;
        Ok(serde_json::from_value(value)?)
    }
    async fn load_all(
        &self,
        owner: Uuid,
        tx: Option<&mut Transaction<'_, Postgres>>,
    ) -> Result<Vec<StoredChannel>> {
        let query = sqlx::query_scalar!(
            r#"SELECT document AS "document!" FROM readable_channels WHERE owner_id=$1 AND COALESCE(document->>'kind','finite')='finite' AND content_account_can_read_channel_preview($1, document->'definition'->'preview') AND content_account_can_read_entries($1, document->'session'->'lineup'->'entries') ORDER BY created_at,id"#,
            owner
        );
        let values = match tx {
            Some(tx) => query.fetch_all(&mut **tx).await?,
            None => query.fetch_all(&self.pool).await?,
        };
        values
            .into_iter()
            .map(|v| serde_json::from_value(v).map_err(Into::into))
            .collect()
    }
    async fn store(
        &self,
        owner: Uuid,
        stored: &StoredChannel,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<()> {
        Self::store_channel_document(
            tx,
            owner,
            stored.definition.id,
            stored.definition.revision,
            stored.session.lineup.id,
            serde_json::to_value(stored)?,
        )
        .await
    }

    /// The preview, immutable definition version, accepted lineup, and
    /// current channel are committed together for both media contracts.
    async fn store_channel_document(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        channel_id: Uuid,
        revision: u64,
        lineup_id: Uuid,
        document: Value,
    ) -> Result<()> {
        let definition =
            document.get("definition").ok_or_else(not_found)?.clone();
        let definition_revision = i64::try_from(revision)
            .map_err(|_| conflict("definition revision exhausted"))?;
        sqlx::query!("INSERT INTO channel_definition_versions(channel_id,revision,owner_id,document) VALUES($1,$2,$3,$4) ON CONFLICT(channel_id,revision,owner_id) DO NOTHING",
            channel_id, definition_revision, owner, definition).execute(&mut **tx).await?;
        let accepted_definition = sqlx::query_scalar!("SELECT document FROM channel_definition_versions WHERE channel_id=$1 AND revision=$2 AND owner_id=$3",
            channel_id, definition_revision, owner).fetch_optional(&mut **tx).await?;
        if accepted_definition.as_ref() != Some(&definition) {
            return Err(conflict(
                "immutable definition revision cannot change contents",
            ));
        }
        let lineup = document
            .pointer("/session/lineup")
            .ok_or_else(not_found)?
            .clone();
        sqlx::query!("INSERT INTO channel_lineups(id,owner_id,document) VALUES($1,$2,$3) ON CONFLICT(id) DO NOTHING",
            lineup_id, owner, lineup).execute(&mut **tx).await?;
        let accepted = sqlx::query_scalar!(
            "SELECT document FROM channel_lineups WHERE id=$1 AND owner_id=$2",
            lineup_id,
            owner
        )
        .fetch_optional(&mut **tx)
        .await?;
        if accepted.as_ref() != Some(&lineup) {
            return Err(conflict(
                "immutable lineup identity cannot be reused with different contents",
            ));
        }
        let refresh = sqlx::query_scalar!(
            r#"INSERT INTO channels(id,owner_id,document) VALUES($1,$2,$3)
               ON CONFLICT(owner_id,id) DO UPDATE SET document=EXCLUDED.document,updated_at=now()
               WHERE channels.published_by IS NULL OR
                 channels.document #>> '{definition,revision}'=EXCLUDED.document #>> '{definition,revision}'
               RETURNING (visibility<>'private' AND published_by IS NULL AND
                 viewer_template #>> '{definition,revision}' IS DISTINCT FROM document #>> '{definition,revision}') AS "refresh!""#,
            channel_id, owner, &document
        ).fetch_optional(&mut **tx).await?.ok_or_else(||conflict("channel_authority_changed"))?;
        if refresh {
            publication::refresh(tx, owner, channel_id, &document).await?;
        }
        Ok(())
    }
}
/// The normal advance takes only this indexed lookup; historical receipt scans
/// are reserved for a ticket which is no longer the current occurrence.
async fn ticket_is_current_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    channel: Uuid,
    ticket: Value,
) -> Result<bool> {
    Ok(sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM readable_channels WHERE owner_id=$1 AND id=$2 AND document #> '{session,ticket}'=$3) AS "current!""#, owner, channel, ticket).fetch_one(&mut **tx).await?)
}

/// An accepted advance is durable occurrence evidence even when a client
/// retries with a fresh command id and stale revisions. Match the entire issued
/// ticket and authenticated device, never a client-supplied occurrence alone.
async fn accepted_advance_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    pattern: Value,
) -> Result<bool> {
    Ok(sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM channel_receipts WHERE owner_id=$1 AND request @> $2 AND (request #>> '{personal_command,command,kind}' IN ('complete_item','skip_turn','next_item','previous_item') OR request #>> '{command,command,kind}' IN ('advance','next_item','previous_item'))) AS "accepted!""#, owner, pattern).fetch_one(&mut **tx).await?)
}

async fn receipt(
    owner: Uuid,
    id: Uuid,
    request: &Value,
    tx: &mut Transaction<'_, Postgres>,
) -> Result<Option<Value>> {
    let row = sqlx::query!(r#"SELECT r.request, CASE WHEN r.content_policy_revision = p.revision AND r.content_corpus_revision = s.corpus_revision THEN r.response END AS response FROM channel_receipts r JOIN account_content_policies p ON p.account_id = r.owner_id CROSS JOIN content_access_server s WHERE r.owner_id=$1 AND r.command_id=$2"#, owner, id).fetch_optional(&mut **tx).await?;
    match row {
        Some(row) => {
            if row.request != *request {
                return Err(conflict("channel_command_id_reused"));
            }
            let response = row.response.ok_or_else(|| {
                conflict("channel_receipt_reconcile_required")
            })?;
            publication::check_receipt(tx, owner, &response).await?;
            Ok(Some(response))
        }
        None => Ok(None),
    }
}
async fn write_receipt(
    owner: Uuid,
    id: Uuid,
    request: Value,
    response: Value,
    tx: &mut Transaction<'_, Postgres>,
) -> Result<()> {
    sqlx::query!(r#"INSERT INTO channel_receipts(owner_id,command_id,request,response,content_policy_revision,content_corpus_revision) SELECT $1,$2,$3,$4,p.revision,s.corpus_revision FROM account_content_policies p CROSS JOIN content_access_server s WHERE p.account_id=$1"#, owner, id, request, response).execute(&mut **tx).await?;
    Ok(())
}
fn invalid(message: &str) -> MediaError {
    MediaError::InvalidMedia(message.into())
}
fn conflict(message: &str) -> MediaError {
    MediaError::Conflict(message.into())
}
fn not_found() -> MediaError {
    MediaError::NotFound("channel not found".into())
}
fn seconds_ms(value: f32) -> u64 {
    (value.max(0.0) as f64 * 1000.0) as u64
}
fn contract_error(
    error: crate::application::channels::ChannelContractError,
) -> MediaError {
    use crate::application::channels::ChannelContractError::*;
    match error {
        Invalid(message) => invalid(&message),
        Conflict(message) => conflict(&message),
        NotFound(message) => MediaError::NotFound(message),
    }
}

fn library_scope(request: &ChannelPreviewRequest) -> Vec<Uuid> {
    let mut scope = vec![request.library_id.to_uuid()];
    scope.extend(request.additional_library_ids.iter().map(|id| id.to_uuid()));
    scope.sort();
    scope.dedup();
    scope
}
