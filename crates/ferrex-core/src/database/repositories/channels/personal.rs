//! Renewable personal channel transactions, sharing the finite owner/mode lock.
use super::independent_selection::{self, SelectorMap, SelectorPlan};
use super::personal_source::*;
use super::*;
use crate::{
    application::channels::*,
    database::repositories::{
        collections::channel_source::corpus_on,
        transaction_retry::is_transaction_retry,
        watch_status::ledger::{
            self, ChannelViewingTarget, ConfirmedObservation,
        },
    },
    domain::{content_access::AuthorizedCorpus, watch::WatchObservationIntent},
};

use sqlx::Acquire;
use std::collections::BTreeMap;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct StoredPersonal {
    kind: String,
    pub(super) definition: PersonalChannelDefinitionV2,
    pub(super) session: PersonalChannelSessionV2,
    /// Actual delivered order, not turn commit order (suspended turns can be revisited).
    #[serde(default)]
    navigation: PersonalNavigation,
}

impl StoredPersonal {
    // A saved position can belong to an earlier delivery. A failed load
    // must reopen this occurrence even if that position is near the end.
    pub(super) fn mark_current_interrupted(&mut self) {
        self.navigation.interrupted_occurrence = self
            .session
            .current_turn
            .as_ref()
            .and_then(|turn| turn.items.get(self.session.item_index as usize))
            .map(|item| item.occurrence_id);
    }

    fn release_delivery(&mut self) {
        if self.session.status == PersonalSessionStatus::NeedsAttention {
            self.mark_current_interrupted();
        }
        self.session.ticket = None;
        self.session.status = PersonalSessionStatus::Paused;
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct PersonalNavigation {
    visits: Vec<PersonalVisit>,
    position: usize,
    /// Scheduler frontier retained while replaying earlier visits.
    frontier: Option<PersonalChannelSessionV2>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    interrupted_occurrence: Option<Uuid>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct PersonalVisit {
    turn_id: Uuid,
    item_index: u16,
}
#[derive(Clone, Serialize, Deserialize)]
struct StoredPersonalTurn {
    turn: CommittedTurn,
    plan: ScheduledPersonalTurn,
}
pub(super) fn u64_from(value: i64) -> Result<u64> {
    ledger::unsigned(value)
}
fn bump(value: &mut u64) -> Result<()> {
    *value = value
        .checked_add(1)
        .filter(|v| *v <= i64::MAX as u64)
        .ok_or_else(|| conflict("channel_revision_exhausted"))?;
    Ok(())
}
fn require_personal(negotiation: ChannelNegotiation) -> Result<()> {
    if negotiation.personal_channels_version != Some(PERSONAL_CHANNELS_VERSION)
        || negotiation
            .collection_source_version
            .is_some_and(|v| v != COLLECTION_SOURCE_VERSION)
    {
        return Err(conflict("channel_personal_upgrade_required"));
    }
    Ok(())
}
fn require_collection(
    entries: &[SourceEntry],
    negotiation: ChannelNegotiation,
) -> Result<()> {
    if entries
        .iter()
        .any(|s| matches!(s.source, PersonalChannelSource::Collection { .. }))
        && negotiation.collection_source_version
            != Some(COLLECTION_SOURCE_VERSION)
    {
        return Err(conflict("channel_source_upgrade_required"));
    }
    Ok(())
}
fn same_evidence(a: &[SourceEvidence], b: &[SourceEvidence]) -> bool {
    fn stable(e: &SourceEvidence) -> SourceEvidence {
        let mut e = e.clone();
        e.evaluated_at = 0;
        if let Some(c) = &mut e.collection_evidence {
            c.evaluated_at = 0;
        }
        e
    }
    a.iter().map(stable).eq(b.iter().map(stable))
}
pub(super) fn empty_session(
    definition: &PersonalChannelDefinitionV2,
) -> PersonalChannelSessionV2 {
    PersonalChannelSessionV2 {
        id: Uuid::now_v7(),
        channel_id: definition.id,
        schema_version: PERSONAL_CHANNEL_SCHEMA_VERSION,
        revision: 0,
        definition_revision: definition.revision,
        scheduler_revision: 0,
        status: PersonalSessionStatus::Paused,
        round: new_personal_round(
            &definition.sources,
            definition.source_order,
            0,
        ),
        current_turn: None,
        previous_item: None,
        next_item: None,
        item_replay: false,
        item_index: 0,
        position_ms: 0,
        duration_ms: None,
        ticket: None,
        source_states: definition
            .sources
            .iter()
            .map(|s| PersonalSourceState {
                source_id: s.source_id,
                traversal_revision: 0,
                state: SourceReadiness::Waiting,
                suspended_turn_id: None,
            })
            .collect(),
        future: ChannelForecastV2::default(),
    }
}
async fn load_traversals_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    channel: Uuid,
) -> Result<BTreeMap<Uuid, PersonalTraversal>> {
    let rows=sqlx::query!("SELECT source_id,traversal FROM channel_source_states WHERE owner_id=$1 AND channel_id=$2 ORDER BY source_id" ,owner,channel).fetch_all(&mut **tx).await?;
    rows.into_iter()
        .map(|r| {
            Ok((
                r.source_id.clone(),
                serde_json::from_value(r.traversal.clone())?,
            ))
        })
        .collect()
}
async fn store_traversal_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    channel: Uuid,
    source: Uuid,
    traversal: &PersonalTraversal,
    suspended: Option<Uuid>,
) -> Result<()> {
    sqlx::query!("INSERT INTO channel_source_states(owner_id,channel_id,source_id,revision,traversal,suspended_turn_id) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(owner_id,channel_id,source_id) DO UPDATE SET revision=EXCLUDED.revision,traversal=EXCLUDED.traversal,suspended_turn_id=EXCLUDED.suspended_turn_id" ,owner,channel,source,ledger::signed(traversal.revision)?,serde_json::to_value(traversal)?,suspended).execute(&mut **tx).await?;
    Ok(())
}
async fn persist_cursors_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    channel: Uuid,
    cursors: &BTreeMap<String, PersonalCursorSnapshot>,
) -> Result<()> {
    for cursor in cursors.values() {
        let inserted=sqlx::query!("INSERT INTO channel_shared_cursors(owner_id,cursor_id,channel_id,canonical_key,cycle,revision,initialized_from,initialization_provenance) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(owner_id,channel_id,canonical_key) DO NOTHING" ,owner,cursor.cursor_id,channel,&cursor.canonical_key,ledger::signed(cursor.cycle)?,ledger::signed(cursor.revision)?,match cursor.initialized_from {IndependentStart::Beginning=>"beginning",IndependentStart::FromOrdinary=>"from_ordinary"},serde_json::to_value(&cursor.items)?).execute(&mut **tx).await?.rows_affected();
        if inserted == 0 {
            continue;
        }
        for (key, p) in &cursor.items {
            sqlx::query!("INSERT INTO channel_item_progress(owner_id,cursor_id,cycle,canonical_media_key,position_ms,duration_ms,is_completed) VALUES($1,$2,$3,$4,$5,$6,$7)" ,owner,cursor.cursor_id,ledger::signed(cursor.cycle)?,key,ledger::signed(p.position_ms)?,p.duration_ms.map(ledger::signed).transpose()?,p.completed).execute(&mut **tx).await?;
        }
    }
    Ok(())
}
fn check_initialization(
    entries: &[SourceEntry],
    initialization: &[CursorInitialization],
) -> Result<()> {
    if entries.iter().any(|s| {
        s.progress_policy == ChannelProgressPolicy::Independent
            && matches!(s.source, PersonalChannelSource::Collection { .. })
            && s.independent_start.is_none()
    }) || initialization
        .iter()
        .any(|i| i.disposition == InitializationDisposition::RequiresChoice)
    {
        return Err(invalid("channel_starting_point_required"));
    }
    Ok(())
}

