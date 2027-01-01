//! Complete collection programming and negotiated acceptance; no playback reducer.
use super::*;
use crate::{
    application::lab_selection::canonical_hash,
    database::repositories::collections::channel_source::{
        ProgrammingMedia, corpus_on, media_on,
    },
    domain::content_access::AuthorizedCorpus,
};
use sqlx::PgConnection;
use std::{collections::BTreeSet, future::Future};

pub(super) fn negotiated(version: Option<u16>) -> Result<()> {
    if version != Some(COLLECTION_SOURCE_VERSION) {
        return Err(conflict("channel_source_upgrade_required"));
    }
    Ok(())
}
pub(super) fn negotiation_for(
    source: &ChannelSource,
    version: Option<u16>,
) -> Result<()> {
    if matches!(source, ChannelSource::Collection { .. }) {
        negotiated(version)?;
    } else if version.is_some_and(|v| v != COLLECTION_SOURCE_VERSION) {
        negotiated(version)?;
    }
    Ok(())
}

/// Check the sealed source without reading the collection's current members.
/// The directory also needs availability. Home only needs the evidence for
/// the saved, already-authorized preview and lineup.
pub(super) fn saved_collection(
    corpus: &AuthorizedCorpus,
    preview: &ChannelPreview,
) -> Result<Option<CollectionId>> {
    let ChannelSource::Collection { collection_id } = preview.request.source
    else {
        return Ok(None);
    };
    let Some(evidence) = &preview.collection_source else {
        return Err(conflict("channel_source_evidence_required"));
    };
    if evidence.version != COLLECTION_SOURCE_VERSION
        || !evidence.complete
        || evidence.collection_id != collection_id
        || evidence.owner_id != corpus.account_id()
        || evidence.server_id != corpus.server_id()
    {
        return Err(conflict("channel_source_evidence_required"));
    }
    Ok(Some(collection_id))
}

// This deadline is for uncommitted source work only. Never wrap the outer
// retry/COMMIT future: an elapsed deadline cannot prove COMMIT was rejected.
pub(super) async fn bounded<T>(
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::time::timeout(
        std::time::Duration::from_secs(SOURCE_TIMEOUT_SECS),
        future,
    )
    .await
    .map_err(|_| conflict("channel_source_timeout"))?
    .map_err(|error| match &error {
        MediaError::Database(sqlx::Error::Database(db))
            if db.code().as_deref() == Some("57014") =>
        {
            conflict("channel_source_timeout")
        }
        _ => error,
    })
}

