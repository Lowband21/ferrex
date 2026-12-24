//! Home overlays, scoped rule evaluation and atomic detached-copy persistence.
use super::{
    channels::PostgresChannelRepository,
    collection_rule_evaluator::DynamicCollectionEvaluator,
    collections::PostgresCollectionRepository,
};
use crate::{
    api::types::{
        collections::*,
        home::*,
        system_collections::{
            SYSTEM_DISCOVERY_GENERATOR, SystemCollectionDefinition,
        },
    },
    application::lab_selection::canonical_hash,
    database::repository_ports::collections::{
        CollectionRepository, CollectionSourceSnapshot,
    },
    domain::{
        content_access::AuthorizedCorpus,
        home::{
            CHANNELS_ROW, CONTINUE_WATCHING, HomeCatalog,
            MAX_ATTACHED_COLLECTIONS, MAX_HOME_ROWS, MAX_SOURCE_HOME_ROWS,
            attached_collection, collection_row_key,
        },
    },
    error::MediaError,
    types::{LibraryId, MediaID, MovieID, SeriesID, ids::MovieBatchId},
};
use serde_json::json;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use uuid::Uuid;
#[derive(Debug, thiserror::Error)]
pub enum HomeError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0}")]
    Conflict(&'static str),
    #[error("home_not_found")]
    NotFound,
    #[error("home_storage_unavailable")]
    Database(#[from] sqlx::Error),
    #[error("home_storage_invalid")]
    Json(#[from] serde_json::Error),
    #[error("home_operation_unavailable")]
    Core(#[from] MediaError),
}
pub type Result<T> = std::result::Result<T, HomeError>;
pub type HomeSourceLayout = (
    i64,
    Vec<HomePreference>,
    HomeSuggestionEnrollment,
    String,
    Option<HomeChannelsConfigV1>,
    bool,
    HomeChannelsConfigStateV1,
);

/// Display data and recent playback resolved once under the same access check
/// as the configured shelf. Timestamps are server-only ordering inputs.
#[derive(Debug, Default)]
pub struct HomeChannelRead {
    pub shelf: Vec<HomeChannelSlot>,
    pub recent: Vec<(i64, HomeChannelSlot)>,
}

#[derive(Debug, Clone)]
pub struct HomeRepository {
    pool: PgPool,
    catalog: Arc<HomeCatalog>,
}
fn version(v: u32) -> Result<()> {
    if v != 1 {
        return Err(HomeError::Invalid("home_unsupported_version"));
    }
    Ok(())
}
impl HomeRepository {
    pub fn new(pool: PgPool, catalog: Arc<HomeCatalog>) -> Self {
        Self { pool, catalog }
    }
    pub fn catalog(&self) -> &HomeCatalog {
        &self.catalog
    }
    async fn begin(
        &self,
        c: &AuthorizedCorpus,
    ) -> Result<Transaction<'_, Postgres>> {
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query!(
            "SELECT p.revision, s.corpus_revision, s.server_id FROM account_content_policies p JOIN users u ON u.id=p.account_id CROSS JOIN content_access_server s WHERE p.account_id=$1 AND u.is_active FOR SHARE OF p,u,s",
            c.account_id(),
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(HomeError::NotFound)?;
        if row.server_id != c.server_id()
            || row.revision != c.policy_revision()
            || row.corpus_revision != c.corpus_revision()
        {
            return Err(HomeError::Conflict("home_authority_changed"));
        }
        Ok(tx)
    }
    async fn scope(
        tx: &mut PgConnection,
        c: &AuthorizedCorpus,
    ) -> Result<(i64, Vec<HomePreference>, HomeSuggestionEnrollment)> {
        sqlx::query!(
            "INSERT INTO native_home_preferences(server_id,account_id) VALUES($1,$2) ON CONFLICT DO NOTHING",
            c.server_id(),
            c.account_id(),
        )
        .execute(&mut *tx)
        .await?;
        let row = sqlx::query!(
            "SELECT revision,rows,suggestion_enrollment FROM native_home_preferences WHERE server_id=$1 AND account_id=$2 FOR UPDATE",
            c.server_id(),
            c.account_id(),
        )
        .fetch_one(tx)
        .await?;
        Ok((
            row.revision,
            serde_json::from_value(row.rows)?,
            serde_json::from_value(serde_json::Value::String(
                row.suggestion_enrollment,
            ))?,
        ))
    }
    pub async fn preferences(
        &self,
        c: &AuthorizedCorpus,
    ) -> Result<(i64, Vec<HomePreference>)> {
        let (revision, rows, _) = self.snapshot(c).await?;
        Ok((revision, rows))
    }
    pub async fn snapshot(
        &self,
        c: &AuthorizedCorpus,
    ) -> Result<(i64, Vec<HomePreference>, HomeSuggestionEnrollment)> {
        let mut tx = self.begin(c).await?;
        let (revision, rows, enrollment) = Self::scope(&mut tx, c).await?;
        tx.commit().await?;
        Ok((revision, self.catalog.preferences(&rows), enrollment))
    }
    async fn channels_on(
        tx: &mut PgConnection,
        c: &AuthorizedCorpus,
    ) -> Result<Option<HomeChannelsConfigV1>> {
        let value: serde_json::Value = sqlx::query_scalar!(
            "SELECT source_config FROM native_home_preferences WHERE server_id=$1 AND account_id=$2",
            c.server_id(), c.account_id(),
        ).fetch_one(tx).await?;
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Sources {
            channels: Option<HomeChannelsConfigV1>,
        }
        let sources: Sources = serde_json::from_value(value)?;
        if let Some(config) = &sources.channels {
            if config.version != 1 || !valid_channel_ids(&config.channel_ids) {
                return Err(HomeError::Invalid("home_invalid_source_config"));
            }
        }
        Ok(sources.channels)
    }

    /// Source-aware display snapshot, retained for existing consumers.
    pub async fn snapshot_sources(
        &self,
        c: &AuthorizedCorpus,
    ) -> Result<(
        i64,
        Vec<HomePreference>,
        HomeSuggestionEnrollment,
        String,
        Option<HomeChannelsConfigV1>,
        bool,
    )> {
        let (
            revision,
            rows,
            enrollment,
            catalog_revision,
            channels,
            retained,
            _,
        ) = self.snapshot_sources_with_management(c).await?;
        Ok((
            revision,
            rows,
            enrollment,
            catalog_revision,
            channels,
            retained,
        ))
    }

    /// Same owner transaction: complete opaque management config and filtered display IDs.
    pub async fn snapshot_sources_with_management(
        &self,
        c: &AuthorizedCorpus,
    ) -> Result<HomeSourceLayout> {
        Ok(self.snapshot_for_display(c, false).await?.0)
    }

    pub async fn snapshot_for_display(
        &self,
        c: &AuthorizedCorpus,
        resume: bool,
    ) -> Result<(HomeSourceLayout, HomeChannelRead)> {
        let mut tx = self.begin(c).await?;
        let (revision, rows, enrollment) = Self::scope(&mut tx, c).await?;
        let mut channels = Self::channels_on(&mut tx, c).await?;
        let catalog_revision =
            self.catalog.revision_for_sources(&rows, channels.as_ref());
        let management = management_state(channels.as_ref());
        let configured = channels.is_some();
        let retained_nonempty =
            channels.as_ref().is_some_and(|c| !c.channel_ids.is_empty());
        let rows = self.catalog.preferences_with_channels(&rows, configured);
        let visible =
            |key: &str| rows.iter().any(|r| !r.hidden && r.row_key == key);
        let mut display = self
            .channel_display_on(
                &mut tx,
                c,
                // A hidden shelf has no display work. Its complete selection
                // is already preserved in the separate management config.
                if resume && !visible(CHANNELS_ROW) {
                    &[]
                } else {
                    channels.as_ref().map_or(&[], |s| s.channel_ids.as_slice())
                },
                resume && visible(CONTINUE_WATCHING),
            )
            .await?;
        if let Some(config) = &mut channels {
            config.channel_ids =
                display.shelf.iter().map(|slot| slot.channel_id).collect();
        }
        if !resume || !visible(CHANNELS_ROW) {
            display.shelf.clear();
        }
        tx.commit().await?;
        Ok((
            (
                revision,
                rows,
                enrollment,
                catalog_revision,
                channels,
                retained_nonempty,
                management,
            ),
            display,
        ))
    }

    /// Recent playback is independent of the owner's optional Channels shelf.
    pub async fn continue_channel_ids(
        &self,
        c: &AuthorizedCorpus,
    ) -> Result<Vec<Uuid>> {
        let mut tx = self.begin(c).await?;
        let display = self.channel_display_on(&mut tx, c, &[], true).await?;
        tx.commit().await?;
        Ok(display
            .recent
            .into_iter()
            .map(|(_, s)| s.channel_id)
            .collect())
    }

    async fn channel_display_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        c: &AuthorizedCorpus,
        saved: &[Uuid],
        resume: bool,
    ) -> Result<HomeChannelRead> {
        const RESUME_MAX: usize = 10;
        let recent = if resume {
            sqlx::query!(
                r#"SELECT id AS "id!", last_watched_ms AS "watched!" FROM readable_channels
                   WHERE owner_id=$1 AND last_watched_ms IS NOT NULL AND NOT personal_archived
                     AND NOT COALESCE((document->'definition'->>'archived')::boolean,false)
                     AND COALESCE(document->'session'->>'status','') <> 'exhausted'
                   ORDER BY last_watched_ms DESC, id LIMIT 100"#,
                c.account_id()
            ).fetch_all(&mut **tx).await?
        } else {
            Vec::new()
        };
        let repository = PostgresChannelRepository::new(self.pool.clone());
        let mut seen = HashSet::new();
        let mut allowed = HashMap::new();
        // Resolve overlapping rows once. Stop after filling the bounded
        // Resume window, even when the user has a long playback history.
        let candidates = saved
            .iter()
            .copied()
            .chain(recent.iter().map(|r| r.id))
            .filter(|id| seen.insert(*id))
            .collect::<Vec<_>>();
        let mut checked = HashSet::new();
        for batch in candidates
            .chunks(crate::api::types::channels::HOME_CHANNEL_SUMMARIES_MAX)
        {
            let slots =
                repository.authorized_channel_slots_on(tx, c, batch).await?;
            allowed
                .extend(slots.into_iter().map(|slot| (slot.channel_id, slot)));
            checked.extend(batch.iter().copied());
            if checked.len() >= saved.len()
                && recent
                    .iter()
                    .take_while(|r| checked.contains(&r.id))
                    .filter(|r| allowed.contains_key(&r.id))
                    .count()
                    >= RESUME_MAX
            {
                break;
            }
        }
        Ok(HomeChannelRead {
            shelf: saved
                .iter()
                .filter_map(|id| allowed.get(id).cloned())
                .collect(),
            recent: recent
                .into_iter()
                .filter_map(|r| Some((r.watched, allowed.remove(&r.id)?)))
                .take(RESUME_MAX)
                .collect(),
        })
    }

    /// Optional art only for the final, distinct slots. The image query
    /// checks its own access and the route rechecks authority before sending.
    pub async fn attach_channel_art(
        &self,
        c: &AuthorizedCorpus,
        slots: &mut [HomeChannelSlot],
    ) -> Result<()> {
        use crate::api::types::artwork::{
            ArtworkImageCategory, ArtworkImageSource, ArtworkVariant,
        };
        use ferrex_model::{ImageSize, image::ImageVariant};
        let ids: Vec<_> = slots.iter().map(|slot| slot.channel_id).collect();
        let rows = sqlx::query_file!(
            "src/database/repositories/home/channel_art.sql",
            c.account_id(),
            &ids
        )
        .fetch_all(&self.pool)
        .await?;
        let mut slots: HashMap<_, _> = slots
            .iter_mut()
            .map(|slot| (slot.channel_id, slot))
            .collect();
        for row in rows {
            let Some(slot) = slots.get_mut(&row.id) else {
                continue;
            };
            let Ok(mut value) =
                serde_json::from_value::<ArtworkVariant>(row.art)
            else {
                continue;
            };
            if !value.crop.is_valid() || value.iid.is_nil() {
                continue;
            }
            value.image_source = Some(if row.attached {
                ArtworkImageSource::AttachedBlob
            } else if let Some(variant) = row.variant {
                ArtworkImageSource::Catalog {
                    category: ArtworkImageCategory::from_size(
                        ImageSize::original_unknown(variant),
                    ),
                }
            } else {
                continue;
            });
            if row.wide {
                slot.backdrop = Some(value);
            } else {
                slot.poster = Some(value);
            }
        }
        Ok(())
    }

    async fn authorized_channels_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        c: &AuthorizedCorpus,
        ids: &[Uuid],
    ) -> Result<Vec<Uuid>> {
        let repository = PostgresChannelRepository::new(self.pool.clone());
        let mut authorized = Vec::new();
        for batch in ids.chunks(20) {
            authorized.extend(
                repository
                    .authorized_channel_ids_in_transaction(tx, c, batch)
                    .await?,
            );
        }
        Ok(authorized)
    }

    pub async fn layout_sources(
        &self,
        c: &AuthorizedCorpus,
        request: HomeLayoutRequestV2,
    ) -> Result<HomeLayoutResponse> {
        let hash = canonical_hash(&("home_layout_sources_v2", &request))?;
        let command = HomeLayoutRequest {
            schema_version: request.schema_version,
            mutation_id: request.mutation_id,
            expected_revision: request.expected_revision,
            expected_catalog_revision: request.expected_catalog_revision,
            rows: request.rows,
            suggestion_action: request.suggestion_action,
        };
        self.mutate(c, command, hash, None, Some(request.channels))
            .await
    }

    pub async fn layout(
        &self,
        c: &AuthorizedCorpus,
        r: HomeLayoutRequest,
    ) -> Result<HomeLayoutResponse> {
        let hash = canonical_hash(&r)?;
        self.mutate(c, r, hash, None, None).await
    }
    pub async fn attach(
        &self,
        c: &AuthorizedCorpus,
        r: HomeAttachRequest,
    ) -> Result<HomeSourceMutationResponse> {
        let hash = canonical_hash(&("home_attach_v1", &r))?;
        let id = r.collection_id;
        let channels =
            (r.schema_version == 2).then_some(HomeChannelsChangeV1::Keep);
        let layout = self
            .mutate(
                c,
                HomeLayoutRequest {
                    schema_version: r.schema_version,
                    mutation_id: r.mutation_id,
                    expected_revision: r.expected_revision,
                    expected_catalog_revision: r.expected_catalog_revision,
                    rows: r.rows,
                    suggestion_action: Some(HomeSuggestionAction::SaveChoices),
                },
                hash,
                Some((id, true)),
                channels,
            )
            .await?;
        Ok(HomeSourceMutationResponse {
            schema_version: 1,
            collection_id: id,
            source_present: layout
                .rows
                .iter()
                .any(|p| p.row_key == collection_row_key(id)),
            layout,
        })
    }
    pub async fn detach(
        &self,
        c: &AuthorizedCorpus,
        r: HomeDetachRequest,
    ) -> Result<HomeSourceMutationResponse> {
        let hash = canonical_hash(&("home_detach_v1", &r))?;
        let id = r.collection_id;
        let channels =
            (r.schema_version == 2).then_some(HomeChannelsChangeV1::Keep);
        let layout = self
            .mutate(
                c,
                HomeLayoutRequest {
                    schema_version: r.schema_version,
                    mutation_id: r.mutation_id,
                    expected_revision: r.expected_revision,
                    expected_catalog_revision: r.expected_catalog_revision,
                    rows: vec![],
                    suggestion_action: None,
                },
                hash,
                Some((id, false)),
                channels,
            )
            .await?;
        Ok(HomeSourceMutationResponse {
            schema_version: 1,
            collection_id: id,
            source_present: layout
                .rows
                .iter()
                .any(|p| p.row_key == collection_row_key(id)),
            layout,
        })
    }
    async fn mutate(
        &self,
        c: &AuthorizedCorpus,
        mut r: HomeLayoutRequest,
        hash: String,
        change: Option<(CollectionId, bool)>,
        channels_change: Option<HomeChannelsChangeV1>,
    ) -> Result<HomeLayoutResponse> {
        let mut tx = self.begin(c).await?;
        let (revision, mut stored, enrollment) =
            Self::scope(&mut tx, c).await?;
        if let Some(old) = sqlx::query!(
            "SELECT payload_hash,receipt FROM native_home_layout_mutations WHERE server_id=$1 AND account_id=$2 AND mutation_id=$3",
            c.server_id(),
            c.account_id(),
            r.mutation_id,
        )
        .fetch_optional(&mut *tx)
        .await?
        {
            if old.payload_hash != hash {
                return Err(HomeError::Conflict("home_mutation_conflict"));
            }
            let sources = Self::channels_on(&mut tx, c).await?;
            let source_aware = r.schema_version == 2 && channels_change.is_some();
            return Ok(HomeLayoutResponse {
                schema_version: if source_aware { 2 } else { 1 },
                layout_revision: revision,
                catalog_revision: if source_aware { self.catalog.revision_for_sources(&stored, sources.as_ref()) } else { self.catalog.revision_for(&stored) },
                rows: self.catalog.preferences_with_channels(&stored, source_aware && sources.is_some()),
                receipt: serde_json::from_value(old.receipt)?,
                replayed: true,
                suggestion_enrollment: Some(enrollment),
                channels_config_v1: source_aware.then(|| management_state(sources.as_ref())),
            });
        }
        let source_aware = r.schema_version == 2 && channels_change.is_some();
        if channels_change.is_some() {
            if r.schema_version != 2 {
                return Err(HomeError::Invalid("home_unsupported_version"));
            }
        } else {
            version(r.schema_version)?;
        }
        let mut sources = Self::channels_on(&mut tx, c).await?;
        if sources.is_some() && !source_aware {
            return Err(HomeError::Conflict("home_source_version_required"));
        }
        if r.rows.len()
            > if source_aware {
                MAX_SOURCE_HOME_ROWS
            } else {
                MAX_HOME_ROWS
            }
        {
            return Err(HomeError::Invalid("home_invalid_layout"));
        }
        let expected_catalog = if source_aware {
            self.catalog.revision_for_sources(&stored, sources.as_ref())
        } else {
            self.catalog.revision_for(&stored)
        };
        if r.expected_catalog_revision != expected_catalog {
            return Err(HomeError::Conflict("home_catalog_conflict"));
        }
        if r.expected_revision != revision {
            return Err(HomeError::Conflict("home_layout_conflict"));
        }
        match channels_change {
            Some(HomeChannelsChangeV1::Set { channel_ids }) => {
                if !valid_channel_ids(&channel_ids)
                    || (sources.is_none() && channel_ids.is_empty())
                {
                    return Err(HomeError::Invalid(
                        "home_invalid_channel_selection",
                    ));
                }
                let new_ids: Vec<_> = channel_ids
                    .iter()
                    .copied()
                    .filter(|id| {
                        sources
                            .as_ref()
                            .is_none_or(|old| !old.channel_ids.contains(id))
                    })
                    .collect();
                if self.authorized_channels_on(&mut tx, c, &new_ids).await?
                    != new_ids
                {
                    return Err(HomeError::NotFound);
                }
                sources = Some(HomeChannelsConfigV1 {
                    version: 1,
                    channel_ids,
                });
            }
            Some(HomeChannelsChangeV1::Remove) => {
                sources = None;
                stored.retain(|row| row.row_key != CHANNELS_ROW);
            }
            _ => {}
        }
        if let Some((id, attach)) = change {
            let key = collection_row_key(id);
            if attach {
                if !PostgresCollectionRepository::lock_home_source(
                    &mut tx, c, id,
                )
                .await?
                {
                    return Err(HomeError::NotFound);
                }
                if !stored.iter().any(|p| p.row_key == key) {
                    if stored
                        .iter()
                        .filter(|p| attached_collection(&p.row_key).is_some())
                        .count()
                        >= MAX_ATTACHED_COLLECTIONS
                    {
                        return Err(HomeError::Conflict(
                            "home_attachment_limit",
                        ));
                    }
                    stored.push(HomePreference {
                        row_key: key,
                        hidden: false,
                        pinned: false,
                        position: if source_aware {
                            MAX_SOURCE_HOME_ROWS as u32 - 1
                        } else {
                            MAX_HOME_ROWS as u32 - 1
                        },
                    });
                }
            } else {
                if !stored.iter().any(|p| p.row_key == key) {
                    return Err(HomeError::NotFound);
                }
                stored.retain(|p| p.row_key != key);
                r.rows = self.catalog.preferences_with_channels(
                    &stored,
                    source_aware && sources.is_some(),
                );
            }
        }
        self.catalog
            .validate_layout_with_channels(
                &r.rows,
                &stored,
                source_aware && sources.is_some(),
            )
            .map_err(|_| HomeError::Invalid("home_invalid_layout"))?;
        let any_selected = r
            .rows
            .iter()
            .any(|row| row.row_key != CONTINUE_WATCHING && !row.hidden);
        let next_enrollment = match r.suggestion_action {
            Some(HomeSuggestionAction::SaveChoices) => {
                HomeSuggestionEnrollment::Configured
            }
            Some(HomeSuggestionAction::Skip) => {
                if enrollment == HomeSuggestionEnrollment::Configured {
                    return Err(HomeError::Conflict(
                        "home_suggestions_already_configured",
                    ));
                }
                if any_selected {
                    return Err(HomeError::Invalid(
                        "home_skip_requires_hidden_suggestions",
                    ));
                }
                // Skip cannot overwrite the independently configured operational row.
                let current = self.catalog.preferences_with_channels(
                    &stored,
                    source_aware && sources.is_some(),
                );
                let operational = |rows: &[HomePreference]| {
                    rows.iter()
                        .find(|p| p.row_key == CONTINUE_WATCHING)
                        .cloned()
                };
                if operational(&current) != operational(&r.rows) {
                    return Err(HomeError::Invalid(
                        "home_skip_preserves_continue_watching",
                    ));
                }
                HomeSuggestionEnrollment::Skipped
            }
            None => {
                if enrollment != HomeSuggestionEnrollment::Configured
                    && any_selected
                {
                    return Err(HomeError::Invalid(
                        "home_suggestions_need_choices",
                    ));
                }
                enrollment
            }
        };
        let next = revision
            .checked_add(1)
            .ok_or(HomeError::Conflict("home_revision_exhausted"))?;
        let active: std::collections::HashSet<_> =
            r.rows.iter().map(|r| r.row_key.as_str()).collect();
        let mut merged: Vec<_> = stored
            .into_iter()
            .filter(|p| !active.contains(p.row_key.as_str()))
            .collect();
        merged.extend(r.rows);
        // Historical overrides are bounded independently of the small active catalog.
        if merged.len() > 256 {
            return Err(HomeError::Conflict("home_retired_override_limit"));
        }
        let value = serde_json::to_value(&merged)?;
        sqlx::query!(
            "UPDATE native_home_preferences SET revision=$3,rows=$4,suggestion_enrollment=$5,updated_at=now() WHERE server_id=$1 AND account_id=$2",
            c.server_id(),
            c.account_id(),
            next,
            value,
            next_enrollment.as_str(),
        )
        .execute(&mut *tx)
        .await?;
        if source_aware {
            let config = sources
                .as_ref()
                .map(|channels| serde_json::json!({"channels": channels}))
                .unwrap_or_else(|| serde_json::json!({}));
            sqlx::query!("UPDATE native_home_preferences SET source_config=$3 WHERE server_id=$1 AND account_id=$2",
                c.server_id(), c.account_id(), config).execute(&mut *tx).await?;
        }
        let catalog_revision = if source_aware {
            self.catalog.revision_for_sources(&merged, sources.as_ref())
        } else {
            self.catalog.revision_for(&merged)
        };
        let receipt = HomeLayoutReceipt {
            mutation_id: r.mutation_id,
            revision: next,
            catalog_revision: catalog_revision.clone(),
        };
        let value = serde_json::to_value(&receipt)?;
        sqlx::query!(
            "INSERT INTO native_home_layout_mutations(server_id,account_id,mutation_id,payload_hash,receipt) VALUES($1,$2,$3,$4,$5)",
            c.server_id(),
            c.account_id(),
            r.mutation_id,
            hash,
            value,
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(HomeLayoutResponse {
            schema_version: if source_aware { 2 } else { 1 },
            layout_revision: next,
            catalog_revision,
            rows: self.catalog.preferences_with_channels(
                &merged,
                source_aware && sources.is_some(),
            ),
            receipt,
            replayed: false,
            suggestion_enrollment: Some(next_enrollment),
            channels_config_v1: source_aware
                .then(|| management_state(sources.as_ref())),
        })
    }
    pub async fn collection_snapshot(
        &self,
        c: &AuthorizedCorpus,
        id: CollectionId,
        limit: Option<u16>,
    ) -> Result<Option<CollectionSourceSnapshot>> {
        PostgresCollectionRepository::new(self.pool.clone())
            .home_source_snapshot(c, id, limit)
            .await
            .map_err(|error| match error {
                MediaError::Conflict(_) => {
                    HomeError::Conflict("home_source_or_authority_changed")
                }
                other => HomeError::Core(other),
            })
    }
    pub async fn evaluate(
        &self,
        c: &AuthorizedCorpus,
        key: &str,
        limit: u32,
    ) -> Result<(CollectionId, String, Vec<CollectionMember>)> {
        if !(1..=40).contains(&limit) {
            return Err(HomeError::Invalid("home_invalid_limit"));
        }
        // Do not retain a pool connection while the reused collection services
        // acquire theirs. Recheck the same authority after evaluating instead.
        self.begin(c).await?.commit().await?;
        let def = self.catalog.definition(key).ok_or(HomeError::NotFound)?;
        // Home has its own stable-key namespace: its all-title recency must not
        // overwrite legacy Explore's exclusion of completed titles.
        let system = def.system_definition(c.account_id(), c.server_id());
        let ids = self
            .ensure_current_system_collections(std::slice::from_ref(&system))
            .await?;
        let id = *ids.get(&system.stable_key).ok_or(HomeError::NotFound)?;
        let hash = def.rule(c.account_id()).rule_hash()?;
        if c.library_ids().is_empty() {
            self.begin(c).await?.commit().await?;
            return Ok((CollectionId(id), hash, vec![]));
        }
        let rule = def.scoped_rule(c, limit);
        let result = DynamicCollectionEvaluator::authorized(&self.pool, c)
            .evaluate(&rule)
            .await?;
        self.begin(c).await?.commit().await?;
        Ok((
            CollectionId(id),
            hash,
            result
                .items
                .into_iter()
                .filter(|r| r.visible)
                .map(|r| r.member)
                .collect(),
        ))
    }
    pub async fn evaluate_many(
        &self,
        c: &AuthorizedCorpus,
        keys: &[&str],
        limit: u32,
    ) -> Result<HashMap<String, (CollectionId, String, Vec<CollectionMember>)>>
    {
        if !(1..=40).contains(&limit) || keys.len() > MAX_HOME_ROWS {
            return Err(HomeError::Invalid("home_invalid_limit"));
        }
        // Release the authority check before reused collection services acquire
        // their connections; recheck the same authority before publishing results.
        self.begin(c).await?.commit().await?;
        let definitions = keys
            .iter()
            .map(|key| self.catalog.definition(key).ok_or(HomeError::NotFound))
            .collect::<Result<Vec<_>>>()?;
        let systems = definitions
            .iter()
            .map(|def| def.system_definition(c.account_id(), c.server_id()))
            .collect::<Vec<_>>();
        let ids = self.ensure_current_system_collections(&systems).await?;
        let members = if c.library_ids().is_empty() {
            vec![vec![]; definitions.len()]
        } else {
            let rules = definitions
                .iter()
                .map(|def| def.scoped_rule(c, limit))
                .collect::<Vec<_>>();
            DynamicCollectionEvaluator::authorized(&self.pool, c)
                .evaluate_authorized_batch(&rules)
                .await?
                .into_iter()
                .map(|result| {
                    result
                        .items
                        .into_iter()
                        .filter(|row| row.visible)
                        .map(|row| row.member)
                        .collect()
                })
                .collect()
        };
        self.begin(c).await?.commit().await?;
        definitions
            .into_iter()
            .zip(systems)
            .zip(members)
            .map(|((def, system), members)| {
                let id =
                    *ids.get(&system.stable_key).ok_or(HomeError::NotFound)?;
                Ok((
                    def.row_key.clone(),
                    (
                        CollectionId(id),
                        def.rule(c.account_id()).rule_hash()?,
                        members,
                    ),
                ))
            })
            .collect()
    }
    /// Seeds Home's system collections and returns their ids by stable key.
    ///
    /// `ensure_system_collections` rewrites every definition, rule and
    /// placement tuple on each call even when nothing changed. Reads first run
    /// one probe and upsert only keys whose stored rows differ from what the
    /// upserts would write, so a missing row or any drift is still repaired on
    /// the next read. For an unchanged key the upserts would only advance
    /// `updated_at` on its rule and placement, which no reader orders or
    /// compares by (it is only echoed in `ShelfPlacement`); the definition's
    /// own `updated_at` already stays put. The skipped upserts' triggers are
    /// no-ops for a current row: the rule-owner guard only locks and checks
    /// `definition_engine` (probed), and artwork cleanup has nothing to drop
    /// because system collections never accept artwork uploads.
    async fn ensure_current_system_collections(
        &self,
        systems: &[SystemCollectionDefinition],
    ) -> Result<HashMap<String, Uuid>> {
        // Same rejection `ensure_system_collections` makes, kept for keys the
        // probe finds current.
        for system in systems {
            if !system.rule.validation_report().valid {
                return Err(HomeError::Core(MediaError::InvalidMedia(
                    format!(
                        "invalid system collection rule for {}",
                        system.stable_key
                    ),
                )));
            }
        }
        let mut ids = self.current_system_collections(systems).await?;
        let dirty = systems
            .iter()
            .filter(|system| !ids.contains_key(&system.stable_key))
            .cloned()
            .collect::<Vec<_>>();
        if dirty.is_empty() {
            return Ok(ids);
        }
        PostgresCollectionRepository::new(self.pool.clone())
            .ensure_system_collections(&dirty)
            .await?;
        let stable_keys = dirty
            .iter()
            .map(|system| system.stable_key.clone())
            .collect::<Vec<_>>();
        ids.extend(
            sqlx::query!("SELECT stable_key,id FROM collection_definitions WHERE stable_key=ANY($1) AND deleted_at IS NULL",
                &stable_keys).fetch_all(&self.pool).await?
                .into_iter().map(|r| (r.stable_key, r.id)),
        );
        Ok(ids)
    }

    /// Ids of the systems whose definition, rule and placement already hold
    /// every column value the three system upserts write (the upserts'
    /// literals and the same encodings bound from `system`), and that have no
    /// non-stale materialization of another rule hash for the rule upsert to
    /// mark stale. Scope and surface use their serde names, which equal the
    /// repository's column encodings (the warm-read xmin tests fail if a
    /// probe value ever stops matching what the upserts store).
    ///
    /// KEEP IN SYNC: `ExpectedSystemCollection` and the SQL below mirror the
    /// columns and encodings written by `upsert_system_collection_definition`,
    /// `upsert_rule_in_connection` and `upsert_system_shelf_placement` in
    /// `collections.rs`. Any column one of those upserts starts writing must
    /// also be compared here; otherwise drift in that column will silently
    /// stop being repaired on reads, because the probe keeps reporting the
    /// row as current and the upserts are skipped.
    async fn current_system_collections(
        &self,
        systems: &[SystemCollectionDefinition],
    ) -> Result<HashMap<String, Uuid>> {
        if systems.is_empty() {
            return Ok(HashMap::new());
        }
        let mut expected = Vec::with_capacity(systems.len());
        for system in systems {
            let placement = &system.placement;
            // An out-of-range position stays dirty; its upsert reports it.
            let Ok(position) = i32::try_from(placement.position) else {
                continue;
            };
            expected.push(ExpectedSystemCollection {
                stable_key: &system.stable_key,
                title: &system.title,
                description: system.description(),
                scope: system.scope,
                library_id: system.library_id().map(|id| id.to_uuid()),
                media_scope: &system.media_scope,
                artwork: CollectionArtwork::default(),
                theme: CollectionTheme::default(),
                provenance: system.provenance(),
                rule_json: &system.rule,
                rule_hash: system.rule.rule_hash()?,
                rule_schema_version: i32::from(system.rule.schema_version),
                surface: placement.surface,
                shelf_key: &placement.shelf_key,
                placement_scope: placement.scope.placement_scope(),
                placement_scope_key: placement.scope.placement_scope_key(),
                scope_user_id: placement.scope.user_id(),
                scope_library_id: placement
                    .scope
                    .library_id()
                    .map(|id| id.to_uuid()),
                pinned: placement.pinned,
                position,
                position_key: placement.position.to_string(),
                // Built exactly as `upsert_system_shelf_placement` builds it.
                metadata: json!({
                    "generated_by": SYSTEM_DISCOVERY_GENERATOR,
                    "collection_stable_key": &system.stable_key,
                    "discovery_section_id": &system.section_id,
                    "layout_hint": system.layout_hint,
                }),
            });
        }
        let rows = sqlx::query!(
            r#"
            SELECT d.stable_key, d.id
            FROM jsonb_to_recordset($1::jsonb) AS x(
                stable_key text, title text, description text, scope text,
                library_id uuid, media_scope jsonb, artwork jsonb, theme jsonb,
                provenance jsonb, rule_json jsonb, rule_hash text,
                rule_schema_version integer, surface text, shelf_key text,
                placement_scope text, placement_scope_key text,
                scope_user_id uuid, scope_library_id uuid, pinned boolean,
                position integer, position_key text, metadata jsonb
            )
            JOIN collection_definitions d ON d.stable_key = x.stable_key
            JOIN collection_dynamic_rules r ON r.collection_id = d.id
            JOIN collection_shelf_placements sp
              ON sp.surface = x.surface
             AND sp.shelf_key = x.shelf_key
             AND sp.placement_scope = x.placement_scope
             AND sp.placement_scope_key = x.placement_scope_key
             AND sp.collection_id = d.id
            WHERE d.title IS NOT DISTINCT FROM x.title
              AND d.description IS NOT DISTINCT FROM x.description
              AND d.kind = 'system'
              AND d.source = 'system'
              AND d.owner_type = 'system'
              AND d.owner_user_id IS NULL
              AND d.owner_device_id IS NULL
              AND d.owner_display_name IS NOT DISTINCT FROM 'Ferrex'
              AND d.scope IS NOT DISTINCT FROM x.scope
              AND d.library_id IS NOT DISTINCT FROM x.library_id
              AND d.visibility = 'system'
              AND d.presentation = 'shelf'
              AND d.media_scope IS NOT DISTINCT FROM x.media_scope
              AND d.duplicate_policy = 'deduplicate_media'
              AND d.artwork IS NOT DISTINCT FROM x.artwork
              AND d.theme IS NOT DISTINCT FROM x.theme
              AND d.provenance IS NOT DISTINCT FROM x.provenance
              AND d.archived_at IS NULL
              AND d.deleted_at IS NULL
              AND d.etag IS NOT NULL
              AND d.definition_engine = 'legacy'
              AND r.rule_json IS NOT DISTINCT FROM x.rule_json
              AND r.rule_hash IS NOT DISTINCT FROM x.rule_hash
              AND r.rule_schema_version IS NOT DISTINCT FROM x.rule_schema_version
              AND r.enabled
              AND r.last_validation_error IS NULL
              AND sp.collection_stable_key IS NOT DISTINCT FROM x.stable_key
              AND sp.scope_user_id IS NOT DISTINCT FROM x.scope_user_id
              AND sp.scope_library_id IS NOT DISTINCT FROM x.scope_library_id
              AND sp.visibility = 'system'
              AND sp.presentation = 'shelf'
              AND sp.pinned IS NOT DISTINCT FROM x.pinned
              AND (sp.pinned_at IS NOT NULL) IS NOT DISTINCT FROM x.pinned
              AND sp.position IS NOT DISTINCT FROM x.position
              -- The column is numeric(38,19), so it stores 10 as 10.000...0 and
              -- the upsert's text cast rounds to that scale; compare the same.
              AND sp.position_key IS NOT DISTINCT FROM x.position_key::numeric(38,19)
              AND sp.hidden_at IS NULL
              AND sp.metadata IS NOT DISTINCT FROM x.metadata
              AND NOT EXISTS (
                  SELECT 1 FROM collection_materializations m
                  WHERE m.collection_id = d.id
                    AND m.rule_hash <> x.rule_hash
                    AND m.state <> 'stale'
              )
            "#,
            serde_json::to_value(&expected)?,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| (r.stable_key, r.id)).collect())
    }

    /// Card fields for many Movie and Series members in one statement.
    ///
    /// Resolves each member the way `get_media_reference` does for the fields
    /// Home reads: a Movie needs an available file, its library is
    /// `movie_references.library_id` (the value `get_movie` hydrates), and its
    /// batch id must be valid; the title comes from the reference row and must
    /// not be empty; when a metadata snapshot row exists it supplies every
    /// detail field, nulls included, and normalized metadata is read only
    /// when it does not; with neither the member is `NotFound`. Detail values
    /// are converted exactly as the full loaders convert them. Only the
    /// snapshot fields read here are deserialized, so a snapshot that is
    /// invalid solely in fields Home never reads no longer fails its row.
    /// Season and Episode ids are skipped and absent from the result.
    pub async fn media_card_fields(
        &self,
        ids: &[MediaID],
    ) -> Result<
        HashMap<MediaID, std::result::Result<HomeMediaFields, MediaError>>,
    > {
        let mut kinds = Vec::with_capacity(ids.len());
        let mut uuids = Vec::with_capacity(ids.len());
        for id in ids {
            let kind = match id {
                MediaID::Movie(_) => "movie",
                MediaID::Series(_) => "series",
                MediaID::Season(_) | MediaID::Episode(_) => continue,
            };
            kinds.push(kind.to_string());
            uuids.push(*id.as_uuid());
        }
        if uuids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = sqlx::query!(
            r#"
            SELECT
                m.kind AS "kind!",
                m.id AS "id!",
                ref.title AS "title?",
                ref.library_id AS "library_id?",
                ref.batch_id AS "batch_id?",
                CASE WHEN snap.media_id IS NOT NULL THEN jsonb_build_object(
                    'primary_poster_iid', snap.payload->'primary_poster_iid',
                    'primary_backdrop_iid', snap.payload->'primary_backdrop_iid',
                    'date', CASE m.kind
                        WHEN 'movie' THEN snap.payload->'release_date'
                        ELSE snap.payload->'first_air_date'
                    END,
                    'runtime', CASE WHEN m.kind = 'movie'
                        THEN snap.payload->'runtime'
                    END,
                    'vote_average', snap.payload->'vote_average'
                ) END AS "snapshot?",
                md.poster AS "poster?",
                md.backdrop AS "backdrop?",
                md.date AS "date?",
                md.runtime AS "runtime?",
                md.vote_average AS "vote_average?"
            FROM unnest($1::text[], $2::uuid[]) WITH ORDINALITY AS m(kind, id, ord)
            LEFT JOIN LATERAL (
                SELECT mr.title::text AS title, mr.library_id, mr.batch_id
                FROM movie_references mr
                JOIN media_files mf ON mr.file_id = mf.id
                WHERE m.kind = 'movie' AND mr.id = m.id AND mf.is_available = TRUE
                UNION ALL
                SELECT s.title::text, s.library_id, NULL::bigint
                FROM series s
                WHERE m.kind = 'series' AND s.id = m.id
            ) ref ON TRUE
            LEFT JOIN media_metadata_snapshots snap
              ON snap.media_kind = m.kind AND snap.media_id = m.id
            LEFT JOIN LATERAL (
                SELECT primary_poster_image_id AS poster,
                       primary_backdrop_image_id AS backdrop,
                       release_date AS date, runtime, vote_average
                FROM movie_metadata
                WHERE m.kind = 'movie' AND movie_id = m.id
                UNION ALL
                SELECT primary_poster_image_id, primary_backdrop_image_id,
                       first_air_date, NULL::integer, vote_average
                FROM series_metadata
                WHERE m.kind = 'series' AND series_id = m.id
            ) md ON TRUE
            ORDER BY m.ord
            "#,
            &kinds,
            &uuids,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                media_card_fields_from_row((
                    r.kind,
                    r.id,
                    r.title,
                    r.library_id,
                    r.batch_id,
                    r.snapshot,
                    r.poster,
                    r.backdrop,
                    r.date,
                    r.runtime,
                    r.vote_average,
                ))
            })
            .collect())
    }
    pub async fn copy(
        &self,
        c: &AuthorizedCorpus,
        key: &str,
        mut r: HomeCopyRequest,
    ) -> Result<HomeCopyResponse> {
        version(r.schema_version)?;
        r.title = r.title.trim().into();
        if r.title.is_empty() || r.title.len() > 512 || key.len() > 80 {
            return Err(HomeError::Invalid("home_invalid_copy"));
        }
        if key == CONTINUE_WATCHING {
            return Err(HomeError::Invalid("home_row_not_copyable"));
        }
        let hash = canonical_hash(&(key, &r))?;
        let mut tx = self.begin(c).await?;
        let (_, stored, _) = Self::scope(&mut tx, c).await?;
        if let Some(old) = sqlx::query!(
            "SELECT payload_hash,collection_id FROM native_home_copy_requests WHERE server_id=$1 AND account_id=$2 AND request_id=$3",
            c.server_id(),
            c.account_id(),
            r.request_id,
        )
        .fetch_optional(&mut *tx)
        .await?
        {
            if old.payload_hash != hash {
                return Err(HomeError::Conflict("home_copy_conflict"));
            }
            let revision = sqlx::query_scalar!(
                "SELECT revision FROM collection_definitions WHERE id=$1 AND owner_user_id=$2 AND owner_type='user' AND visibility<>'system' AND deleted_at IS NULL AND archived_at IS NULL",
                old.collection_id,
                c.account_id(),
            )
            .fetch_optional(&mut *tx)
            .await?;
            return Ok(HomeCopyResponse {
                schema_version: 1,
                request_id: r.request_id,
                outcome: if revision.is_some() {
                    HomeCopyOutcome::Replayed
                } else {
                    HomeCopyOutcome::Unavailable
                },
                collection_id: revision.map(|_| CollectionId(old.collection_id)),
                collection_revision: revision,
            });
        }
        if r.expected_catalog_revision != self.catalog.revision_for(&stored) {
            let channels = Self::channels_on(&mut tx, c).await?;
            if r.expected_catalog_revision
                != self
                    .catalog
                    .revision_for_sources(&stored, channels.as_ref())
            {
                return Err(HomeError::Conflict("home_catalog_conflict"));
            }
        }
        let def = self.catalog.definition(key).ok_or(HomeError::NotFound)?;
        let request =
            def.copy_request(c.account_id(), r.title, self.catalog.revision())?;
        let rule = request
            .rule
            .as_ref()
            .ok_or(HomeError::Invalid("home_missing_rule"))?;
        if !rule.validation_report().valid {
            return Err(HomeError::Invalid("home_invalid_rule"));
        }
        let definition_revision = rule.rule_hash()?;
        let id = CollectionId::new();
        PostgresCollectionRepository::insert_collection_definition(
            &mut tx, id, &request,
        )
        .await?;
        PostgresCollectionRepository::upsert_rule_in_connection(
            &mut tx, id, rule,
        )
        .await?;
        sqlx::query!(
            "INSERT INTO native_home_copy_requests(server_id,account_id,request_id,payload_hash,row_key,catalog_revision,definition_revision,collection_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
            c.server_id(),
            c.account_id(),
            r.request_id,
            hash,
            key,
            self.catalog.revision(),
            definition_revision,
            id.0,
        )
        .execute(&mut *tx)
        .await?;
        let revision = sqlx::query_scalar!(
            "SELECT revision FROM collection_definitions WHERE id=$1",
            id.0
        )
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(HomeCopyResponse {
            schema_version: 1,
            request_id: r.request_id,
            outcome: HomeCopyOutcome::Created,
            collection_id: Some(id),
            collection_revision: Some(revision),
        })
    }
}