impl PostgresChannelRepository {
    pub(super) async fn personal_kind_on(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        id: Uuid,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar!("SELECT COALESCE(document->>'kind','finite')='personal' AS \"personal!\" FROM readable_channels WHERE owner_id=$1 AND id=$2" ,owner,id).fetch_optional(&mut **tx).await?.unwrap_or(false))
    }
    pub(super) async fn load_personal_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        id: Uuid,
    ) -> Result<StoredPersonal> {
        let value=sqlx::query_scalar!("SELECT document AS \"document!\" FROM readable_channels WHERE owner_id=$1 AND id=$2 AND document->>'kind'='personal'" ,owner,id).fetch_optional(&mut **tx).await?.ok_or_else(not_found)?;
        let mut stored: StoredPersonal = serde_json::from_value(value)?;
        project_navigation_on(tx, owner, &mut stored).await?;
        Ok(stored)
    }
    pub(super) async fn store_personal_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        stored: &StoredPersonal,
    ) -> Result<()> {
        let def = serde_json::to_value(&stored.definition)?;
        let document = serde_json::to_value(stored)?;
        let refresh = sqlx::query_scalar!(
            r#"INSERT INTO channels(id,owner_id,document,personal_follow_role,personal_archived) VALUES($1,$2,$3,$4,$5)
               ON CONFLICT(owner_id,id) DO UPDATE SET document=EXCLUDED.document,personal_follow_role=EXCLUDED.personal_follow_role,personal_archived=EXCLUDED.personal_archived,updated_at=now()
               WHERE channels.published_by IS NULL OR
                 channels.document #>> '{definition,revision}'=EXCLUDED.document #>> '{definition,revision}'
               RETURNING (visibility<>'private' AND published_by IS NULL AND
                 viewer_template #>> '{definition,revision}' IS DISTINCT FROM document #>> '{definition,revision}') AS "refresh!""#,
            stored.definition.id, owner, &document, stored.definition.follow_role.map(|_| "normal_personal"), stored.definition.archived
        ).fetch_optional(&mut **tx).await?.ok_or_else(||conflict("channel_authority_changed"))?;
        if refresh {
            publication::refresh(tx, owner, stored.definition.id, &document)
                .await?;
        }
        sqlx::query!("INSERT INTO channel_definition_versions(channel_id,revision,owner_id,document) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING" ,stored.definition.id,ledger::signed(stored.definition.revision)?,owner,&def).execute(&mut **tx).await?;
        let accepted=sqlx::query_scalar!("SELECT document FROM channel_definition_versions WHERE channel_id=$1 AND revision=$2 AND owner_id=$3" ,stored.definition.id,ledger::signed(stored.definition.revision)?,owner).fetch_one(&mut **tx).await?;
        if accepted != def {
            return Err(conflict("channel_definition_revision_reused"));
        }
        Ok(())
    }
    pub async fn personal_preview(
        &self,
        owner: Uuid,
        request: PersonalChannelPreviewRequest,
        negotiation: ChannelNegotiation,
    ) -> Result<PersonalChannelPreviewV2> {
        Ok(self
            .personal_preview_with_selections(owner, request, negotiation, &[])
            .await?
            .preview)
    }
    pub async fn selection_preview(
        &self,
        owner: Uuid,
        request: SelectionAwarePersonalPreviewRequestV1,
        negotiation: ChannelNegotiation,
    ) -> Result<SelectionAwarePersonalPreviewV1> {
        if request.version != INDEPENDENT_SELECTION_VERSION {
            return Err(conflict(
                "channel_independent_selection_upgrade_required",
            ));
        }
        if negotiation.collection_source_version
            != Some(COLLECTION_SOURCE_VERSION)
        {
            return Err(conflict("channel_source_upgrade_required"));
        }
        self.personal_preview_with_selections(
            owner,
            request.preview,
            negotiation,
            &request.edits,
        )
        .await
    }
    async fn personal_preview_with_selections(
        &self,
        owner: Uuid,
        request: PersonalChannelPreviewRequest,
        negotiation: ChannelNegotiation,
        edits: &[IndependentSelectionEditV1],
    ) -> Result<SelectionAwarePersonalPreviewV1> {
        use super::super::transaction_retry::{
            TransactionIsolation, retry_transaction,
        };
        let edits = edits.to_vec();
        retry_transaction(
            &self.pool,
            TransactionIsolation::RepeatableRead,
            "channel_retry",
            |tx| {
                let repository = self.clone();
                let request = request.clone();
                let edits = edits.clone();
                Box::pin(async move {
                    repository
                        .personal_preview_with_selections_on(
                            tx,
                            owner,
                            request,
                            negotiation,
                            &edits,
                        )
                        .await
                })
            },
        )
        .await
    }

    async fn personal_preview_with_selections_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        request: PersonalChannelPreviewRequest,
        negotiation: ChannelNegotiation,
        edits: &[IndependentSelectionEditV1],
    ) -> Result<SelectionAwarePersonalPreviewV1> {
        require_personal(negotiation)?;
        require_collection(&request.draft.sources, negotiation)?;
        if request.channel_id.is_some() {
            validate_personal_update_draft(&request.draft)
        } else {
            validate_personal_draft(&request.draft)
        }
        .map_err(contract_error)?;

        self.lock_mode(owner, tx).await?;
        if let Some(id) = request.channel_id {
            publication::require_author(tx, owner, id).await?;
        }
        let corpus = corpus_on(tx, owner).await?;
        let (sources, notices) = resolve_sources_on(
            self,
            tx,
            &corpus,
            &request.draft.sources,
            SourceRead::Individual,
        )
        .await?;
        PostgresWatchStatusRepository::lock_watch_account(tx, owner).await?;
        let existing = if let Some(id) = request.channel_id {
            let existing = self.load_personal_on(tx, owner, id).await?;
            if request.expected_definition_revision
                != Some(existing.definition.revision)
            {
                return Err(conflict("channel_definition_changed"));
            }
            Some(existing)
        } else {
            if request.expected_definition_revision.is_some() {
                return Err(invalid("channel_revision_without_id"));
            }
            None
        };
        let selector_plan = independent_selection::plan_on(
            tx,
            &corpus,
            request.channel_id,
            &sources,
            edits,
        )
        .await?;
        let mut cursors = if let Some(id) = request.channel_id {
            load_cursors_on(tx, owner, id).await?
        } else {
            BTreeMap::new()
        };
        let initialization = initialize_cursors(&sources, &mut cursors, false);
        let preview_id = Uuid::now_v7();
        let mut definition_revision =
            existing.as_ref().map_or(0, |s| s.definition.revision);
        bump(&mut definition_revision)?;
        let definition = PersonalChannelDefinitionV2 {
            id: request.channel_id.unwrap_or(preview_id),
            schema_version: 2,
            revision: definition_revision,
            title: request.draft.title.trim().into(),
            archived: false,
            source_order: request.draft.source_order,
            turn_length: request.draft.turn_length,
            sources: request.draft.sources.clone(),
            follow_role: existing
                .as_ref()
                .and_then(|s| s.definition.follow_role),
        };
        let mut session = existing
            .as_ref()
            .map_or_else(|| empty_session(&definition), |s| s.session.clone());
        let expected_scheduler_revision = session.scheduler_revision;
        if let Some(existing) = &existing {
            reconcile_personal_round(
                &mut session.round,
                &existing.definition,
                &definition,
            );
        }
        bump(&mut session.scheduler_revision)?;
        session.definition_revision = definition.revision;
        let traversals = if request.channel_id.is_some() {
            load_traversals_on(tx, owner, definition.id).await?
        } else {
            BTreeMap::new()
        };
        let watch_revision = ledger::watch_revision_on(tx, owner).await?;
        let forecast = simulate_forecast(
            &definition,
            &session,
            &sources,
            &traversals,
            &cursors,
            watch_revision,
            &corpus,
            PERSONAL_MAX_FORECAST_ITEMS,
            notices.clone(),
            tx,
            Some(&selector_plan.proposed),
        )
        .await?;
        let source_evidence = sources
            .iter()
            .map(|s| s.evidence.clone())
            .collect::<Vec<_>>();
        let mut stable_evidence = source_evidence.clone();
        for e in &mut stable_evidence {
            e.evaluated_at = 0;
            if let Some(c) = &mut e.collection_evidence {
                c.evaluated_at = 0;
            }
        }
        let content_hash=channel_content_hash(&json!({"draft":request.draft,"channel_id":request.channel_id,"expected_revision":request.expected_definition_revision,
            "sources":stable_evidence,"initialization":initialization,"watch_revision":watch_revision,"round":session.round,"expected_scheduler_revision":expected_scheduler_revision,"selectors":selector_plan})).map_err(contract_error)?;
        let mut warnings = notices;
        for init in &initialization {
            if init.disposition == InitializationDisposition::RequiresChoice {
                warnings.push(SourceNotice {
                    source_id: init.source_id,
                    state: SourceReadiness::NeedsStartingPoint,
                    code: "channel_starting_point_required".into(),
                    message: "Choose where independent progress begins.".into(),
                });
            }
        }
        let preview = PersonalChannelPreviewV2 {
            schema_version: 2,
            preview_id,
            expires_at: Utc::now().timestamp_millis() + 600_000,
            content_hash,
            channel_id: request.channel_id,
            expected_definition_revision: request.expected_definition_revision,
            draft: request.draft,
            source_evidence,
            initialization,
            forecast,
            warnings,
        };
        sqlx::query!("INSERT INTO channel_previews(id,owner_id,document,expires_at) VALUES($1,$2,$3,$4)" ,preview_id,owner,json!({"kind":"personal","preview":preview,"candidate_round":session.round,"expected_scheduler_revision":expected_scheduler_revision,"selector_plan":selector_plan}),chrono::DateTime::from_timestamp_millis(preview.expires_at).ok_or_else(||invalid("channel_preview_expiry"))?).execute(&mut **tx).await?;
        let selections = independent_selection::qualified_on(
            tx,
            &corpus,
            &selector_plan.proposed,
            &independent_selection::membership(&sources),
        )
        .await?;
        let result = SelectionAwarePersonalPreviewV1 {
            version: INDEPENDENT_SELECTION_VERSION,
            channel_id: preview.channel_id,
            expected_definition_revision: preview.expected_definition_revision,
            preview,
            selections,
        };

        Ok(result)
    }
    pub async fn save_personal(
        &self,
        owner: Uuid,
        request: SaveChannelRequest,
        negotiation: ChannelNegotiation,
    ) -> Result<PersonalChannelDefinitionV2> {
        self.accept_personal(
            owner,
            None,
            request.preview_id,
            request.command_id,
            None,
            negotiation,
        )
        .await
    }
    pub async fn update_personal(
        &self,
        owner: Uuid,
        id: Uuid,
        request: UpdateChannelRequest,
        negotiation: ChannelNegotiation,
    ) -> Result<PersonalChannelDefinitionV2> {
        self.accept_personal(
            owner,
            Some(id),
            request.preview_id,
            request.command_id,
            Some(request.expected_revision),
            negotiation,
        )
        .await
    }
    async fn accept_personal(
        &self,
        owner: Uuid,
        id: Option<Uuid>,
        preview_id: Uuid,
        command_id: Uuid,
        expected: Option<u64>,
        negotiation: ChannelNegotiation,
    ) -> Result<PersonalChannelDefinitionV2> {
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
                    repository
                        .accept_personal_on(
                            tx,
                            owner,
                            id,
                            preview_id,
                            command_id,
                            expected,
                            negotiation,
                        )
                        .await
                })
            },
        )
        .await
    }

    async fn accept_personal_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        id: Option<Uuid>,
        preview_id: Uuid,
        command_id: Uuid,
        expected: Option<u64>,
        negotiation: ChannelNegotiation,
    ) -> Result<PersonalChannelDefinitionV2> {
        require_personal(negotiation)?;

        self.lock_mode(owner, tx).await?;
        if let Some(id) = id {
            publication::require_author(tx, owner, id).await?;
        }
        let corpus = corpus_on(tx, owner).await?;
        let input = json!({"accept_personal":{"id":id,"preview_id":preview_id,"expected_revision":expected}});
        if let Some(value) = receipt(owner, command_id, &input, tx).await? {
            let definition: PersonalChannelDefinitionV2 =
                serde_json::from_value(value)?;
            resolve_sources_on(
                self,
                tx,
                &corpus,
                &definition.sources,
                SourceRead::Individual,
            )
            .await?;
            return Ok(definition);
        }
        let value=sqlx::query_scalar!("SELECT document FROM channel_previews WHERE owner_id=$1 AND id=$2 AND expires_at>now() AND document->>'kind'='personal'" ,owner,preview_id).fetch_optional(&mut **tx).await?.ok_or_else(||conflict("channel_preview_stale"))?;
        let preview: PersonalChannelPreviewV2 =
            serde_json::from_value(value["preview"].clone())?;
        let expected_scheduler_revision = value
            .get("expected_scheduler_revision")
            .and_then(Value::as_u64)
            .ok_or_else(|| conflict("channel_preview_stale"))?;
        let accepted_round: RoundState = serde_json::from_value(
            value
                .get("candidate_round")
                .cloned()
                .ok_or_else(|| conflict("channel_preview_stale"))?,
        )
        .map_err(|_| conflict("channel_preview_stale"))?;
        if preview.channel_id != id
            || preview.expected_definition_revision != expected
        {
            return Err(conflict("channel_preview_stale"));
        }
        require_collection(&preview.draft.sources, negotiation)?;
        if id.is_some() {
            validate_personal_update_draft(&preview.draft)
        } else {
            validate_personal_draft(&preview.draft)
        }
        .map_err(contract_error)?;
        let mut stored = if let Some(id) = id {
            let item = self.load_personal_on(tx, owner, id).await?;
            if Some(item.definition.revision) != expected {
                return Err(conflict("channel_definition_changed"));
            }
            item
        } else {
            let definition = PersonalChannelDefinitionV2 {
                id: Uuid::now_v7(),
                schema_version: 2,
                revision: 0,
                title: String::new(),
                archived: false,
                source_order: preview.draft.source_order,
                turn_length: preview.draft.turn_length,
                sources: Vec::new(),
                follow_role: None,
            };
            StoredPersonal {
                kind: "personal".into(),
                navigation: PersonalNavigation::default(),
                session: empty_session(&definition),
                definition,
            }
        };
        if stored.session.scheduler_revision != expected_scheduler_revision {
            return Err(conflict("channel_preview_stale"));
        }
        let (sources, _) = resolve_sources_on(
            self,
            tx,
            &corpus,
            &preview.draft.sources,
            SourceRead::Individual,
        )
        .await?;
        let current_selectors = if id.is_some() {
            independent_selection::load_on(tx, owner, stored.definition.id)
                .await?
        } else {
            SelectorMap::new()
        };
        let selector_plan: SelectorPlan =
            if let Some(plan) = value.get("selector_plan") {
                serde_json::from_value(plan.clone())
                    .map_err(|_| conflict("channel_preview_stale"))?
            } else {
                // Old cached previews are safe only while no selector existed.
                if !current_selectors.is_empty() {
                    return Err(conflict("channel_preview_stale"));
                }
                SelectorPlan::default()
            };
        if selector_plan.base != current_selectors {
            return Err(conflict("channel_preview_stale"));
        }
        PostgresWatchStatusRepository::lock_watch_account(tx, owner).await?;
        let mut cursors =
            load_cursors_on(tx, owner, stored.definition.id).await?;
        let initialization = initialize_cursors(&sources, &mut cursors, true);
        check_initialization(&preview.draft.sources, &initialization)?;
        let evidence = sources
            .iter()
            .map(|s| s.evidence.clone())
            .collect::<Vec<_>>();
        let mut compare = initialization.clone();
        for init in &mut compare {
            if init.disposition == InitializationDisposition::Initialize {
                init.cursor_id = None;
                init.cursor_revision = None;
            }
        }
        if !same_evidence(&evidence, &preview.source_evidence)
            || compare != preview.initialization
            || ledger::watch_revision_on(tx, owner).await?
                != preview.forecast.watch_revision
        {
            return Err(conflict("channel_preview_stale"));
        }
        bump(&mut stored.definition.revision)?;
        stored.definition.title = preview.draft.title.trim().into();
        stored.definition.source_order = preview.draft.source_order;
        stored.definition.turn_length = preview.draft.turn_length;
        stored.definition.sources = preview.draft.sources;
        stored.session.definition_revision = stored.definition.revision;
        bump(&mut stored.session.scheduler_revision)?;
        stored.session.round = accepted_round;
        let mut traversals =
            load_traversals_on(tx, owner, stored.definition.id).await?;
        self.store_personal_on(tx, owner, &stored).await?; // establishes cursor FKs
        persist_cursors_on(tx, owner, stored.definition.id, &cursors).await?;
        for source in &sources {
            let traversal =
                traversals.entry(source.entry.source_id).or_default();
            reconcile_personal_traversal(traversal, source)
                .map_err(contract_error)?;
            let suspended = stored
                .session
                .source_states
                .iter()
                .find(|s| s.source_id == source.entry.source_id)
                .and_then(|s| s.suspended_turn_id);
            store_traversal_on(
                tx,
                owner,
                stored.definition.id,
                source.entry.source_id,
                traversal,
                suspended,
            )
            .await?;
            if !stored
                .session
                .source_states
                .iter()
                .any(|s| s.source_id == source.entry.source_id)
            {
                stored.session.source_states.push(PersonalSourceState {
                    source_id: source.entry.source_id,
                    traversal_revision: traversal.revision,
                    state: SourceReadiness::Waiting,
                    suspended_turn_id: None,
                });
            }
        }
        independent_selection::persist_on(
            tx,
            owner,
            stored.definition.id,
            stored.definition.revision,
            &selector_plan,
        )
        .await?;
        stored.session.future = simulate_forecast(
            &stored.definition,
            &stored.session,
            &sources,
            &traversals,
            &cursors,
            preview.forecast.watch_revision,
            &corpus,
            PERSONAL_MAX_FORECAST_ITEMS,
            Vec::new(),
            tx,
            None,
        )
        .await?;
        self.store_personal_on(tx, owner, &stored).await?;
        write_receipt(
            owner,
            command_id,
            input,
            serde_json::to_value(&stored.definition)?,
            tx,
        )
        .await?;

        Ok(stored.definition)
    }
    pub async fn personal_get(
        &self,
        owner: Uuid,
        id: Uuid,
        negotiation: ChannelNegotiation,
    ) -> Result<PersonalChannelDefinitionV2> {
        require_personal(negotiation)?;
        let mut tx = self.source_transaction().await?;
        let corpus = corpus_on(&mut tx, owner).await?;
        let stored = self.load_personal_on(&mut tx, owner, id).await?;
        require_collection(&stored.definition.sources, negotiation)?;
        resolve_sources_on(
            self,
            &mut tx,
            &corpus,
            &stored.definition.sources,
            SourceRead::Individual,
        )
        .await?;
        tx.commit().await?;
        Ok(stored.definition)
    }
    pub async fn personal_forecast(
        &self,
        owner: Uuid,
        id: Uuid,
        query: ChannelForecastQuery,
    ) -> Result<ChannelForecastV2> {
        let negotiation = ChannelNegotiation {
            personal_channels_version: query.personal_channels_version,
            collection_source_version: query.collection_source_version,
        };
        require_personal(negotiation)?;
        let limit =
            query.limit.unwrap_or(PERSONAL_MAX_FORECAST_ITEMS as u16) as usize;
        if limit == 0 || limit > PERSONAL_MAX_FORECAST_ITEMS {
            return Err(invalid("channel_forecast_limit_exceeded"));
        }
        let mut tx = self.source_transaction().await?;
        let corpus = corpus_on(&mut tx, owner).await?;
        let stored = self.load_personal_on(&mut tx, owner, id).await?;
        require_collection(&stored.definition.sources, negotiation)?;
        let (sources, notices) = resolve_sources_on(
            self,
            &mut tx,
            &corpus,
            &stored.definition.sources,
            SourceRead::IndividualWithNotices,
        )
        .await?;
        let mut cursors = load_cursors_on(&mut tx, owner, id).await?;
        initialize_cursors(&sources, &mut cursors, false);
        let traversals = load_traversals_on(&mut tx, owner, id).await?;
        let forecast = simulate_forecast(
            &stored.definition,
            &stored.session,
            &sources,
            &traversals,
            &cursors,
            ledger::watch_revision_on(&mut tx, owner).await?,
            &corpus,
            limit,
            notices,
            &mut tx,
            None,
        )
        .await?;
        tx.commit().await?;
        Ok(forecast)
    }
    pub async fn personal_session(
        &self,
        owner: Uuid,
        id: Uuid,
        negotiation: ChannelNegotiation,
    ) -> Result<PersonalChannelSessionV2> {
        require_personal(negotiation)?;
        let mut tx = self.source_transaction().await?;
        let corpus = corpus_on(&mut tx, owner).await?;
        let mut stored = self.load_personal_on(&mut tx, owner, id).await?;
        require_collection(&stored.definition.sources, negotiation)?;
        let (sources, notices) = resolve_sources_on(
            self,
            &mut tx,
            &corpus,
            &stored.definition.sources,
            SourceRead::IndividualWithNotices,
        )
        .await?;
        let mut cursors = load_cursors_on(&mut tx, owner, id).await?;
        initialize_cursors(&sources, &mut cursors, false);
        let traversals = load_traversals_on(&mut tx, owner, id).await?;
        stored.session.future = simulate_forecast(
            &stored.definition,
            &stored.session,
            &sources,
            &traversals,
            &cursors,
            ledger::watch_revision_on(&mut tx, owner).await?,
            &corpus,
            PERSONAL_MAX_FORECAST_ITEMS,
            notices,
            &mut tx,
            None,
        )
        .await?;
        stored.session =
            disclose_session_on(&mut tx, &corpus, stored.session).await?;
        tx.commit().await?;
        Ok(stored.session)
    }
    /// The saved position of a channel whose programming cannot be resolved
    /// at present. Its empty forecast is stale, so a client asks again.
    async fn saved_personal_session(
        &self,
        owner: Uuid,
        id: Uuid,
        negotiation: ChannelNegotiation,
    ) -> Result<PersonalChannelSessionV2> {
        let mut tx = self.source_transaction().await?;
        let corpus = corpus_on(&mut tx, owner).await?;
        let stored = self.load_personal_on(&mut tx, owner, id).await?;
        let sources = &stored.definition.sources;
        require_collection(sources, negotiation)?;
        let mut query = read::SourceQuery::default();
        query.include(sources).map_err(contract_error)?;
        if !query.readable_on(&mut tx, &corpus).await?.includes(sources) {
            return Err(not_found());
        }
        let mut session = stored.session;
        session.future = ChannelForecastV2 {
            definition_revision: stored.definition.revision,
            scheduler_revision: session.scheduler_revision,
            policy_revision: corpus.policy_revision(),
            corpus_revision: corpus.corpus_revision(),
            evaluated_at: Utc::now().timestamp_millis(),
            refresh_after_ms: PERSONAL_REFRESH_AFTER_MS,
            stale: true,
            ..Default::default()
        };
        let session = disclose_session_on(&mut tx, &corpus, session).await?;
        tx.commit().await?;
        Ok(session)
    }
    pub async fn archive_personal(
        &self,
        owner: Uuid,
        id: Uuid,
        request: ArchiveChannelRequest,
        negotiation: ChannelNegotiation,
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
                        .archive_personal_on(
                            tx,
                            owner,
                            id,
                            request,
                            negotiation,
                        )
                        .await
                })
            },
        )
        .await
    }

    async fn archive_personal_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        id: Uuid,
        request: ArchiveChannelRequest,
        negotiation: ChannelNegotiation,
    ) -> Result<CollectionChannelArchiveReceipt> {
        require_personal(negotiation)?;

        let mode = self.lock_mode(owner, tx).await?;
        publication::require_author(tx, owner, id).await?;
        let mut stored = self.load_personal_on(tx, owner, id).await?;
        if stored.definition.revision != request.expected_revision {
            return Err(conflict("channel_definition_changed"));
        }
        if mode.active_channel_id == Some(id) {
            return Err(conflict("channel_exit_before_archive"));
        }
        bump(&mut stored.definition.revision)?;
        stored.definition.archived = request.archived;
        self.store_personal_on(tx, owner, &stored).await?;
        let response = CollectionChannelArchiveReceipt {
            channel_id: id,
            revision: stored.definition.revision,
            archived: stored.definition.archived,
        };

        Ok(response)
    }
}