impl PostgresChannelRepository {
    pub(super) async fn source_transaction(
        &self,
    ) -> Result<Transaction<'static, Postgres>> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        sqlx::query!("SET LOCAL statement_timeout = '5s'")
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }

    pub async fn collection_preview(
        &self,
        owner: Uuid,
        request: CollectionChannelPreviewRequest,
        version: Option<u16>,
    ) -> Result<ChannelPreview> {
        use super::super::transaction_retry::{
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
                    repository
                        .collection_preview_on(tx, owner, request, version)
                        .await
                })
            },
        )
        .await
    }

    async fn collection_preview_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        request: CollectionChannelPreviewRequest,
        version: Option<u16>,
    ) -> Result<ChannelPreview> {
        negotiated(version)?;
        bounded(async {

            self.lock_mode(owner, tx).await?;
            let corpus = corpus_on(tx, owner).await?;
            let preview = self.resolve_collection_preview(tx, &corpus, request).await?;
            sqlx::query!(
                "DELETE FROM channel_previews WHERE owner_id=$1 AND expires_at<now()",
                owner
            ).execute(&mut **tx).await?;
            let expires = chrono::DateTime::from_timestamp(preview.expires_at, 0)
                .ok_or_else(|| invalid("invalid preview expiry"))?;
            sqlx::query!(
                "INSERT INTO channel_previews(id,owner_id,document,expires_at) VALUES($1,$2,$3,$4)",
                preview.preview_id,
                owner,
                serde_json::to_value(&preview)?,
                expires
            ).execute(&mut **tx).await?;

            Ok(preview)
        }).await
    }

    async fn resolve_collection_preview(
        &self,
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        input: CollectionChannelPreviewRequest,
    ) -> Result<ChannelPreview> {
        if input.title.trim().is_empty()
            || input.title.len() > 200
            || input.policy.max_entries == 0
            || input.policy.max_entries as usize > CHANNEL_MAX_ENTRIES
        {
            return Err(invalid("invalid channel title or policy limit"));
        }
        let snapshot = PostgresCollectionRepository::new(self.pool.clone())
            .channel_source_on(connection, corpus, input.collection_id)
            .await?;
        if snapshot
            .members
            .iter()
            .any(|m| matches!(m.media_id, MediaID::Season(_)))
        {
            return Err(invalid("channel_source_season_unsupported"));
        }
        let ids = snapshot
            .members
            .iter()
            .map(|m| *m.media_id.as_uuid())
            .collect::<Vec<_>>();
        let logical_media = media_on(connection, corpus, &ids).await?;
        let mut libraries = logical_media
            .iter()
            .map(|m| m.library_id)
            .collect::<BTreeSet<_>>();
        if libraries.is_empty() {
            let anchor = snapshot
                .library_id
                .or_else(|| corpus.library_ids().first().copied())
                .ok_or_else(|| {
                    MediaError::NotFound("channel_source_unavailable".into())
                })?;
            libraries.insert(anchor);
        }
        if libraries.len() > MAX_SOURCE_LIBRARIES {
            return Err(conflict("channel_source_too_large"));
        }
        let series = snapshot
            .members
            .iter()
            .filter_map(|m| {
                if let MediaID::Series(id) = m.media_id {
                    Some(id.0)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        let authorized = corpus
            .library_ids()
            .iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        let sentinel = MAX_SOURCE_EXPANSION as i64 + 1;
        let expansion=sqlx::query!(r#"SELECT er.series_id,er.id FROM episode_references er
            JOIN series s ON s.id=er.series_id JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id
            LEFT JOIN user_watch_progress wp ON wp.user_id=$2 AND wp.media_uuid=er.id AND wp.media_type=3
            LEFT JOIN ferrex.profile_ranks($2) ranked ON ranked.id=er.id
            WHERE er.series_id=ANY($1) AND s.library_id=ANY($3) AND coalesce(ranked.included,er.season_number>0) AND mf.is_available AND mf.tombstoned_at IS NULL
            AND NOT EXISTS(SELECT 1 FROM ferrex.completed_watch_titles c WHERE c.user_id=$2 AND c.media_uuid=er.id AND c.media_type=3)
            AND NOT EXISTS(SELECT 1 FROM ferrex.visible_episode_state es WHERE es.user_id=$2 AND es.tmdb_series_id=er.tmdb_series_id
                AND es.season_number=er.season_number AND es.episode_number=er.episode_number AND es.is_completed)
            ORDER BY er.series_id,(COALESCE(wp.position,0)>0) DESC,ranked.priority NULLS LAST,er.season_number,er.episode_number,er.id LIMIT $4"#,
            &series,corpus.account_id(),&authorized,sentinel).fetch_all(&mut *connection).await?;
        if expansion.len() > MAX_SOURCE_EXPANSION {
            return Err(conflict("channel_source_too_large"));
        }
        let local = super::mixed_video::expand(
            connection,
            corpus.account_id(),
            &series,
            &authorized,
            MAX_SOURCE_EXPANSION + 1 - expansion.len(),
        )
        .await?;
        if expansion.len() + local.len() > MAX_SOURCE_EXPANSION {
            return Err(conflict("channel_source_too_large"));
        }
        let concrete_ids = expansion
            .iter()
            .map(|e| e.id)
            .chain(local.iter().map(|(_, id)| *id.as_uuid()))
            .collect::<Vec<_>>();
        let concrete_media =
            media_on(connection, corpus, &concrete_ids).await?;
        let lookup = logical_media
            .into_iter()
            .chain(concrete_media)
            .map(|m| (m.media_id, m))
            .collect::<HashMap<_, _>>();
        let mut by_series: HashMap<Uuid, Vec<MediaID>> = HashMap::new();
        for (parent, id) in local {
            by_series.entry(parent).or_default().push(id);
        }
        for row in expansion {
            by_series
                .entry(row.series_id)
                .or_default()
                .push(MediaID::Episode(EpisodeID(row.id)));
        }
        let mut groups = Vec::with_capacity(snapshot.members.len());
        let mut complete = Vec::new();
        for member in &snapshot.members {
            let ids = match member.media_id {
                MediaID::Series(id) => {
                    by_series.get(&id.0).cloned().unwrap_or_default()
                }
                id => vec![id],
            };
            let mut group = Vec::new();
            for id in ids {
                if let Some(media) = lookup.get(&id) {
                    if complete.len() == MAX_SOURCE_EXPANSION {
                        return Err(conflict("channel_source_too_large"));
                    }
                    complete.push((
                        member.position,
                        member.media_id,
                        media.clone(),
                    ));
                    if media.available {
                        group.push(media.clone());
                    }
                }
            }
            groups.push((member.media_id, group));
        }
        let mut selected: Vec<(MediaID, ProgrammingMedia)> = Vec::new();
        let mut seen = HashSet::new();
        let rounds = groups
            .iter()
            .map(|(_, items)| items.len())
            .max()
            .unwrap_or(0);
        'select: for round in 0..rounds {
            for (source, items) in &groups {
                if let Some(item) = items.get(round) {
                    if seen.insert(item.media_id) {
                        selected.push((*source, item.clone()));
                        if selected.len() == input.policy.max_entries as usize {
                            break 'select;
                        }
                    }
                }
            }
        }
        let libraries = libraries.into_iter().collect::<Vec<_>>();
        let evidence = CollectionSourceEvidence {
            version: COLLECTION_SOURCE_VERSION,
            server_id: corpus.server_id(),
            owner_id: corpus.account_id(),
            collection_id: snapshot.collection_id,
            definition_revision: snapshot.definition_revision,
            kind: snapshot.kind,
            rule_hash: snapshot.rule_hash,
            published_revision: snapshot.published_revision,
            policy_revision: corpus.policy_revision(),
            corpus_revision: corpus.corpus_revision(),
            libraries: libraries.clone(),
            logical_count: snapshot.members.len() as u32,
            logical_hash: canonical_hash(&(1, &snapshot.members))?,
            expanded_count: complete.len() as u32,
            expansion_hash: canonical_hash(&(1, &complete))?,
            programming_hash: canonical_hash(&(1, &input.policy, &selected))?,
            expansion_version: 1,
            complete: true,
            evaluated_at: Utc::now().timestamp(),
        };
        let entries = selected
            .into_iter()
            .map(|(source, item)| ChannelEntry {
                occurrence_id: Uuid::now_v7(),
                media_id: item.media_id,
                title: item.title,
                duration_ms: item.duration_ms,
                resume_position_ms: item.resume_position_ms,
                source_media_id: source,
                locked: false,
            })
            .collect::<Vec<_>>();
        let request = ChannelPreviewRequest {
            title: input.title,
            library_id: libraries[0],
            additional_library_ids: libraries[1..].to_vec(),
            source: ChannelSource::Collection {
                collection_id: input.collection_id,
            },
            policy: input.policy,
        };
        let content_hash=channel_content_hash(&json!({"schema_version":CHANNEL_SCHEMA_VERSION,"request":request,
            "lineup_hash":channel_lineup_hash(&entries).map_err(contract_error)?,"collection_source":evidence})).map_err(contract_error)?;
        let warnings = if entries.is_empty() {
            vec!["This channel has no playable entries.".into()]
        } else {
            vec![]
        };
        Ok(ChannelPreview {
            preview_id: Uuid::now_v7(),
            schema_version: CHANNEL_SCHEMA_VERSION,
            expires_at: (Utc::now() + Duration::minutes(30)).timestamp(),
            content_hash,
            request,
            entries,
            warnings,
            authoring_provenance: None,
            collection_source: Some(evidence),
        })
    }

    pub(super) async fn verify_collection_preview(
        &self,
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        preview: &ChannelPreview,
        version: Option<u16>,
    ) -> Result<()> {
        negotiation_for(&preview.request.source, version)?;
        let ChannelSource::Collection { collection_id } =
            preview.request.source
        else {
            return Ok(());
        };
        let old = preview
            .collection_source
            .as_ref()
            .filter(|e| {
                e.version == COLLECTION_SOURCE_VERSION
                    && e.complete
                    && e.collection_id == collection_id
                    && e.owner_id == corpus.account_id()
                    && e.server_id == corpus.server_id()
            })
            .ok_or_else(|| conflict("channel_source_evidence_required"))?;
        if old.policy_revision != corpus.policy_revision()
            || old.corpus_revision != corpus.corpus_revision()
        {
            return Err(conflict("channel_authority_changed"));
        }
        let fresh = self
            .resolve_collection_preview(
                connection,
                corpus,
                CollectionChannelPreviewRequest {
                    title: preview.request.title.clone(),
                    collection_id,
                    policy: preview.request.policy.clone(),
                },
            )
            .await?;
        if !old.same_observation(
            fresh.collection_source.as_ref().expect("resolved evidence"),
        ) {
            return Err(conflict("channel_source_changed"));
        }
        Ok(())
    }
}

impl PostgresChannelRepository {
    pub async fn list_qualified(
        &self,
        owner: Uuid,
        version: Option<u16>,
    ) -> Result<Vec<ChannelDefinition>> {
        use super::super::transaction_retry::{
            TransactionIsolation, retry_transaction,
        };
        retry_transaction(
            &self.pool,
            TransactionIsolation::RepeatableRead,
            "channel_retry",
            |tx| {
                let repository = self.clone();
                Box::pin(async move {
                    repository.list_qualified_on(tx, owner, version).await
                })
            },
        )
        .await
    }

    async fn list_qualified_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        version: Option<u16>,
    ) -> Result<Vec<ChannelDefinition>> {
        if version.is_some() {
            negotiated(version)?;
        }
        bounded(async {
            let corpus = corpus_on(tx, owner).await?;
            let stored = self.load_all(owner, Some(tx)).await?;
            let mut result = Vec::with_capacity(stored.len());
            for item in stored {
                result.push(
                    self.disclose_definition_on(
                        tx,
                        &corpus,
                        item.definition,
                        version,
                    )
                    .await?,
                );
            }

            Ok(result)
        })
        .await
    }
    pub async fn get_qualified(
        &self,
        owner: Uuid,
        id: Uuid,
        version: Option<u16>,
    ) -> Result<ChannelDefinition> {
        use super::super::transaction_retry::{
            TransactionIsolation, retry_transaction,
        };
        retry_transaction(
            &self.pool,
            TransactionIsolation::RepeatableRead,
            "channel_retry",
            |tx| {
                let repository = self.clone();
                Box::pin(async move {
                    repository.get_qualified_on(tx, owner, id, version).await
                })
            },
        )
        .await
    }

    async fn get_qualified_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        id: Uuid,
        version: Option<u16>,
    ) -> Result<ChannelDefinition> {
        if version.is_some() {
            negotiated(version)?;
        }
        bounded(async {
            let corpus = corpus_on(tx, owner).await?;
            let item = self
                .load_all(owner, Some(tx))
                .await?
                .into_iter()
                .find(|c| c.definition.id == id)
                .ok_or_else(not_found)?;
            let definition = self
                .disclose_definition_on(tx, &corpus, item.definition, version)
                .await?;

            Ok(definition)
        })
        .await
    }
    pub async fn save_qualified(
        &self,
        owner: Uuid,
        request: SaveChannelRequest,
        version: Option<u16>,
    ) -> Result<ChannelDefinition> {
        if version.is_some() {
            negotiated(version)?;
        }
        self.save_inner(
            owner,
            None,
            request.preview_id,
            request.command_id,
            None,
            json!({"save":request}),
            version,
        )
        .await
    }
    pub async fn update_qualified(
        &self,
        owner: Uuid,
        id: Uuid,
        request: UpdateChannelRequest,
        version: Option<u16>,
    ) -> Result<ChannelDefinition> {
        if version.is_some() {
            negotiated(version)?;
        }
        self.save_inner(
            owner,
            Some(id),
            request.preview_id,
            request.command_id,
            Some(request.expected_revision),
            json!({"update":request,"id":id}),
            version,
        )
        .await
    }
    pub async fn command_qualified(
        &self,
        owner: Uuid,
        request: ChannelCommandRequest,
        version: Option<u16>,
    ) -> Result<ChannelCommandResponse> {
        if version.is_some() {
            negotiated(version)?;
        }
        use super::super::transaction_retry::{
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
                    repository
                        .command_with_source_in_transaction(
                            tx, owner, request, version,
                        )
                        .await
                })
            },
        )
        .await
    }
    pub(super) async fn disclose_definition_on(
        &self,
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        mut definition: ChannelDefinition,
        version: Option<u16>,
    ) -> Result<ChannelDefinition> {
        negotiation_for(&definition.preview.request.source, version)?;
        let value = serde_json::to_value(&definition.preview)?;
        let allowed = sqlx::query_scalar!(
            r#"SELECT EXISTS(SELECT 1 FROM readable_channels WHERE id=$1 AND owner_id=$2)
            AND content_account_can_read_channel_preview($2,$3) AS "allowed!""#,
            definition.id,
            corpus.account_id(),
            value
        )
        .fetch_one(&mut *connection)
        .await?;
        if !allowed {
            return Err(not_found());
        }
        if let Some(collection_id) =
            saved_collection(corpus, &definition.preview)?
        {
            let libraries = corpus
                .library_ids()
                .iter()
                .map(|id| id.0)
                .collect::<Vec<_>>();
            let available = sqlx::query_scalar!(
                r#"SELECT EXISTS(SELECT 1 FROM collection_definitions
                WHERE id=$1 AND owner_type='user' AND collection_visible_to(collection_definitions,$2) AND kind<>'system'
                AND archived_at IS NULL AND deleted_at IS NULL AND (library_id IS NULL OR library_id=ANY($3))) AS "available!""#,
                collection_id.0,
                corpus.account_id(),
                &libraries
            ).fetch_one(&mut *connection).await?;
            definition.collection_source_state = Some(if available {
                CollectionSourceState::Available
            } else {
                CollectionSourceState::Unavailable
            });
        }
        Ok(definition)
    }
    pub(super) async fn require_available_on(
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        entries: &[ChannelEntry],
    ) -> Result<()> {
        let ids = entries
            .iter()
            .map(|e| *e.media_id.as_uuid())
            .collect::<Vec<_>>();
        let current = media_on(connection, corpus, &ids).await?;
        if entries.iter().any(|e| {
            !current
                .iter()
                .any(|m| m.media_id == e.media_id && m.available)
        }) {
            return Err(conflict(
                "lineup contains unavailable media; refresh preview or skip unavailable item",
            ));
        }
        Ok(())
    }
    pub(super) async fn is_available_on(
        connection: &mut PgConnection,
        owner: Uuid,
        id: MediaID,
    ) -> Result<bool> {
        let corpus = corpus_on(connection, owner).await?;
        Ok(media_on(connection, &corpus, &[*id.as_uuid()])
            .await?
            .iter()
            .any(|m| m.media_id == id && m.available))
    }
}