/// One system collection as the three system upserts would store it. See
/// the KEEP IN SYNC note on `current_system_collections`.
#[derive(serde::Serialize)]
struct ExpectedSystemCollection<'a> {
    stable_key: &'a str,
    title: &'a str,
    description: String,
    scope: CollectionScope,
    library_id: Option<Uuid>,
    media_scope: &'a CollectionMediaScope,
    artwork: CollectionArtwork,
    theme: CollectionTheme,
    provenance: CollectionProvenance,
    rule_json: &'a DynamicCollectionRule,
    rule_hash: String,
    rule_schema_version: i32,
    surface: ShelfSurface,
    shelf_key: &'a str,
    placement_scope: &'static str,
    placement_scope_key: String,
    scope_user_id: Option<Uuid>,
    scope_library_id: Option<Uuid>,
    pinned: bool,
    position: i32,
    position_key: String,
    metadata: serde_json::Value,
}

/// The fields of one Movie or Series that a Home card shows.
#[derive(Debug, Clone, PartialEq)]
pub struct HomeMediaFields {
    pub title: String,
    pub poster_iid: Option<Uuid>,
    pub backdrop_iid: Option<Uuid>,
    /// Movie release date or Series first-air date.
    pub release_date: Option<String>,
    /// Movies only; Series cards never carry a runtime.
    pub runtime_minutes: Option<u32>,
    pub vote_average: Option<f32>,
    pub library_id: LibraryId,
}