// Persisted recovery state belongs to the account, but a response must not
// disclose a revoked committed item or carry an executable stale permit.
async fn disclose_session_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    mut session: PersonalChannelSessionV2,
) -> Result<PersonalChannelSessionV2> {
    if session.future.policy_revision != corpus.policy_revision()
        || session.future.corpus_revision != corpus.corpus_revision()
    {
        session.future.turns.clear();
        session.future.stale = true;
    }
    for projected in [&mut session.previous_item, &mut session.next_item] {
        if let Some(item) = projected {
            let valid =
                match ledger::resolve_on(tx, corpus, item.media_id).await {
                    Ok((_, key)) => key == item.canonical_media_key,
                    Err(MediaError::NotFound(_))
                    | Err(MediaError::Conflict(_)) => false,
                    Err(error) => return Err(error),
                };
            if !valid {
                *projected = None;
            }
        }
    }
    if let Some(turn) = &mut session.current_turn {
        for (index, item) in turn.items.iter_mut().enumerate() {
            let valid =
                match ledger::resolve_on(tx, corpus, item.media_id).await {
                    Ok((_, key)) => key == item.canonical_media_key,
                    Err(MediaError::NotFound(_))
                    | Err(MediaError::Conflict(_)) => false,
                    Err(error) => return Err(error),
                };
            if !valid {
                redact_item(
                    item,
                    "channel_item_unavailable",
                    "This item is no longer available.",
                );
                if index == usize::from(session.item_index) {
                    session.status = PersonalSessionStatus::NeedsAttention;
                    session.position_ms = 0;
                    session.duration_ms = None;
                }
            }
        }
    }
    Ok(session)
}

fn redact_item(item: &mut CommittedTurnItem, code: &str, message: &str) {
    item.title = "Unavailable item".into();
    item.duration_ms = None;
    item.initial_position_ms = 0;
    item.notice = Some(ChannelItemNotice {
        code: code.into(),
        message: message.into(),
    });
}

async fn disclose_command_session_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    session: PersonalChannelSessionV2,
) -> Result<PersonalChannelSessionV2> {
    let mut disclosure_tx = tx.begin().await?;
    match disclose_session_on(&mut disclosure_tx, corpus, session.clone()).await
    {
        Ok(session) => {
            disclosure_tx.commit().await?;
            Ok(session)
        }
        Err(error) => {
            disclosure_tx.rollback().await?;
            if super::super::transaction_retry::is_transaction_retry(&error) {
                return Err(error);
            }
            tracing::error!(error=%error, "Personal command disclosure failed after accepting current state");
            let mut session = session;
            if let Some(turn) = &mut session.current_turn {
                for item in &mut turn.items {
                    redact_item(
                        item,
                        "channel_item_resolution_failed",
                        "This item could not be checked. Retry or skip this turn.",
                    );
                }
            }
            session.ticket = None;
            session.previous_item = None;
            session.next_item = None;
            session.future.turns.clear();
            session.future.stale = true;
            session.status = PersonalSessionStatus::NeedsAttention;
            session.position_ms = 0;
            session.duration_ms = None;
            Ok(session)
        }
    }
}

// Only future/suspended visits reconcile shared changes. The active committed
// turn continues using its captured positions and whole-turn membership.
fn pending_progress(
    item: &CommittedTurnItem,
    source: &PersonalProgrammingSource,
    cursors: &BTreeMap<String, PersonalCursorSnapshot>,
) -> (bool, Option<(u64, Option<u64>)>) {
    if item.progress_policy == ChannelProgressPolicy::Independent {
        if let Some(cursor) =
            cursors.get(&item.canonical_media_key.cursor_key())
        {
            if Some(cursor.cycle) != item.cursor_cycle {
                return (true, None);
            }
            if let Some(progress) =
                cursor.items.get(&item.canonical_media_key.storage_key())
            {
                return (
                    progress.completed && !progress.viewing_open,
                    Some((progress.position_ms, progress.duration_ms)),
                );
            }
        }
    } else if let Some(progress) = source
        .members
        .iter()
        .flat_map(|m| &m.items)
        .find(|i| i.item.canonical_media_key == item.canonical_media_key)
    {
        return (
            progress.ordinary_completed,
            Some((progress.item.resume_position_ms, progress.item.duration_ms)),
        );
    }
    (false, None)
}
async fn suspended_progress_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    item: &CommittedTurnItem,
    position: i64,
    duration: Option<i64>,
    ordinary_revision: Option<i64>,
    source: &PersonalProgrammingSource,
    cursors: &BTreeMap<String, PersonalCursorSnapshot>,
) -> Result<(bool, (u64, Option<u64>))> {
    let (superseded, shared) = pending_progress(item, source, cursors);
    let captured = (u64_from(position)?, duration.map(u64_from).transpose()?);
    if item.progress_policy == ChannelProgressPolicy::Independent {
        return Ok((superseded, shared.unwrap_or(captured)));
    }
    let current = sqlx::query_scalar!("SELECT revision FROM watch_ordinary_mutations WHERE owner_id=$1 AND canonical_media_key=$2", owner, item.canonical_media_key.storage_key()).fetch_optional(&mut **tx).await?.unwrap_or(0);
    Ok((
        superseded,
        if Some(current) == ordinary_revision {
            captured
        } else {
            shared.unwrap_or(captured)
        },
    ))
}
fn simulate_completion(
    planned: &ScheduledPersonalItem,
    policy: ChannelProgressPolicy,
    sources: &mut [PersonalProgrammingSource],
    traversals: &mut BTreeMap<Uuid, PersonalTraversal>,
    cursors: &mut BTreeMap<String, PersonalCursorSnapshot>,
    source_id: Uuid,
) {
    traversals.insert(source_id, planned.traversal_after.clone());
    if policy == ChannelProgressPolicy::Independent {
        if let Some(cursor) = cursors.get_mut(&planned.member_key) {
            cursor.items.insert(
                planned.item.canonical_media_key.storage_key(),
                PersonalItemProgress {
                    completed: true,
                    ..Default::default()
                },
            );
        }
    } else {
        for source in sources {
            for item in source.members.iter_mut().flat_map(|m| &mut m.items) {
                if item.item.canonical_media_key
                    == planned.item.canonical_media_key
                {
                    item.ordinary_completed = true;
                }
            }
        }
    }
}