impl PostgresChannelRepository {
    /// Owner metadata lifecycle remains available even when media/source access
    /// prevents full definition disclosure. No collection evaluation is required.
    pub async fn archive_qualified(
        &self,
        owner: Uuid,
        id: Uuid,
        request: ArchiveChannelRequest,
        version: Option<u16>,
    ) -> Result<CollectionChannelArchiveReceipt> {
        use super::super::transaction_retry::{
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
                    repository
                        .archive_qualified_on(tx, owner, id, request, version)
                        .await
                })
            },
        )
        .await
    }

    async fn archive_qualified_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        id: Uuid,
        request: ArchiveChannelRequest,
        version: Option<u16>,
    ) -> Result<CollectionChannelArchiveReceipt> {
        negotiated(version)?;
        bounded(async {

            let mode = self.lock_mode(owner, tx).await?;
            if mode.active_channel_id == Some(id) {
                return Err(conflict("exit this channel before archiving it"));
            }
            let value = sqlx::query_scalar!(
                "SELECT document FROM channels WHERE id=$1 AND owner_id=$2 AND published_by IS NULL FOR UPDATE",
                id,
                owner
            ).fetch_optional(&mut **tx).await?.ok_or_else(not_found)?;
            let mut stored: StoredChannel = serde_json::from_value(value)?;
            if stored.definition.revision != request.expected_revision {
                return Err(conflict("channel revision changed"));
            }
            stored.definition.archived = request.archived;
            stored.definition.revision = stored.definition.revision.checked_add(1)
                .ok_or_else(|| conflict("channel revision exhausted"))?;
            self.store(owner, &stored, tx).await?;
            let acknowledgement = CollectionChannelArchiveReceipt {
                channel_id: id,
                revision: stored.definition.revision,
                archived: stored.definition.archived,
            };

            Ok(acknowledgement)
        }).await
    }
    /// Load only the active owner's hidden session for observation-free Exit.
    /// The ordinary reducer retains device, generation and revision fencing;
    /// the caller removes the hidden session from the persisted acknowledgement.
    pub(super) async fn load_revoked_exit_on(
        &self,
        connection: &mut PgConnection,
        owner: Uuid,
        mode: &ChannelMode,
        request: &ChannelCommandRequest,
        version: Option<u16>,
        stored: &mut Vec<StoredChannel>,
    ) -> Result<bool> {
        let Some(id) = mode.active_channel_id else {
            return Ok(false);
        };
        if version != Some(COLLECTION_SOURCE_VERSION)
            || !matches!(
                request.command,
                ChannelCommand::Exit { observation: None }
            )
            || stored.iter().any(|item| item.definition.id == id)
        {
            return Ok(false);
        }
        let value = sqlx::query_scalar!(
            "SELECT document FROM channels WHERE id=$1 AND owner_id=$2 FOR UPDATE",
            id,
            owner
        )
        .fetch_optional(connection)
        .await?
        .ok_or_else(not_found)?;
        stored.push(serde_json::from_value(value)?);
        Ok(true)
    }

    pub(super) async fn disclose_command_on(
        connection: &mut PgConnection,
        owner: Uuid,
        response: &ChannelCommandResponse,
    ) -> Result<()> {
        if let Some(session) = &response.session {
            let entries = serde_json::to_value(&session.lineup.entries)?;
            let allowed = sqlx::query_scalar!(
                r#"SELECT content_account_can_read_entries($1,$2) AS "allowed!""#,
                owner,
                entries
            ).fetch_one(&mut *connection).await?;
            if !allowed {
                return Err(conflict("channel_authority_changed"));
            }
        }
        Ok(())
    }
}