type MediaCardRow = (
    String,
    Uuid,
    Option<String>,
    Option<Uuid>,
    Option<i64>,
    Option<serde_json::Value>,
    Option<Uuid>,
    Option<Uuid>,
    Option<chrono::NaiveDate>,
    Option<i32>,
    Option<f32>,
);

/// Snapshot fields typed as in `EnhancedMovieDetails`/`EnhancedSeriesDetails`,
/// so serde accepts and rejects exactly what the full deserialization does
/// for them. Absent and null keys both read as `None`.
#[derive(serde::Deserialize)]
struct SnapshotCardFields {
    primary_poster_iid: Option<Uuid>,
    primary_backdrop_iid: Option<Uuid>,
    date: Option<String>,
    runtime: Option<u32>,
    vote_average: Option<f32>,
}

fn media_card_fields_from_row(
    row: MediaCardRow,
) -> (MediaID, std::result::Result<HomeMediaFields, MediaError>) {
    let (
        kind,
        id,
        title,
        library_id,
        batch_id,
        snapshot,
        poster,
        backdrop,
        date,
        runtime,
        vote_average,
    ) = row;
    let movie = kind == "movie";
    let media_id = if movie {
        MediaID::Movie(MovieID(id))
    } else {
        MediaID::Series(SeriesID(id))
    };
    let fields = (|| -> std::result::Result<HomeMediaFields, MediaError> {
        let (Some(title), Some(library_id)) = (title, library_id) else {
            return Err(MediaError::NotFound(format!("{kind} {id} not found")));
        };
        if movie {
            MovieBatchId::new(batch_id.unwrap_or_default() as u32).map_err(
                |e| {
                    MediaError::Internal(format!(
                        "Invalid movie batch id for movie {id}: {e}"
                    ))
                },
            )?;
        }
        let (poster_iid, backdrop_iid, release_date, runtime, vote_average) =
            match snapshot {
                Some(snapshot) => {
                    let fields: SnapshotCardFields =
                        serde_json::from_value(snapshot).map_err(|e| {
                            MediaError::Internal(format!(
                                "Invalid stored rich metadata: {e}"
                            ))
                        })?;
                    (
                        fields.primary_poster_iid,
                        fields.primary_backdrop_iid,
                        fields.date,
                        fields.runtime,
                        fields.vote_average,
                    )
                }
                // primary_poster_image_id is NOT NULL: None means no row.
                None => match poster {
                    Some(poster) => (
                        Some(poster),
                        backdrop,
                        date.map(|d| d.to_string()),
                        runtime.map(|r| r as u32),
                        vote_average,
                    ),
                    None => {
                        return Err(MediaError::NotFound(format!(
                            "{kind} metadata {id} not found"
                        )));
                    }
                },
            };
        if title.is_empty() {
            return Err(MediaError::Internal(format!(
                "Invalid stored {kind} title for {id}"
            )));
        }
        Ok(HomeMediaFields {
            title,
            poster_iid,
            backdrop_iid,
            release_date,
            runtime_minutes: if movie { runtime } else { None },
            vote_average,
            library_id: LibraryId(library_id),
        })
    })();
    (media_id, fields)
}

fn valid_channel_ids(ids: &[Uuid]) -> bool {
    let mut seen = std::collections::HashSet::new();
    ids.iter().all(|id| !id.is_nil() && seen.insert(*id))
}

fn management_state(
    config: Option<&HomeChannelsConfigV1>,
) -> HomeChannelsConfigStateV1 {
    match config {
        Some(config) => HomeChannelsConfigStateV1::Configured {
            config: config.clone(),
        },
        None => HomeChannelsConfigStateV1::NotConfigured,
    }
}