async fn simulate_forecast(
    definition: &PersonalChannelDefinitionV2,
    session: &PersonalChannelSessionV2,
    sources: &[PersonalProgrammingSource],
    traversals: &BTreeMap<Uuid, PersonalTraversal>,
    cursors: &BTreeMap<String, PersonalCursorSnapshot>,
    watch_revision: u64,
    corpus: &AuthorizedCorpus,
    limit: usize,
    mut notices: Vec<SourceNotice>,
    tx: &mut Transaction<'_, Postgres>,
    selector_override: Option<&SelectorMap>,
) -> Result<ChannelForecastV2> {
    let selectors = if let Some(selectors) = selector_override {
        selectors.clone()
    } else {
        independent_selection::load_on(tx, corpus.account_id(), definition.id)
            .await?
    };
    let mut round = session.round.clone();
    let mut traversals = traversals.clone();
    let mut cursors = cursors.clone();
    let mut sources = sources.to_vec();
    // Finish the protected current turn on copies before forecasting future turns.
    if let Some(turn) = &session.current_turn {
        let prior = load_turn_on(tx, corpus.account_id(), turn.turn_id).await?;
        for planned in prior.plan.items.iter().skip(session.item_index as usize)
        {
            simulate_completion(
                planned,
                turn.progress_policy,
                &mut sources,
                &mut traversals,
                &mut cursors,
                turn.source_id,
            );
        }
    }
    let mut suspended = BTreeMap::new();
    for state in &session.source_states {
        if let Some(id) = state.suspended_turn_id {
            let prior = load_turn_on(tx, corpus.account_id(), id).await?;
            let indices = sqlx::query!("SELECT item_index,position_ms,duration_ms,ordinary_revision_at_suspend FROM channel_turn_item_states WHERE owner_id=$1 AND turn_id=$2 AND state='pending' ORDER BY item_index", corpus.account_id(), id).fetch_all(&mut **tx).await?;
            suspended.insert(state.source_id, (prior, indices));
        }
    }
    let mut turns = Vec::new();
    let mut item_count = 0;
    let mut empty_rounds = 0;
    while item_count < limit && empty_rounds < 2 {
        if round.next_index as usize >= round.source_ids.len() {
            round = next_round(&round, definition).map_err(contract_error)?;
            empty_rounds += 1;
        }
        if round.source_ids.is_empty() {
            break;
        }
        let id = round.source_ids[round.next_index as usize];
        round.next_index += 1;
        let Some(source) =
            sources.iter().find(|s| s.entry.source_id == id).cloned()
        else {
            continue;
        };
        let traversal = traversals.entry(id).or_default();
        let resumed = if let Some((prior, indices)) = suspended.remove(&id) {
            let mut plan = prior.plan.clone();
            plan.repeat_keys.clear();
            plan.items.clear();
            for state in indices {
                let index = state.item_index as usize;
                let item = &prior.turn.items[index];
                let (superseded, position) = suspended_progress_on(
                    tx,
                    corpus.account_id(),
                    item,
                    state.position_ms,
                    state.duration_ms,
                    state.ordinary_revision_at_suspend,
                    &source,
                    &cursors,
                )
                .await?;
                if superseded {
                    if plan.items.is_empty() {
                        *traversal = prior.plan.items[index as usize]
                            .traversal_after
                            .clone();
                    }
                    continue;
                }
                let mut planned = prior.plan.items[index as usize].clone();
                planned.item.resume_position_ms = position.0;
                planned.item.duration_ms =
                    position.1.or(planned.item.duration_ms);
                plan.items.push(planned);
            }
            (!plan.items.is_empty()).then_some(plan)
        } else {
            None
        };
        let plan = match resumed {
            Some(plan) => Some(plan),
            None => schedule_personal_turn(
                &independent_selection::filtered(&source, &selectors),
                traversal,
                &cursors,
                definition.turn_length,
            )
            .map_err(contract_error)?,
        };
        let Some(plan) = plan else {
            if !notices.iter().any(|n| n.source_id == id) {
                notices.push(SourceNotice {
                    source_id: id,
                    state: SourceReadiness::Waiting,
                    code: "channel_source_waiting".into(),
                    message: "Waiting for eligible items.".into(),
                });
            }
            continue;
        };
        empty_rounds = 0;
        for key in &plan.repeat_keys {
            if let Some(c) = cursors.get_mut(key) {
                bump(&mut c.cycle)?;
                c.items.clear();
            }
        }
        let key = channel_content_hash(&(round.round_id, id, &plan))
            .map_err(contract_error)?;
        let display = plan
            .items
            .iter()
            .take(limit - item_count)
            .map(|i| i.item.clone())
            .collect::<Vec<_>>();
        item_count += display.len();
        turns.push(ForecastTurn {
            preview_turn_key: key,
            source_id: id,
            progress_policy: source.entry.progress_policy,
            partial: plan.partial || display.len() < plan.items.len(),
            items: display,
        });
        for planned in &plan.items {
            simulate_completion(
                planned,
                source.entry.progress_policy,
                &mut sources,
                &mut traversals,
                &mut cursors,
                id,
            );
        }
    }
    let hash = channel_content_hash(&(
        definition,
        session.scheduler_revision,
        &session.round,
        traversals,
        cursors,
        watch_revision,
        corpus.policy_revision(),
        corpus.corpus_revision(),
        &turns,
        &notices,
        &selectors,
    ))
    .map_err(contract_error)?;
    Ok(ChannelForecastV2 {
        forecast_revision: hash,
        definition_revision: definition.revision,
        scheduler_revision: session.scheduler_revision,
        watch_revision,
        policy_revision: corpus.policy_revision(),
        corpus_revision: corpus.corpus_revision(),
        evaluated_at: Utc::now().timestamp_millis(),
        refresh_after_ms: PERSONAL_REFRESH_AFTER_MS,
        stale: false,
        turns,
        notices,
        has_more: item_count == limit,
    })
}

