//! Home overlays, scoped rule evaluation and atomic detached-copy persistence.
use super::{
    channels::PostgresChannelRepository,
    collection_rule_evaluator::DynamicCollectionEvaluator,
    collections::PostgresCollectionRepository,
};
use crate::{
    api::types::{collections::*, home::*},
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
};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use std::{collections::HashMap, sync::Arc};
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
        let value: serde_json::Value = sqlx::query_scalar(
            "SELECT source_config FROM native_home_preferences WHERE server_id=$1 AND account_id=$2",
        ).bind(c.server_id()).bind(c.account_id()).fetch_one(tx).await?;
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
    ) -> Result<(
        i64,
        Vec<HomePreference>,
        HomeSuggestionEnrollment,
        String,
        Option<HomeChannelsConfigV1>,
        bool,
        HomeChannelsConfigStateV1,
    )> {
        let mut tx = self.begin(c).await?;
        let (revision, rows, enrollment) = Self::scope(&mut tx, c).await?;
        let mut channels = Self::channels_on(&mut tx, c).await?;
        let catalog_revision =
            self.catalog.revision_for_sources(&rows, channels.as_ref());
        let management = management_state(channels.as_ref());
        let configured = channels.is_some();
        let retained_nonempty =
            channels.as_ref().is_some_and(|c| !c.channel_ids.is_empty());
        if let Some(config) = &mut channels {
            config.channel_ids = self
                .authorized_channels_on(&mut tx, c, &config.channel_ids)
                .await?;
        }
        tx.commit().await?;
        Ok((
            revision,
            self.catalog.preferences_with_channels(&rows, configured),
            enrollment,
            catalog_revision,
            channels,
            retained_nonempty,
            management,
        ))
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
            sqlx::query("UPDATE native_home_preferences SET source_config=$3 WHERE server_id=$1 AND account_id=$2")
                .bind(c.server_id()).bind(c.account_id()).bind(config).execute(&mut *tx).await?;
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
        PostgresCollectionRepository::new(self.pool.clone())
            .ensure_system_collections(&[system.clone()])
            .await?;
        let id = sqlx::query_scalar!(
            "SELECT id FROM collection_definitions WHERE stable_key=$1 AND deleted_at IS NULL",
            system.stable_key,
        )
        .fetch_one(&self.pool)
        .await?;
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
        PostgresCollectionRepository::new(self.pool.clone())
            .ensure_system_collections(&systems)
            .await?;
        let stable_keys = systems
            .iter()
            .map(|system| system.stable_key.clone())
            .collect::<Vec<_>>();
        let ids = sqlx::query_as::<_, (String, Uuid)>("SELECT stable_key,id FROM collection_definitions WHERE stable_key=ANY($1) AND deleted_at IS NULL")
            .bind(&stable_keys).fetch_all(&self.pool).await?.into_iter().collect::<HashMap<_, _>>();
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
                "SELECT revision FROM collection_definitions WHERE id=$1 AND owner_user_id=$2 AND owner_type='user' AND visibility='private' AND deleted_at IS NULL AND archived_at IS NULL",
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