impl PostgresChannelRepository {
    pub async fn personal_command(
        &self,
        owner: Uuid,
        request: PersonalChannelCommandRequest,
        negotiation: ChannelNegotiation,
    ) -> Result<PersonalChannelCommandResponse> {
        require_personal(negotiation)?;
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
                        .personal_command_in_transaction(
                            tx,
                            owner,
                            request,
                            negotiation,
                        )
                        .await
                })
            },
        )
        .await
    }

    /// Personal effects and immutable receipts in the caller's transaction.
    ///
    /// Before any query, the caller must use `source_command_transaction` or
    /// equivalent repeatable-read / five-second statement-timeout setup. Lock
    /// user FK protection, watch-account, then auth/device locks before this hook;
    /// it takes channel mode before current corpus/source authority. Existing
    /// next-item/forecast/disclosure savepoints do not commit the caller's tx.
    /// Caller alone commits, rolls back and publishes executable directives.
    pub(crate) async fn personal_command_in_transaction(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        request: PersonalChannelCommandRequest,
        negotiation: ChannelNegotiation,
    ) -> Result<PersonalChannelCommandResponse> {
        self.personal_command_with_disposition_in_transaction(
            tx,
            owner,
            request,
            negotiation,
            CompletionDisposition::AdvanceNormally,
        )
        .await
    }

    pub(super) async fn personal_command_with_disposition_in_transaction(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        request: PersonalChannelCommandRequest,
        negotiation: ChannelNegotiation,
        disposition: CompletionDisposition,
    ) -> Result<PersonalChannelCommandResponse> {
        require_personal(negotiation)?;
        let retain = disposition == CompletionDisposition::RetainContinuation;
        if retain
            && !matches!(
                request.command,
                PersonalChannelCommand::CompleteItem { .. }
            )
        {
            return Err(invalid("retained completion requires EOF"));
        }
        let selection = self.lock_selection(owner, tx).await?;
        let mut mode = selection.mode.clone();
        let corpus = corpus_on(tx, owner).await?;
        let input = if retain {
            json!({"personal_command":request,"completion_disposition":"retain_continuation"})
        } else {
            json!({"personal_command":request})
        };
        let replay = receipt(owner, request.command_id, &input, tx).await?;
        let advance_ticket = match &request.command {
            PersonalChannelCommand::CompleteItem { ticket, .. }
            | PersonalChannelCommand::SkipTurn { ticket, .. }
            | PersonalChannelCommand::NextItem { ticket, .. }
            | PersonalChannelCommand::PreviousItem { ticket, .. } => {
                Some(ticket)
            }
            _ => None,
        };
        if let Some(ticket) = advance_ticket {
            if !ticket_is_current_on(tx, owner, ticket.ticket.channel_id, serde_json::to_value(ticket)?).await?
                && (accepted_advance_on(tx, owner, json!({"personal_command":{"device_id":request.device_id,"command":{"ticket":ticket}}})).await?
                || completed_issued_occurrence_on(tx, owner, request.device_id, ticket).await?) {
                if mode.device_id.is_some_and(|device| device != request.device_id) {
                    return Err(conflict("channel_playback_owned_by_another_device"));
                }
                ledger::require_ready_on(tx, owner).await?;
                let id = mode.active_channel_id.unwrap_or(ticket.ticket.channel_id);
                let session = if Self::personal_kind_on(tx, owner, id).await? {
                    let stored = self.load_personal_on(tx, owner, id).await?;
                    Some(disclose_command_session_on(tx, &corpus, stored.session).await?)
                } else { None };
                let directive = session.as_ref().filter(|s| mode.active_channel_id == Some(s.channel_id)
                    && mode.device_id == Some(request.device_id) && s.status == PersonalSessionStatus::Playing)
                    .and_then(|s| s.ticket.clone());
                let response = PersonalChannelCommandResponse {
                    receipt: ChannelCommandReceipt {command_id:request.command_id, mode_revision:mode.revision,
                        session_revision:session.as_ref().map(|s|s.revision), replayed:replay.is_some(), directive_current:directive.is_some()},
                    mode, session, directive,
                };
                if replay.is_none() {
                    write_receipt(owner, request.command_id, input, serde_json::to_value(&response)?, tx).await?;
                }
                return Ok(response);
            }
        }
        if let Some(value) = replay {
            let mut response: PersonalChannelCommandResponse =
                serde_json::from_value(value)?;
            if let Some(session) = response.session.take() {
                let session =
                    disclose_command_session_on(tx, &corpus, session).await?;
                if session.ticket.is_none()
                    || session.status == PersonalSessionStatus::NeedsAttention
                {
                    response.directive = None;
                    response.receipt.directive_current = false;
                }
                response.session = Some(session);
            }
            let ready=sqlx::query_scalar!("SELECT global_watch_ready FROM catalog_index_watch_sequence WHERE account_id=$1",owner).fetch_one(&mut **tx).await?;
            if !ready {
                response.directive = None;
                response.session = None;
                response.receipt.directive_current = false;
            }
            response.receipt.replayed = true;
            if mode != response.mode {
                response.mode = mode;
                response.directive = None;
                response.session = None;
                response.receipt.directive_current = false;
            }
            return Ok(response);
        }
        if matches!(request.command, PersonalChannelCommand::AcquireIdle { .. })
        {
            selection
                .require_idle(request.expected_mode_revision)
                .map_err(conflict)?;
        } else if mode.revision != request.expected_mode_revision {
            return Err(conflict("channel_mode_revision_changed"));
        }
        let takeover = matches!(
            request.command,
            PersonalChannelCommand::TakeOver { .. }
                | PersonalChannelCommand::AcquireIdle { .. }
        );
        if !takeover && mode.device_id.is_some_and(|id| id != request.device_id)
        {
            return Err(conflict("channel_playback_owned_by_another_device"));
        }
        let target = match &request.command {
            PersonalChannelCommand::Start { channel_id }
            | PersonalChannelCommand::Resume { channel_id }
            | PersonalChannelCommand::AcquireIdle { channel_id }
            | PersonalChannelCommand::TakeOver { channel_id }
            | PersonalChannelCommand::Switch { channel_id, .. } => *channel_id,
            PersonalChannelCommand::ResumeRetained { ticket } => {
                ticket.ticket.channel_id
            }
            _ => mode
                .active_channel_id
                .ok_or_else(|| conflict("channel_mode_inactive"))?,
        };
        publication::prepare_playback(tx, owner, target).await?;
        let switching =
            matches!(request.command, PersonalChannelCommand::Switch { .. });
        if mode.active_channel_id.is_some_and(|id| id != target)
            && !switching
            && !takeover
        {
            return Err(conflict("channel_switch_required"));
        }
        let mut stored = self.load_personal_on(tx, owner, target).await?;
        require_collection(&stored.definition.sources, negotiation)?;
        if stored.definition.archived {
            return Err(conflict("channel_archived"));
        }
        let old_id = if switching {
            mode.active_channel_id
                .filter(|id| *id != target)
                .ok_or_else(|| invalid("channel_switch_destination_invalid"))?
        } else {
            target
        };
        let mut old = if old_id != target {
            Some(self.load_personal_on(tx, owner, old_id).await?)
        } else {
            None
        };
        let checked = old.as_ref().map_or(&stored.session, |s| &s.session);
        if request.expected_session_revision != Some(checked.revision) {
            return Err(conflict("channel_session_revision_changed"));
        }
        if takeover {
            if let Some(previous) =
                mode.active_channel_id.filter(|id| *id != target)
            {
                if Self::personal_kind_on(tx, owner, previous).await? {
                    self.release_personal_on(tx, owner, previous).await?;
                } else if !self
                    .release_programme_on(tx, owner, previous)
                    .await?
                {
                    let mut finite =
                        self.connected_finite_on(tx, owner, previous).await?;
                    finite.session.ticket = None;
                    if finite.session.status == ChannelSessionStatus::Playing {
                        finite.session.status = ChannelSessionStatus::Paused;
                    }
                    bump(&mut finite.session.revision)?;
                    self.store(owner, &finite, tx).await?;
                }
            }
        }
        let observation_only = matches!(
            request.command,
            PersonalChannelCommand::Checkpoint { .. }
                | PersonalChannelCommand::Pause { .. }
                | PersonalChannelCommand::ResumeRetained { .. }
        );
        // Observations and retained resume never resolve programming or regenerate forecasts. Selection
        // and forecast resolution live in their own rollback-safe savepoints below.
        if !matches!(
            request.command,
            PersonalChannelCommand::Exit { observation: None }
        ) {
            ledger::require_ready_on(tx, owner).await?;
        }
        let mut traversals = if observation_only {
            BTreeMap::new()
        } else {
            load_traversals_on(tx, owner, target).await?
        };
        let mut cursors = if observation_only {
            BTreeMap::new()
        } else {
            load_cursors_on(tx, owner, target).await?
        };
        let mut activity_skip = None;
        let mut directive = None;
        let mut selection_failed = false;
        let mut select = false;
        let mut deliver = false;
        match &request.command {
            PersonalChannelCommand::Start { .. }
            | PersonalChannelCommand::Resume { .. }
            | PersonalChannelCommand::AcquireIdle { .. }
            | PersonalChannelCommand::TakeOver { .. } => {
                // A failed delivery is still pending even if a checkpoint
                // already counted the viewing. Retry from the guide, or
                // moving it to another device, must reopen that title.
                if stored.session.status
                    != PersonalSessionStatus::NeedsAttention
                    && matches!(
                        request.command,
                        PersonalChannelCommand::Resume { .. }
                            | PersonalChannelCommand::AcquireIdle { .. }
                            | PersonalChannelCommand::TakeOver { .. }
                    )
                {
                    while stored.session.current_turn.is_some()
                        && near_end(
                            stored.session.position_ms,
                            stored.session.duration_ms,
                        )
                    {
                        let item = &stored
                            .session
                            .current_turn
                            .as_ref()
                            .unwrap()
                            .items
                            [stored.session.item_index as usize];
                        if stored.navigation.interrupted_occurrence
                            == Some(item.occurrence_id)
                        {
                            break;
                        }
                        ledger::finish_saved_channel_viewing_on(
                            tx,
                            &corpus,
                            item.viewing_id,
                            stored.session.position_ms,
                            stored.session.duration_ms,
                        )
                        .await?;
                        finish_or_navigate_personal_item_on(
                            tx,
                            &corpus,
                            target,
                            &mut stored,
                            &mut traversals,
                            "completed",
                        )
                        .await?;
                    }
                }
                if stored.session.current_turn.is_none() {
                    if request.expected_definition_revision
                        != Some(stored.definition.revision)
                    {
                        return Err(conflict("channel_definition_changed"));
                    }
                    select = true;
                } else {
                    deliver = true;
                }
            }
            PersonalChannelCommand::ResumeRetained { ticket } => {
                if stored.session.status != PersonalSessionStatus::Paused {
                    return Err(conflict(
                        "channel_retained_resume_requires_pause",
                    ));
                }
                check_navigation_ticket_on(
                    tx,
                    owner,
                    &mode,
                    &stored.session,
                    ticket,
                )
                .await?;
                // No saved-cursor completion or scheduler step: the owner still has
                // this prepared occurrence and buffered native session alive.
                deliver = true;
            }
            PersonalChannelCommand::Switch { observation, .. } => {
                let previous = old.as_mut().expect("switch has old session");
                if let Some(observation) = observation {
                    observe_current_on(
                        tx,
                        &corpus,
                        &mode,
                        previous,
                        observation,
                        WatchObservationIntent::Heartbeat,
                    )
                    .await?;
                }
                previous.release_delivery();
                bump(&mut previous.session.revision)?;
                self.store_personal_on(tx, owner, previous).await?;
                if stored.session.current_turn.is_none() {
                    select = true;
                } else {
                    deliver = true;
                }
            }
            PersonalChannelCommand::Checkpoint { observation }
            | PersonalChannelCommand::Pause { observation } => {
                observe_current_on(
                    tx,
                    &corpus,
                    &mode,
                    &mut stored,
                    observation,
                    WatchObservationIntent::Heartbeat,
                )
                .await?;
                if matches!(
                    request.command,
                    PersonalChannelCommand::Pause { .. }
                ) {
                    stored.release_delivery();
                    bump(&mut mode.generation)?;
                }
            }
            PersonalChannelCommand::Exit { observation } => {
                if let Some(observation) = observation {
                    observe_current_on(
                        tx,
                        &corpus,
                        &mode,
                        &mut stored,
                        observation,
                        WatchObservationIntent::Heartbeat,
                    )
                    .await?;
                }
                stored.release_delivery();
                mode.active_channel_id = None;
                mode.device_id = None;
                bump(&mut mode.generation)?;
            }
            PersonalChannelCommand::CompleteItem {
                ticket,
                observation,
                ..
            } => {
                if ticket != &observation.ticket {
                    return Err(conflict("channel_ticket_mismatch"));
                }
                observe_current_on(
                    tx,
                    &corpus,
                    &mode,
                    &mut stored,
                    observation,
                    WatchObservationIntent::Eof,
                )
                .await?;
                deliver = finish_or_navigate_personal_item_on(
                    tx,
                    &corpus,
                    target,
                    &mut stored,
                    &mut traversals,
                    "completed",
                )
                .await?;
                select = !deliver;
            }
            PersonalChannelCommand::NextItem {
                ticket,
                observation,
            }
            | PersonalChannelCommand::PreviousItem {
                ticket,
                observation,
            } => {
                check_navigation_ticket_on(
                    tx,
                    owner,
                    &mode,
                    &stored.session,
                    ticket,
                )
                .await?;
                if let Some(observation) = observation {
                    if observation.ticket != *ticket {
                        return Err(conflict("channel_ticket_mismatch"));
                    }
                    observe_current_on(
                        tx,
                        &corpus,
                        &mode,
                        &mut stored,
                        observation,
                        WatchObservationIntent::Skip,
                    )
                    .await?;
                }
                if matches!(
                    &request.command,
                    PersonalChannelCommand::PreviousItem { .. }
                ) {
                    let previous =
                        stored.navigation.position.checked_sub(1).ok_or_else(
                            || invalid("channel_item_navigation_unavailable"),
                        )?;
                    if stored.navigation.visits.get(previous).is_none() {
                        return Err(invalid(
                            "channel_item_navigation_unavailable",
                        ));
                    }
                    if stored.navigation.frontier.is_none() {
                        stored.navigation.frontier =
                            Some(stored.session.clone());
                    }
                    stored.navigation.position = previous;
                    install_personal_replay_on(tx, &corpus, &mut stored)
                        .await?;
                    deliver = true;
                } else {
                    activity_skip =
                        Some(super::activity::personal_skip(&stored)?);
                    deliver = finish_or_navigate_personal_item_on(
                        tx,
                        &corpus,
                        target,
                        &mut stored,
                        &mut traversals,
                        "superseded",
                    )
                    .await?;
                    select = !deliver;
                }
            }
            PersonalChannelCommand::SkipTurn {
                ticket,
                observation,
            } => {
                check_current_ticket(&mode, &stored.session, ticket)?;
                if stored.navigation.frontier.is_some() {
                    return Err(invalid(
                        "channel_turn_skip_unavailable_during_item_replay",
                    ));
                }
                activity_skip = Some(super::activity::personal_skip(&stored)?);
                if let Some(observation) = observation {
                    if observation.ticket != *ticket {
                        return Err(conflict("channel_ticket_mismatch"));
                    }
                    observe_current_on(
                        tx,
                        &corpus,
                        &mode,
                        &mut stored,
                        observation,
                        WatchObservationIntent::Skip,
                    )
                    .await?;
                }
                let turn = stored
                    .session
                    .current_turn
                    .as_ref()
                    .ok_or_else(|| conflict("channel_turn_missing"))?;
                sqlx::query!("UPDATE channel_turn_item_states s SET ordinary_revision_at_suspend=COALESCE((SELECT m.revision FROM watch_viewings v JOIN watch_ordinary_mutations m ON m.owner_id=v.owner_id AND m.canonical_media_key=v.canonical_media_key WHERE v.owner_id=s.owner_id AND v.viewing_id=s.viewing_id),0) WHERE s.owner_id=$1 AND s.turn_id=$2 AND s.state='pending'",owner,turn.turn_id).execute(&mut **tx).await?;
                let traversal = traversals.entry(turn.source_id).or_default();
                store_traversal_on(
                    tx,
                    owner,
                    target,
                    turn.source_id,
                    traversal,
                    Some(turn.turn_id),
                )
                .await?;
                if let Some(state) = stored
                    .session
                    .source_states
                    .iter_mut()
                    .find(|s| s.source_id == turn.source_id)
                {
                    state.suspended_turn_id = Some(turn.turn_id);
                }
                stored.session.current_turn = None;
                stored.session.item_index = 0;
                stored.session.ticket = None;
                select = true;
            }
            PersonalChannelCommand::RetryCurrent { ticket } => {
                check_current_ticket(&mode, &stored.session, ticket)?;
                deliver = true;
            }
            PersonalChannelCommand::LoadFailed { ticket } => {
                check_current_ticket(&mode, &stored.session, ticket)?;
                stored.session.status = PersonalSessionStatus::NeedsAttention;
            }
        }
        if retain {
            select = false;
            deliver = false;
            stored.session.status = PersonalSessionStatus::Paused;
            stored.session.ticket = None;
            mode.active_channel_id = None;
            mode.device_id = None;
            bump(&mut mode.generation)?;
        }
        if select || deliver {
            mode.active_channel_id = Some(target);
            mode.device_id = Some(request.device_id);
        }
        if select || deliver {
            let saved_session = stored.clone();
            let saved_mode = mode.clone();
            let saved_traversals = traversals.clone();
            let mut next_tx = tx.begin().await?;
            let next_result: Result<Option<PersonalChannelPlaybackTicket>> =
                async {
                    if select {
                        {
                            let (sources, _) = resolve_sources_on(
                                self,
                                &mut next_tx,
                                &corpus,
                                &stored.definition.sources,
                                SourceRead::IndividualWithNotices,
                            )
                            .await?;
                            let initialization = initialize_cursors(
                                &sources,
                                &mut cursors,
                                true,
                            );
                            check_initialization(
                                &stored.definition.sources,
                                &initialization,
                            )?;
                            persist_cursors_on(
                                &mut next_tx,
                                owner,
                                target,
                                &cursors,
                            )
                            .await?;
                            let (sources, _) = resolve_sources_on(
                                self,
                                &mut next_tx,
                                &corpus,
                                &stored.definition.sources,
                                SourceRead::IndividualWithNotices,
                            )
                            .await?;
                            cursors =
                                load_cursors_on(&mut next_tx, owner, target)
                                    .await?;
                            deliver = self
                                .select_personal_turn_on(
                                    &mut next_tx,
                                    &corpus,
                                    &mut stored,
                                    &sources,
                                    &mut traversals,
                                    &mut cursors,
                                )
                                .await?;
                        }
                    }
                    if deliver {
                        Ok(Some(
                            deliver_current_on(
                                &mut next_tx,
                                &corpus,
                                &mut mode,
                                &mut stored,
                                request.device_id,
                            )
                            .await?,
                        ))
                    } else {
                        Ok(None)
                    }
                }
                .await;
            match next_result {
                Ok(next) => {
                    next_tx.commit().await?;
                    directive = next;
                }
                Err(error) => {
                    next_tx.rollback().await?;
                    if super::super::transaction_retry::is_transaction_retry(
                        &error,
                    ) {
                        return Err(error);
                    }
                    tracing::error!(channel_id=%target, error=%error, "Personal next-item resolution failed after accepting current state");
                    stored = saved_session;
                    mode = saved_mode;
                    traversals = saved_traversals;
                    selection_failed = true;
                    stored.session.status =
                        PersonalSessionStatus::NeedsAttention;
                    stored.session.ticket = None;
                    if stored.session.current_turn.is_some() {
                        bind_current_on(
                            tx,
                            &corpus,
                            &mut mode,
                            &mut stored,
                            request.device_id,
                        )
                        .await?;
                    }
                    stored.session.future.notices.retain(|notice| {
                        notice.code != "channel_next_selection_failed"
                    });
                    stored.session.future.notices.push(SourceNotice {
                        source_id: stored.session.current_turn.as_ref().map_or(Uuid::nil(), |t| t.source_id),
                        state: SourceReadiness::Unavailable,
                        code: "channel_next_selection_failed".into(),
                        message: "The next channel item could not be selected. Retry or skip this turn.".into(),
                    });
                    stored.session.future.stale = true;
                }
            }
        }
        bump(&mut stored.session.revision)?;
        if !observation_only {
            bump(&mut stored.session.scheduler_revision)?;
        }
        bump(&mut mode.revision)?;
        if !observation_only && !retain && !selection_failed {
            let mut forecast_tx = tx.begin().await?;
            let result: Result<ChannelForecastV2> = async {
                let (sources, notices) = resolve_sources_on(
                    self,
                    &mut forecast_tx,
                    &corpus,
                    &stored.definition.sources,
                    SourceRead::IndividualWithNotices,
                )
                .await?;
                let cursors =
                    load_cursors_on(&mut forecast_tx, owner, target).await?;
                simulate_forecast(
                    &stored.definition,
                    &stored.session,
                    &sources,
                    &traversals,
                    &cursors,
                    ledger::watch_revision_on(&mut forecast_tx, owner).await?,
                    &corpus,
                    PERSONAL_MAX_FORECAST_ITEMS,
                    notices,
                    &mut forecast_tx,
                    None,
                )
                .await
            }
            .await;
            match result {
                Ok(forecast) => {
                    forecast_tx.commit().await?;
                    stored.session.future = forecast;
                }
                Err(error) => {
                    forecast_tx.rollback().await?;
                    if super::super::transaction_retry::is_transaction_retry(
                        &error,
                    ) {
                        return Err(error);
                    }
                    tracing::warn!(channel_id=%target, error=%error, "Personal forecast refresh failed; retaining previous preview");
                    stored.session.future.stale = true;
                }
            }
        } else if !observation_only {
            stored.session.future.stale = true;
        }
        project_navigation_on(tx, owner, &mut stored).await?;
        self.store_personal_on(tx, owner, &stored).await?;
        let renderer = match &request.command {
            PersonalChannelCommand::Checkpoint { observation }
            | PersonalChannelCommand::Pause { observation } => Some(
                presence::Renderer::observed(&observation.ticket.ticket, &mode),
            ),
            _ => directive
                .as_ref()
                .map(|d| presence::Renderer::opening(&d.ticket)),
        };
        presence::save(tx, owner, &mode, renderer).await?;
        let disclosed =
            disclose_command_session_on(tx, &corpus, stored.session).await?;
        let hidden = directive.is_some()
            && (disclosed.ticket.is_none()
                || disclosed.status != PersonalSessionStatus::Playing);
        if hidden {
            directive = None;
        }
        let response = PersonalChannelCommandResponse {
            receipt: ChannelCommandReceipt {
                command_id: request.command_id,
                mode_revision: mode.revision,
                session_revision: Some(disclosed.revision),
                replayed: false,
                directive_current: !hidden,
            },
            mode,
            session: Some(disclosed),
            directive,
        };
        write_receipt(
            owner,
            request.command_id,
            input,
            serde_json::to_value(&response)?,
            tx,
        )
        .await?;
        if let Some(scope) = activity_skip {
            super::activity::append_skip_on(
                tx,
                owner,
                request.command_id,
                &scope,
            )
            .await?;
        }
        Ok(response)
    }
    async fn select_personal_turn_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        stored: &mut StoredPersonal,
        sources: &[PersonalProgrammingSource],
        traversals: &mut BTreeMap<Uuid, PersonalTraversal>,
        cursors: &mut BTreeMap<String, PersonalCursorSnapshot>,
    ) -> Result<bool> {
        let owner = corpus.account_id();
        let channel = stored.definition.id;
        let selectors =
            independent_selection::load_on(tx, owner, channel).await?;
        let mut passes = 0;
        loop {
            if stored.session.round.next_index as usize
                >= stored.session.round.source_ids.len()
            {
                if passes >= 1 {
                    stored.session.status = PersonalSessionStatus::Waiting;
                    stored.session.ticket = None;
                    return Ok(false);
                }
                stored.session.round =
                    next_round(&stored.session.round, &stored.definition)
                        .map_err(contract_error)?;
                passes += 1;
            }
            if stored.session.round.source_ids.is_empty() {
                stored.session.status = PersonalSessionStatus::Waiting;
                return Ok(false);
            }
            let id = stored.session.round.source_ids
                [stored.session.round.next_index as usize];
            stored.session.round.next_index += 1;
            if !stored.session.round.visited_source_ids.contains(&id) {
                stored.session.round.visited_source_ids.push(id);
            }
            let Some(source) = sources.iter().find(|s| s.entry.source_id == id)
            else {
                continue;
            };
            let traversal = traversals.entry(id).or_default();
            reconcile_personal_traversal(traversal, source)
                .map_err(contract_error)?;
            let suspended=sqlx::query_scalar!("SELECT suspended_turn_id FROM channel_source_states WHERE owner_id=$1 AND channel_id=$2 AND source_id=$3" ,owner,channel,id).fetch_optional(&mut **tx).await?.flatten();
            if let Some(turn_id) = suspended {
                let prior = load_turn_on(tx, owner, turn_id).await?;
                let states=sqlx::query!("SELECT occurrence_id,item_index,state,position_ms,duration_ms,ordinary_revision_at_suspend FROM channel_turn_item_states WHERE owner_id=$1 AND turn_id=$2 ORDER BY item_index" ,owner,turn_id).fetch_all(&mut **tx).await?;
                let mut first = None;
                for state in states {
                    let index = state.item_index as usize;
                    let item = prior
                        .turn
                        .items
                        .get(index)
                        .ok_or_else(|| conflict("channel_turn_corrupt"))?;
                    if state.state != "pending" {
                        continue;
                    }
                    let (superseded, position) = suspended_progress_on(
                        tx,
                        owner,
                        item,
                        state.position_ms,
                        state.duration_ms,
                        state.ordinary_revision_at_suspend,
                        source,
                        cursors,
                    )
                    .await?;
                    if superseded {
                        sqlx::query!("UPDATE channel_turn_item_states SET state='superseded',revision=revision+1 WHERE owner_id=$1 AND turn_id=$2 AND occurrence_id=$3 AND state='pending'",owner,turn_id,item.occurrence_id).execute(&mut **tx).await?;
                        if first.is_none() {
                            *traversal =
                                prior.plan.items[index].traversal_after.clone();
                        }
                    } else if first.is_none() {
                        first = Some((index, position));
                    }
                }
                if let Some((index, (position, duration))) = first {
                    stored.session.current_turn = Some(prior.turn.clone());
                    stored.session.item_index = index as u16;
                    stored.session.position_ms = position;
                    stored.session.duration_ms = duration;
                    store_traversal_on(tx, owner, channel, id, traversal, None)
                        .await?;
                    if let Some(s) = stored
                        .session
                        .source_states
                        .iter_mut()
                        .find(|s| s.source_id == id)
                    {
                        s.suspended_turn_id = None;
                        s.state = SourceReadiness::Ready;
                    }
                    return Ok(true);
                }
                store_traversal_on(tx, owner, channel, id, traversal, None)
                    .await?;
            }
            let Some(plan) = schedule_personal_turn(
                &independent_selection::filtered(source, &selectors),
                traversal,
                cursors,
                stored.definition.turn_length,
            )
            .map_err(contract_error)?
            else {
                continue;
            };
            for key in &plan.repeat_keys {
                let cursor = cursors
                    .get_mut(key)
                    .ok_or_else(|| conflict("channel_cursor_missing"))?;
                bump(&mut cursor.cycle)?;
                bump(&mut cursor.revision)?;
                cursor.items.clear();
                sqlx::query!("UPDATE channel_shared_cursors SET cycle=$3,revision=$4 WHERE owner_id=$1 AND cursor_id=$2" ,owner,cursor.cursor_id,ledger::signed(cursor.cycle)?,ledger::signed(cursor.revision)?).execute(&mut **tx).await?;
            }
            let turn_id = Uuid::now_v7();
            let mut items = Vec::new();
            for planned in &plan.items {
                let item = CommittedTurnItem {
                    occurrence_id: Uuid::now_v7(),
                    viewing_id: planned
                        .existing_viewing_id
                        .unwrap_or_else(Uuid::now_v7),
                    media_id: planned.item.media_id,
                    canonical_media_key: planned.item.canonical_media_key,
                    canonical_series_key: planned
                        .item
                        .canonical_media_key
                        .series_key(),
                    title: planned.item.title.clone(),
                    duration_ms: planned.item.duration_ms,
                    initial_position_ms: planned.item.resume_position_ms,
                    progress_policy: source.entry.progress_policy,
                    cursor_id: planned.cursor_id,
                    cursor_cycle: planned.cursor_cycle,
                    notice: None,
                };
                ledger::bind_channel_viewing_on(
                    tx,
                    owner,
                    &viewing_target(channel, &item),
                    Uuid::nil(),
                    Uuid::nil(),
                    0,
                )
                .await?;
                if let Some(cursor) = item.cursor_id {
                    sqlx::query!("INSERT INTO channel_item_progress(owner_id,cursor_id,cycle,canonical_media_key,viewing_id,position_ms,duration_ms) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(owner_id,cursor_id,cycle,canonical_media_key) DO UPDATE SET viewing_id=EXCLUDED.viewing_id" ,owner,cursor,item.cursor_cycle.map(ledger::signed).transpose()?,item.canonical_media_key.storage_key(),item.viewing_id,ledger::signed(item.initial_position_ms)?,item.duration_ms.map(ledger::signed).transpose()?).execute(&mut **tx).await?;
                }
                items.push(item);
            }
            let content_hash = channel_content_hash(&(
                stored.definition.revision,
                &source.evidence,
                turn_id,
                &items,
            ))
            .map_err(contract_error)?;
            let turn = CommittedTurn {
                turn_id,
                source_id: id,
                round_id_at_commit: stored.session.round.round_id,
                definition_revision: stored.definition.revision,
                source_revision: source.evidence.source_revision,
                committed_at: Utc::now().timestamp_millis(),
                progress_policy: source.entry.progress_policy,
                turn_length: stored.definition.turn_length,
                collection_processing: source.entry.collection_processing,
                caught_up: source.entry.caught_up,
                content_hash: content_hash.clone(),
                items,
            };
            sqlx::query!("INSERT INTO channel_turns(owner_id,turn_id,channel_id,source_id,source_revision,document,content_hash) VALUES($1,$2,$3,$4,$5,$6,$7)" ,owner,turn_id,channel,id,ledger::signed(source.evidence.source_revision)?,serde_json::to_value(StoredPersonalTurn {turn:turn.clone(),plan})?,content_hash).execute(&mut **tx).await?;
            for (index, item) in turn.items.iter().enumerate() {
                sqlx::query!("INSERT INTO channel_turn_item_states(owner_id,turn_id,occurrence_id,viewing_id,item_index,position_ms,duration_ms) VALUES($1,$2,$3,$4,$5,$6,$7)" ,owner,turn_id,item.occurrence_id,item.viewing_id,index as i16,ledger::signed(item.initial_position_ms)?,item.duration_ms.map(ledger::signed).transpose()?).execute(&mut **tx).await?;
            }
            stored.session.position_ms = turn.items[0].initial_position_ms;
            stored.session.duration_ms = turn.items[0].duration_ms;
            stored.session.item_index = 0;
            stored.session.current_turn = Some(turn);
            if let Some(s) = stored
                .session
                .source_states
                .iter_mut()
                .find(|s| s.source_id == id)
            {
                s.state = SourceReadiness::Ready;
                s.traversal_revision = traversal.revision;
                s.suspended_turn_id = None;
            }
            store_traversal_on(tx, owner, channel, id, traversal, None).await?;
            return Ok(true);
        }
    }
}
async fn load_turn_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    id: Uuid,
) -> Result<StoredPersonalTurn> {
    let value = sqlx::query_scalar!(
        "SELECT document FROM channel_turns WHERE owner_id=$1 AND turn_id=$2",
        owner,
        id
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(serde_json::from_value(value)?)
}
fn viewing_target(
    channel: Uuid,
    item: &CommittedTurnItem,
) -> ChannelViewingTarget {
    ChannelViewingTarget {
        viewing_id: item.viewing_id,
        media_id: item.media_id,
        canonical_key: item.canonical_media_key,
        policy: item.progress_policy,
        channel_id: channel,
        cursor_id: item.cursor_id,
        cursor_cycle: item.cursor_cycle,
        finite_identity: None,
    }
}
/// Resume policy (or suspended-turn reconciliation) can advance an occurrence
/// without a CompleteItem request. A historical issued ticket plus the durable
/// occurrence transition is the proof; a caller's occurrence id alone is not.
async fn completed_issued_occurrence_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    device: Uuid,
    ticket: &PersonalChannelPlaybackTicket,
) -> Result<bool> {
    Ok(sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM channel_turn_item_states i JOIN channel_turns t USING(owner_id,turn_id) WHERE i.owner_id=$1 AND i.turn_id=$2 AND i.occurrence_id=$3 AND i.viewing_id=$4 AND t.channel_id=$5 AND i.state IN ('completed','superseded') AND EXISTS(SELECT 1 FROM channel_receipts r WHERE r.owner_id=i.owner_id AND r.request #> '{personal_command,device_id}'=$6 AND r.response @> $7)) AS "completed!""#,
        owner, ticket.viewing_binding.turn_id, ticket.ticket.occurrence_id, ticket.viewing_binding.viewing_id, ticket.ticket.channel_id,
        json!(device), json!({"directive":ticket})).fetch_one(&mut **tx).await?)
}

fn check_current_ticket(
    mode: &ChannelMode,
    session: &PersonalChannelSessionV2,
    ticket: &PersonalChannelPlaybackTicket,
) -> Result<()> {
    if mode.active_channel_id != Some(session.channel_id)
        || mode.generation != ticket.ticket.server_generation
        || session.ticket.as_ref() != Some(ticket)
        || ticket.ticket.lease_epoch.is_some()
        || !matches!(
            session.status,
            PersonalSessionStatus::Playing
                | PersonalSessionStatus::NeedsAttention
        )
    {
        return Err(conflict("channel_stale_ticket"));
    }
    Ok(())
}
async fn project_navigation_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    stored: &mut StoredPersonal,
) -> Result<()> {
    // Clients must distinguish a suspended schedule from a normal
    // one-title turn even when the final replay has no visible successor.
    stored.session.item_replay = stored.navigation.frontier.is_some();
    stored.session.previous_item = None;
    stored.session.next_item = None;
    if let Some(visit) = stored
        .navigation
        .position
        .checked_sub(1)
        .and_then(|at| stored.navigation.visits.get(at))
    {
        let turn = load_turn_on(tx, owner, visit.turn_id).await?;
        stored.session.previous_item =
            turn.turn.items.get(visit.item_index as usize).cloned();
    }
    if stored.navigation.frontier.is_some()
        && let Some(visit) =
            stored.navigation.visits.get(stored.navigation.position + 1)
    {
        let turn = load_turn_on(tx, owner, visit.turn_id).await?;
        stored.session.next_item =
            turn.turn.items.get(visit.item_index as usize).cloned();
    } else {
        let frontier = stored
            .navigation
            .frontier
            .as_ref()
            .unwrap_or(&stored.session);
        if let Some(turn) = &frontier.current_turn {
            let next = sqlx::query_scalar!("SELECT item_index FROM channel_turn_item_states WHERE owner_id=$1 AND turn_id=$2 AND item_index>$3 AND state='pending' ORDER BY item_index LIMIT 1", owner, turn.turn_id, frontier.item_index as i16).fetch_optional(&mut **tx).await?;
            stored.session.next_item =
                next.and_then(|at| turn.items.get(at as usize)).cloned();
        }
    }
    Ok(())
}

/// Pause revokes the executable ticket, but an explicit item command may still use
/// its exact issued predecessor against the unchanged paused occurrence.
async fn check_navigation_ticket_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    mode: &ChannelMode,
    session: &PersonalChannelSessionV2,
    ticket: &PersonalChannelPlaybackTicket,
) -> Result<()> {
    if session.status != PersonalSessionStatus::Paused {
        return check_current_ticket(mode, session, ticket);
    }
    let turn = session
        .current_turn
        .as_ref()
        .ok_or_else(|| conflict("channel_turn_missing"))?;
    let item = turn
        .items
        .get(session.item_index as usize)
        .ok_or_else(|| conflict("channel_turn_corrupt"))?;
    if mode.active_channel_id != Some(session.channel_id)
        || mode.device_id.is_none()
        || ticket.ticket.server_generation.checked_add(1)
            != Some(mode.generation)
        || ticket.ticket.channel_id != session.channel_id
        || ticket.ticket.session_id != session.id
        || ticket.ticket.media_id != item.media_id
        || ticket.ticket.occurrence_id != item.occurrence_id
        || ticket.viewing_binding.viewing_id != item.viewing_id
        || ticket.viewing_binding.turn_id != turn.turn_id
        || ticket.viewing_binding.version != 1
        || ticket.viewing_binding.source_id != turn.source_id
        || ticket.viewing_binding.canonical_media_key
            != item.canonical_media_key
        || ticket.viewing_binding.progress_policy != item.progress_policy
        || ticket.viewing_binding.cursor_id != item.cursor_id
        || ticket.viewing_binding.cursor_cycle != item.cursor_cycle
        || ticket.ticket.lease_epoch.is_some()
    {
        return Err(conflict("channel_stale_ticket"));
    }
    let issued = sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM channel_receipts WHERE owner_id=$1 AND request #> '{personal_command,device_id}'=$2 AND response @> $3) AS "issued!""#, owner, json!(mode.device_id), json!({"directive":ticket})).fetch_one(&mut **tx).await?;
    if !issued {
        return Err(conflict("channel_stale_ticket"));
    }
    Ok(())
}

/// Resolve a prior *delivered* visit, never a merely committed or forecast item.
/// Replays use fresh turn/occurrence/viewing identities; immutable old watch facts remain.
async fn install_personal_replay_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    stored: &mut StoredPersonal,
) -> Result<()> {
    let visit = stored
        .navigation
        .visits
        .get(stored.navigation.position)
        .ok_or_else(|| invalid("channel_item_navigation_unavailable"))?
        .clone();
    let prior = load_turn_on(tx, corpus.account_id(), visit.turn_id).await?;
    let original = prior
        .turn
        .items
        .get(visit.item_index as usize)
        .ok_or_else(|| conflict("channel_turn_corrupt"))?;
    let planned = prior
        .plan
        .items
        .get(visit.item_index as usize)
        .ok_or_else(|| conflict("channel_turn_corrupt"))?
        .clone();
    let mut item = original.clone();
    item.occurrence_id = Uuid::now_v7();
    item.viewing_id = Uuid::now_v7();
    item.initial_position_ms = 0;
    item.notice = None;
    ledger::prepare_channel_replay_on(
        tx,
        corpus,
        &viewing_target(stored.definition.id, original),
        &viewing_target(stored.definition.id, &item),
    )
    .await?;
    if let (Some(cursor), Some(cycle)) = (item.cursor_id, item.cursor_cycle) {
        // Replay-from-zero is an explicit cursor change, not a new completion.
        // The fresh viewing is open at zero; retaining its predecessor's EOF
        // position here would later resume this unfinished independent replay at EOF.
        // Keep is_completed and every old viewing/event untouched.
        let changed = sqlx::query!("UPDATE channel_item_progress SET position_ms=0,revision=revision+1 WHERE owner_id=$1 AND cursor_id=$2 AND cycle=$3 AND canonical_media_key=$4 AND viewing_id=$5",
            corpus.account_id(), cursor, ledger::signed(cycle)?, item.canonical_media_key.storage_key(), item.viewing_id)
            .execute(&mut **tx).await?.rows_affected();
        if changed != 1 {
            return Err(conflict("channel_cursor_progress_changed"));
        }
    }
    let mut turn = prior.turn;
    turn.turn_id = Uuid::now_v7();
    turn.committed_at = Utc::now().timestamp_millis();
    turn.items = vec![item.clone()];
    turn.content_hash = channel_content_hash(&(turn.turn_id, &turn.items))
        .map_err(contract_error)?;
    let mut plan = prior.plan;
    plan.items = vec![planned];
    plan.repeat_keys.clear();
    let owner = corpus.account_id();
    sqlx::query!("INSERT INTO channel_turns(owner_id,turn_id,channel_id,source_id,source_revision,document,content_hash) VALUES($1,$2,$3,$4,$5,$6,$7)", owner, turn.turn_id, stored.definition.id, turn.source_id, ledger::signed(turn.source_revision)?, serde_json::to_value(StoredPersonalTurn { turn: turn.clone(), plan })?, &turn.content_hash).execute(&mut **tx).await?;
    sqlx::query!("INSERT INTO channel_turn_item_states(owner_id,turn_id,occurrence_id,viewing_id,item_index,position_ms,duration_ms) VALUES($1,$2,$3,$4,0,0,$5)", owner, turn.turn_id, item.occurrence_id, item.viewing_id, item.duration_ms.map(ledger::signed).transpose()?).execute(&mut **tx).await?;
    stored.session.current_turn = Some(turn);
    stored.session.item_index = 0;
    stored.session.position_ms = 0;
    stored.session.duration_ms = item.duration_ms;
    stored.session.ticket = None;
    Ok(())
}

async fn finish_or_navigate_personal_item_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    target: Uuid,
    stored: &mut StoredPersonal,
    traversals: &mut BTreeMap<Uuid, PersonalTraversal>,
    state: &str,
) -> Result<bool> {
    if stored.navigation.frontier.is_some() {
        let turn = stored
            .session
            .current_turn
            .as_ref()
            .ok_or_else(|| conflict("channel_turn_missing"))?;
        let item = &turn.items[stored.session.item_index as usize];
        sqlx::query!("UPDATE channel_turn_item_states SET state=$4,revision=revision+1 WHERE owner_id=$1 AND turn_id=$2 AND occurrence_id=$3 AND state='pending'", corpus.account_id(), turn.turn_id, item.occurrence_id, state).execute(&mut **tx).await?;
        if stored.navigation.position + 1 < stored.navigation.visits.len() {
            stored.navigation.position += 1;
            install_personal_replay_on(tx, corpus, stored).await?;
            return Ok(true);
        }
        // The replay has caught up with the suspended scheduler frontier. Its old
        // occurrence is superseded by this fresh replay, never fabricated as EOF.
        let frontier =
            stored.navigation.frontier.take().expect("checked frontier");
        stored.session.current_turn = frontier.current_turn;
        stored.session.item_index = frontier.item_index;
        stored.session.ticket = None;
        return advance_personal_item_on(
            tx,
            corpus.account_id(),
            target,
            stored,
            traversals,
            "superseded",
        )
        .await;
    }
    advance_personal_item_on(
        tx,
        corpus.account_id(),
        target,
        stored,
        traversals,
        state,
    )
    .await
}

async fn observe_current_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    mode: &ChannelMode,
    stored: &mut StoredPersonal,
    observation: &PersonalChannelPlaybackObservation,
    intent: WatchObservationIntent,
) -> Result<()> {
    check_current_ticket(mode, &stored.session, &observation.ticket)?;
    if stored.session.status != PersonalSessionStatus::Playing {
        return Err(conflict("channel_load_not_confirmed"));
    }
    let turn = stored
        .session
        .current_turn
        .as_ref()
        .ok_or_else(|| conflict("channel_turn_missing"))?;
    let item = turn
        .items
        .get(stored.session.item_index as usize)
        .ok_or_else(|| conflict("channel_turn_corrupt"))?;
    let b = &observation.ticket.viewing_binding;
    if b.version != 1
        || b.turn_id != turn.turn_id
        || b.source_id != turn.source_id
        || b.viewing_id != item.viewing_id
        || b.canonical_media_key != item.canonical_media_key
        || b.progress_policy != item.progress_policy
        || b.cursor_id != item.cursor_id
        || b.cursor_cycle != item.cursor_cycle
        || observation.ticket.ticket.occurrence_id != item.occurrence_id
    {
        return Err(conflict("channel_viewing_binding_changed"));
    }
    ledger::observe_on(
        tx,
        corpus,
        item.viewing_id,
        &ConfirmedObservation {
            device_id: mode
                .device_id
                .ok_or_else(|| conflict("channel_mode_inactive"))?,
            delivery_id: observation.ticket.ticket.directive_id,
            server_generation: observation.ticket.ticket.server_generation,
            local_engine_generation: observation.local_engine_generation,
            event_sequence: observation.event_sequence,
            position_ms: observation.position_ms,
            duration_ms: observation.duration_ms.or(stored.session.duration_ms),
            intent,
        },
    )
    .await?;
    stored.session.duration_ms =
        observation.duration_ms.or(stored.session.duration_ms);
    stored.session.position_ms =
        if matches!(intent, WatchObservationIntent::Eof) {
            stored
                .session
                .duration_ms
                .map_or(observation.position_ms, |duration| {
                    observation.position_ms.min(duration)
                })
        } else {
            observation.position_ms
        };
    sqlx::query!("UPDATE channel_turn_item_states SET position_ms=$4,duration_ms=COALESCE($5,duration_ms),revision=revision+1 WHERE owner_id=$1 AND turn_id=$2 AND occurrence_id=$3 AND state='pending'" ,corpus.account_id(),turn.turn_id,item.occurrence_id,ledger::signed(stored.session.position_ms)?,stored.session.duration_ms.map(ledger::signed).transpose()?).execute(&mut **tx).await?;
    Ok(())
}
fn near_end(position: u64, duration: Option<u64>) -> bool {
    duration.is_some_and(|d| {
        position > 0
            && d > 0
            && (d.saturating_sub(position) <= 5_000
                || u128::from(position) * 100 >= u128::from(d) * 99)
    })
}

async fn advance_personal_item_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    target: Uuid,
    stored: &mut StoredPersonal,
    traversals: &mut BTreeMap<Uuid, PersonalTraversal>,
    state: &str,
) -> Result<bool> {
    let turn = stored
        .session
        .current_turn
        .clone()
        .ok_or_else(|| conflict("channel_turn_missing"))?;
    let at = stored.session.item_index as usize;
    let plan = load_turn_on(tx, owner, turn.turn_id).await?;
    let changed = sqlx::query!("UPDATE channel_turn_item_states SET state=$4,revision=revision+1 WHERE owner_id=$1 AND turn_id=$2 AND occurrence_id=$3 AND state='pending'", owner, turn.turn_id, turn.items[at].occurrence_id, state).execute(&mut **tx).await?.rows_affected();
    if changed != 1 {
        return Err(conflict("channel_item_already_advanced"));
    }
    let traversal = plan
        .plan
        .items
        .get(at)
        .ok_or_else(|| conflict("channel_turn_corrupt"))?
        .traversal_after
        .clone();
    traversals.insert(turn.source_id, traversal.clone());
    store_traversal_on(tx, owner, target, turn.source_id, &traversal, None)
        .await?;
    let next = sqlx::query_scalar!("SELECT item_index FROM channel_turn_item_states WHERE owner_id=$1 AND turn_id=$2 AND item_index>$3 AND state='pending' ORDER BY item_index LIMIT 1",owner,turn.turn_id,at as i16).fetch_optional(&mut **tx).await?;
    let boundary = next.map_or(turn.items.len(), |index| index as usize);
    for skipped in at + 1..boundary {
        let traversal = plan.plan.items[skipped].traversal_after.clone();
        traversals.insert(turn.source_id, traversal.clone());
        store_traversal_on(tx, owner, target, turn.source_id, &traversal, None)
            .await?;
    }
    stored.session.ticket = None;
    if let Some(next) = next {
        stored.session.item_index = next as u16;
        let item = &turn.items[next as usize];
        stored.session.position_ms = item.initial_position_ms;
        stored.session.duration_ms = item.duration_ms;
        return Ok(true);
    } else {
        stored.session.current_turn = None;
        stored.session.item_index = 0;
        stored.session.position_ms = 0;
        stored.session.duration_ms = None;
        return Ok(false);
    }
}

async fn deliver_current_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    mode: &mut ChannelMode,
    stored: &mut StoredPersonal,
    device: Uuid,
) -> Result<PersonalChannelPlaybackTicket> {
    let turn = stored
        .session
        .current_turn
        .as_ref()
        .ok_or_else(|| conflict("channel_turn_missing"))?;
    let item = turn
        .items
        .get(stored.session.item_index as usize)
        .ok_or_else(|| conflict("channel_turn_corrupt"))?;
    let (_, key) = ledger::resolve_on(tx, corpus, item.media_id).await?;
    if key != item.canonical_media_key {
        return Err(conflict("channel_source_identity_unavailable"));
    }
    let visit = PersonalVisit {
        turn_id: turn.turn_id,
        item_index: stored.session.item_index,
    };
    let ticket = bind_current_on(tx, corpus, mode, stored, device).await?;
    stored.session.status = PersonalSessionStatus::Playing;
    stored.navigation.interrupted_occurrence = None;
    if stored.navigation.frontier.is_none() {
        if stored.navigation.visits.last() != Some(&visit) {
            stored.navigation.visits.push(visit);
        }
        stored.navigation.position = stored.navigation.visits.len() - 1;
    }
    Ok(ticket)
}

async fn bind_current_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    mode: &mut ChannelMode,
    stored: &mut StoredPersonal,
    device: Uuid,
) -> Result<PersonalChannelPlaybackTicket> {
    let turn = stored
        .session
        .current_turn
        .as_ref()
        .ok_or_else(|| conflict("channel_turn_missing"))?;
    let item = turn
        .items
        .get(stored.session.item_index as usize)
        .ok_or_else(|| conflict("channel_turn_corrupt"))?;
    bump(&mut mode.generation)?;
    let directive = Uuid::now_v7();
    ledger::bind_channel_viewing_on(
        tx,
        corpus.account_id(),
        &viewing_target(stored.definition.id, item),
        device,
        directive,
        mode.generation,
    )
    .await?;
    let ticket = PersonalChannelPlaybackTicket {
        ticket: ChannelPlaybackTicket {
            directive_id: directive,
            channel_id: stored.definition.id,
            session_id: stored.session.id,
            occurrence_id: item.occurrence_id,
            server_generation: mode.generation,
            lease_epoch: None,
            media_id: item.media_id,
            resume_position_ms: stored.session.position_ms,
        },
        viewing_binding: ChannelViewingBinding {
            version: 1,
            turn_id: turn.turn_id,
            source_id: turn.source_id,
            viewing_id: item.viewing_id,
            canonical_media_key: item.canonical_media_key,
            progress_policy: item.progress_policy,
            cursor_id: item.cursor_id,
            cursor_cycle: item.cursor_cycle,
        },
    };
    mode.active_channel_id = Some(stored.definition.id);
    mode.device_id = Some(device);
    stored.session.ticket = Some(ticket.clone());
    Ok(ticket)
}

impl PostgresChannelRepository {
    pub async fn is_personal_channel(
        &self,
        owner: Uuid,
        id: Uuid,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar!("SELECT COALESCE(document->>'kind','finite')='personal' AS \"personal!\" FROM readable_channels WHERE owner_id=$1 AND id=$2" ,owner,id).fetch_optional(&self.pool).await?.unwrap_or(false))
    }
    pub async fn is_personal_preview(
        &self,
        owner: Uuid,
        id: Uuid,
        command: Uuid,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar!("SELECT COALESCE((SELECT document->>'kind'='personal' FROM channel_previews WHERE owner_id=$1 AND id=$2),(SELECT response->>'schema_version'='2' FROM channel_receipts WHERE owner_id=$1 AND command_id=$3),false) AS \"personal!\"" ,owner,id,command).fetch_one(&self.pool).await?)
    }
    pub async fn list_negotiated(
        &self,
        owner: Uuid,
        negotiation: ChannelNegotiation,
    ) -> Result<Vec<ChannelDocument>> {
        require_personal(negotiation)?;
        let mut documents = self
            .list_qualified(owner, negotiation.collection_source_version)
            .await?
            .into_iter()
            .map(ChannelDocument::Finite)
            .collect::<Vec<_>>();
        let ids=sqlx::query_scalar!("SELECT id AS \"id!\" FROM readable_channels WHERE owner_id=$1 AND document->>'kind'='personal' ORDER BY created_at,id" ,owner).fetch_all(&self.pool).await?;
        // A definition needs access to its sources, not their programming.
        // Resolving every source here lets one of them withhold the guide.
        let mut tx = self.source_transaction().await?;
        let corpus = corpus_on(&mut tx, owner).await?;
        let mut stored = read::documents_on(&mut tx, owner, &ids).await?;
        let mut definitions = Vec::with_capacity(ids.len());
        let mut query = read::SourceQuery::default();
        for id in ids {
            let Some(document) = stored.remove(&id) else {
                continue;
            };
            let channel: StoredPersonal = serde_json::from_value(document)?;
            require_collection(&channel.definition.sources, negotiation)?;
            query
                .include(&channel.definition.sources)
                .map_err(contract_error)?;
            definitions.push(channel.definition);
        }
        let readable = query.readable_on(&mut tx, &corpus).await?;
        tx.commit().await?;
        documents.extend(
            definitions
                .into_iter()
                .filter(|definition| readable.includes(&definition.sources))
                .map(ChannelDocument::Personal),
        );
        Ok(documents)
    }
    pub async fn mode_negotiated(
        &self,
        owner: Uuid,
        negotiation: ChannelNegotiation,
    ) -> Result<NegotiatedChannelModeResponse> {
        require_personal(negotiation)?;
        let response = self.finite_mode(owner, true).await?;
        let mut sessions = response
            .sessions
            .into_iter()
            .map(ChannelSessionDocument::Finite)
            .collect::<Vec<_>>();
        let ids=sqlx::query_scalar!("SELECT id AS \"id!\" FROM readable_channels WHERE owner_id=$1 AND document->>'kind'='personal' ORDER BY created_at,id" ,owner).fetch_all(&self.pool).await?;
        for id in ids {
            let session = match self
                .personal_session(owner, id, negotiation)
                .await
            {
                Err(error)
                    if !matches!(error, MediaError::NotFound(_))
                        && !is_transaction_retry(&error) =>
                {
                    tracing::warn!(channel = %id, %error, "Channel forecast failed; reading its saved position");
                    self.saved_personal_session(owner, id, negotiation).await
                }
                session => session,
            };
            match session {
                Ok(session) => {
                    sessions.push(ChannelSessionDocument::Personal(session))
                }
                Err(MediaError::NotFound(_)) => {}
                Err(error) => return Err(error),
            }
        }
        let mut mode: ChannelMode = sqlx::query_scalar!(
            "SELECT document FROM channel_modes WHERE owner_id=$1",
            owner
        )
        .fetch_optional(&self.pool)
        .await?
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
        if mode.active_channel_id.is_some_and(|id| {
            !sessions.iter().any(|s| match s {
                ChannelSessionDocument::Finite(session) => {
                    session.channel_id == id
                }
                ChannelSessionDocument::Personal(session) => {
                    session.channel_id == id
                }
            })
        }) {
            mode.active_channel_id = None;
            mode.device_id = None;
        }
        Ok(NegotiatedChannelModeResponse { mode, sessions })
    }
    pub async fn follow_series(
        &self,
        owner: Uuid,
        request: FollowChannelRequest,
        negotiation: ChannelNegotiation,
    ) -> Result<FollowChannelResponse> {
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
                        .follow_series_on(tx, owner, request, negotiation)
                        .await
                })
            },
        )
        .await
    }

    async fn follow_series_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        request: FollowChannelRequest,
        negotiation: ChannelNegotiation,
    ) -> Result<FollowChannelResponse> {
        require_personal(negotiation)?;
        if !matches!(request.media_id, MediaID::Series(_)) {
            return Err(invalid("channel_source_series_required"));
        }

        self.lock_mode(owner, tx).await?;
        let corpus = corpus_on(tx, owner).await?;
        let entry = SourceEntry {
            source_id: Uuid::now_v7(),
            source: PersonalChannelSource::Series {
                media_id: request.media_id,
            },
            collection_processing: CollectionProcessing::AfterEpisode,
            progress_policy: ChannelProgressPolicy::Ordinary,
            independent_start: None,
            caught_up: CaughtUpBehavior::Wait,
        };
        let (selected, _) = resolve_sources_on(
            self,
            tx,
            &corpus,
            std::slice::from_ref(&entry),
            SourceRead::Individual,
        )
        .await?;
        PostgresWatchStatusRepository::lock_watch_account(tx, owner).await?;
        let key = selected[0]
            .evidence
            .canonical_series_key
            .ok_or_else(|| conflict("channel_source_identity_unavailable"))?;
        let input = json!({"follow_series":request});
        if let Some(value) =
            receipt(owner, request.command_id, &input, tx).await?
        {
            return Ok(serde_json::from_value(value)?);
        }
        let id=sqlx::query_scalar!("SELECT id FROM channels WHERE owner_id=$1 AND personal_follow_role='normal_personal' AND NOT personal_archived" ,owner).fetch_optional(&mut **tx).await?;
        let mut stored = if let Some(id) = id {
            self.load_personal_on(tx, owner, id).await?
        } else {
            let definition = PersonalChannelDefinitionV2 {
                id: Uuid::now_v7(),
                schema_version: 2,
                revision: 0,
                title: "Following".into(),
                archived: false,
                source_order: SourceOrder::ShuffledRounds,
                turn_length: TurnLength::OneItem,
                sources: Vec::new(),
                follow_role: Some(ChannelFollowRole::NormalPersonal),
            };
            StoredPersonal {
                kind: "personal".into(),
                navigation: PersonalNavigation::default(),
                session: empty_session(&definition),
                definition,
            }
        };
        let (mut sources, _) = resolve_sources_on(
            self,
            tx,
            &corpus,
            &stored.definition.sources,
            SourceRead::IndividualWithNotices,
        )
        .await?;
        let existing = sources
            .iter()
            .find(|s| {
                s.entry.progress_policy == ChannelProgressPolicy::Ordinary
                    && matches!(
                        s.entry.source,
                        PersonalChannelSource::Series { .. }
                    )
                    && s.evidence.canonical_series_key == Some(key)
            })
            .map(|s| s.entry.source_id);
        let source_id = existing.unwrap_or(entry.source_id);
        if existing.is_none() {
            if stored.definition.sources.len() >= PERSONAL_MAX_SOURCES {
                return Err(invalid("channel_source_limit_exceeded"));
            }
            let old = stored.definition.clone();
            stored.definition.sources.push(entry.clone());
            bump(&mut stored.definition.revision)?;
            bump(&mut stored.session.scheduler_revision)?;
            stored.session.definition_revision = stored.definition.revision;
            reconcile_personal_round(
                &mut stored.session.round,
                &old,
                &stored.definition,
            );
            stored.session.source_states.push(PersonalSourceState {
                source_id,
                traversal_revision: 0,
                state: SourceReadiness::Waiting,
                suspended_turn_id: None,
            });
            sources.extend(selected);
            self.store_personal_on(tx, owner, &stored).await?;
            let mut traversal = PersonalTraversal::default();
            reconcile_personal_traversal(
                &mut traversal,
                sources.last().expect("selected source"),
            )
            .map_err(contract_error)?;
            store_traversal_on(
                tx,
                owner,
                stored.definition.id,
                source_id,
                &traversal,
                None,
            )
            .await?;
        }
        let traversals =
            load_traversals_on(tx, owner, stored.definition.id).await?;
        let cursors = load_cursors_on(tx, owner, stored.definition.id).await?;
        stored.session.future = simulate_forecast(
            &stored.definition,
            &stored.session,
            &sources,
            &traversals,
            &cursors,
            ledger::watch_revision_on(tx, owner).await?,
            &corpus,
            PERSONAL_MAX_FORECAST_ITEMS,
            Vec::new(),
            tx,
            None,
        )
        .await?;
        self.store_personal_on(tx, owner, &stored).await?;
        let response = FollowChannelResponse {
            channel: stored.definition,
            source_id,
            canonical_series_key: key,
            already_member: existing.is_some(),
        };
        write_receipt(
            owner,
            request.command_id,
            input,
            serde_json::to_value(&response)?,
            tx,
        )
        .await?;

        Ok(response)
    }
    pub async fn following(
        &self,
        owner: Uuid,
        negotiation: ChannelNegotiation,
    ) -> Result<FollowingResponse> {
        require_personal(negotiation)?;
        let mut tx = self.source_transaction().await?;
        let corpus = corpus_on(&mut tx, owner).await?;
        let id=sqlx::query_scalar!("SELECT id FROM channels WHERE owner_id=$1 AND personal_follow_role='normal_personal' AND NOT personal_archived" ,owner).fetch_optional(&mut *tx).await?;
        let mut members = Vec::new();
        if let Some(id) = id {
            let stored = self.load_personal_on(&mut tx, owner, id).await?;
            let (sources, _) = resolve_sources_on(
                self,
                &mut tx,
                &corpus,
                &stored.definition.sources,
                SourceRead::IndividualWithNotices,
            )
            .await?;
            for source in sources {
                if source.entry.progress_policy
                    == ChannelProgressPolicy::Ordinary
                    && matches!(
                        source.entry.source,
                        PersonalChannelSource::Series { .. }
                    )
                {
                    if let Some(key) = source.evidence.canonical_series_key {
                        members.push(FollowingMember {
                            canonical_series_key: key,
                            channel_id: id,
                            source_id: source.entry.source_id,
                        });
                    }
                }
            }
        }
        tx.commit().await?;
        Ok(FollowingResponse { members })
    }
    pub(super) async fn release_personal_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        id: Uuid,
    ) -> Result<()> {
        if !Self::personal_kind_on(tx, owner, id).await? {
            self.release_programme_on(tx, owner, id).await?;
            return Ok(());
        }
        let mut stored = self.load_personal_on(tx, owner, id).await?;
        stored.release_delivery();
        bump(&mut stored.session.revision)?;
        self.store_personal_on(tx, owner, &stored).await
    }
}

impl PostgresChannelRepository {
    /// Owner-only discriminator for transport decoding. This does not authorize
    /// a command or disclose catalog data; the selected transaction still does.
    pub async fn has_personal_command_receipt(
        &self,
        owner: Uuid,
        command: Uuid,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar!("SELECT request ? 'personal_command' AS \"personal!\" FROM channel_receipts WHERE owner_id=$1 AND command_id=$2", owner, command).fetch_optional(&self.pool).await?.unwrap_or(false))
    }
    pub async fn command_targets_personal(
        &self,
        owner: Uuid,
        target: Option<Uuid>,
    ) -> Result<bool> {
        let id = if target.is_some() {
            target
        } else {
            sqlx::query_scalar!(
                "SELECT document FROM channel_modes WHERE owner_id=$1",
                owner
            )
            .fetch_optional(&self.pool)
            .await?
            .and_then(|v| {
                v.get("active_channel_id")
                    .and_then(|s| s.as_str())
                    .and_then(|s| Uuid::parse_str(s).ok())
            })
        };
        if let Some(id) = id {
            self.is_personal_channel(owner, id).await
        } else {
            Ok(false)
        }
    }
}
