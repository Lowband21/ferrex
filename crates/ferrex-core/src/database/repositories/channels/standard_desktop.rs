//! Read existing channel state in one snapshot; never run a programming command.
use super::*;
use crate::{
    database::repositories::{
        collections::channel_source::corpus_on, watch_status::ledger,
    },
    domain::{content_access::AuthorizedCorpus, watch::CanonicalMediaKey},
};

impl PostgresChannelRepository {
    /// Existing directory authorization only, in the caller's Home transaction.
    /// The 20-ID bound is a read window, not a limit on saved Home selections.
    /// No mode/session, programming, membership or watch state is initialized.
    pub(crate) async fn authorized_channel_ids_in_transaction(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        requested_ids: &[Uuid],
    ) -> crate::error::Result<Vec<Uuid>> {
        if requested_ids.len() > HOME_CHANNEL_SUMMARIES_MAX
            || requested_ids.iter().any(Uuid::is_nil)
            || requested_ids.iter().collect::<HashSet<_>>().len()
                != requested_ids.len()
        {
            return Err(invalid("channel_home_ids_request_invalid"));
        }
        let current = corpus_on(&mut **tx, corpus.account_id()).await?;
        if current.server_id() != corpus.server_id()
            || current.policy_revision() != corpus.policy_revision()
            || current.corpus_revision() != corpus.corpus_revision()
            || current.library_ids() != corpus.library_ids()
        {
            return Err(conflict("channel_home_authority_changed"));
        }
        let values = sqlx::query!(
            r#"SELECT id,document,CASE WHEN COALESCE(document->>'kind','finite')='finite' THEN COALESCE(content_account_can_read_channel_preview($1,document->'definition'->'preview') AND content_account_can_read_entries($1,document->'session'->'lineup'->'entries'),false) ELSE true END AS "readable!" FROM channels WHERE owner_id=$1 AND id=ANY($2)"#,
            current.account_id(),
            requested_ids,
        )
        .fetch_all(&mut **tx)
        .await?;
        let mut documents = values
            .into_iter()
            .map(|r| (r.id, (r.document, r.readable)))
            .collect::<HashMap<_, _>>();
        let libraries = current
            .library_ids()
            .iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        let mut authorized = Vec::new();
        for id in requested_ids {
            let Some((document, readable)) = documents.remove(id) else {
                continue;
            };
            if !readable {
                continue;
            }
            match document.get("kind").and_then(Value::as_str) {
                Some("personal") => {
                    let definition: PersonalChannelDefinitionV2 =
                        serde_json::from_value(document["definition"].clone())?;
                    if definition.id != *id {
                        return Err(invalid("channel_home_document_invalid"));
                    }
                    let mut allowed = true;
                    // Check authored reference access, never resolve collection
                    // members, playable episodes, forecasts or retained turns.
                    // Empty future sources are valid owned metadata.
                    for entry in &definition.sources {
                        let readable = match entry.source {
                            PersonalChannelSource::Collection { collection_id } =>
                                collection_available_on(tx, &current, collection_id).await?,
                            PersonalChannelSource::Series { media_id: MediaID::Series(series_id) } =>
                                sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM series WHERE id=$1 AND library_id=ANY($2)) AS "readable!""#,
                                    series_id.0, &libraries).fetch_one(&mut **tx).await?,
                            PersonalChannelSource::Series { .. } => return Err(invalid("channel_source_series_required")),
                        };
                        if !readable {
                            allowed = false;
                            break;
                        }
                    }
                    if allowed {
                        authorized.push(*id);
                    }
                }
                None | Some("finite") => {
                    let definition: ChannelDefinition =
                        serde_json::from_value(document["definition"].clone())?;
                    if definition.id != *id {
                        return Err(invalid("channel_home_document_invalid"));
                    }
                    // Directory qualification validates sealed collection
                    // evidence. An unavailable source is presentation state,
                    // not a new denial of readable finite channel metadata.
                    match self
                        .disclose_definition_on(
                            &mut **tx,
                            &current,
                            definition,
                            Some(COLLECTION_SOURCE_VERSION),
                        )
                        .await
                    {
                        Ok(_) => authorized.push(*id),
                        Err(MediaError::NotFound(_)) => {}
                        Err(error) => return Err(error),
                    }
                }
                _ => return Err(invalid("channel_home_document_invalid")),
            }
        }
        Ok(authorized)
    }

    pub async fn home_channel_summaries(
        &self,
        owner: Uuid,
        request: HomeChannelSummariesRequestV1,
        negotiation: ChannelNegotiation,
    ) -> Result<HomeChannelSummariesV1> {
        if request.version != HOME_CHANNEL_SUMMARIES_VERSION {
            return Err(conflict("channel_standard_desktop_upgrade_required"));
        }
        if negotiation.personal_channels_version
            != Some(PERSONAL_CHANNELS_VERSION)
        {
            return Err(conflict("channel_personal_upgrade_required"));
        }
        if negotiation.collection_source_version
            != Some(COLLECTION_SOURCE_VERSION)
        {
            return Err(conflict("channel_source_upgrade_required"));
        }
        if request.channel_ids.len() > HOME_CHANNEL_SUMMARIES_MAX
            || request.channel_ids.iter().any(Uuid::is_nil)
            || request.channel_ids.iter().collect::<HashSet<_>>().len()
                != request.channel_ids.len()
        {
            return Err(invalid("channel_home_summary_request_invalid"));
        }
        let mut tx = self.source_transaction().await?;
        let corpus = corpus_on(&mut tx, owner).await?;
        // Read mode directly; lock_mode would initialize state on an empty read.
        let mode: ChannelMode = sqlx::query_scalar!(
            r#"SELECT document AS "document!" FROM channel_modes WHERE owner_id=$1"#,
            owner,
        )
        .fetch_optional(&mut *tx)
        .await?
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
        let watch_revision: Option<i64> = sqlx::query_scalar!(r#"SELECT sequence AS "sequence!" FROM catalog_index_watch_sequence WHERE account_id=$1"#,
            owner).fetch_optional(&mut *tx).await?;
        let values = sqlx::query!(
            "SELECT id,document FROM channels WHERE owner_id=$1 AND id=ANY($2)",
            owner,
            &request.channel_ids,
        )
        .fetch_all(&mut *tx)
        .await?;
        let mut documents = values
            .into_iter()
            .map(|r| (r.id, r.document))
            .collect::<HashMap<_, _>>();
        let mut cards = Vec::new();
        let mut unavailable_channel_ids = Vec::new();
        for id in request.channel_ids {
            let card = if let Some(value) = documents.remove(&id) {
                if value["kind"] == "personal" {
                    personal_summary_on(
                        &mut tx,
                        &corpus,
                        serde_json::from_value(value)?,
                        watch_revision,
                    )
                    .await?
                } else {
                    let readable: bool = sqlx::query_scalar!(r#"SELECT (content_account_can_read_channel_preview($1,$2) AND content_account_can_read_entries($1,$3)) AS "readable!""#,
                        owner, &value["definition"]["preview"], &value["session"]["lineup"]["entries"])
                        .fetch_one(&mut *tx).await?;
                    if readable {
                        finite_summary_on(
                            &mut tx,
                            &corpus,
                            serde_json::from_value(value)?,
                        )
                        .await?
                    } else {
                        None
                    }
                }
            } else {
                None
            };
            if let Some(card) = card {
                cards.push(card);
            } else {
                unavailable_channel_ids.push(id);
            }
        }
        tx.commit().await?;
        Ok(HomeChannelSummariesV1 {
            version: HOME_CHANNEL_SUMMARIES_VERSION,
            mode,
            cards,
            unavailable_channel_ids,
        })
    }
}

async fn collection_available_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    id: CollectionId,
) -> Result<bool> {
    let libraries: Vec<_> =
        corpus.library_ids().iter().map(|id| id.0).collect();
    Ok(sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM collection_definitions WHERE id=$1 AND owner_type='user' AND owner_user_id=$2 AND visibility='private' AND kind<>'system' AND archived_at IS NULL AND deleted_at IS NULL AND (library_id IS NULL OR library_id=ANY($3))) AS "available!""#,
        id.0, corpus.account_id(), &libraries).fetch_one(&mut **tx).await?)
}

pub(super) async fn item_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    media_id: MediaID,
    expected_key: Option<CanonicalMediaKey>,
    occurrence_id: Option<Uuid>,
    turn_id: Option<Uuid>,
    source_id: Option<Uuid>,
) -> Result<Option<ChannelSummaryItemV1>> {
    let key = match ledger::resolve_on(tx, corpus, media_id).await {
        Ok((_, key)) => key,
        Err(MediaError::NotFound(_)) | Err(MediaError::Conflict(_)) => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    if expected_key.is_some_and(|expected| expected != key) {
        return Ok(None);
    }
    let libraries: Vec<_> =
        corpus.library_ids().iter().map(|id| id.0).collect();
    let title: Option<String> = match media_id {
        MediaID::Episode(id) => {
            sqlx::query_scalar!(r#"SELECT COALESCE(em.name,'Episode '||er.episode_number::text) AS "title!" FROM episode_references er JOIN series s ON s.id=er.series_id LEFT JOIN episode_metadata em ON em.episode_id=er.id WHERE er.id=$1 AND s.library_id=ANY($2)"#,
                id.0, &libraries).fetch_optional(&mut **tx).await?
        }
        MediaID::Movie(id) => sqlx::query_scalar!(r#"SELECT COALESCE(mm.title,mr.title) AS "title!" FROM movie_references mr LEFT JOIN movie_metadata mm ON mm.movie_id=mr.id WHERE mr.id=$1 AND mr.library_id=ANY($2)"#,
            id.0, &libraries).fetch_optional(&mut **tx).await?,
        _ => return Ok(None),
    };
    Ok(title.map(|title| ChannelSummaryItemV1 {
        media_id,
        canonical_media_key: Some(key),
        title,
        occurrence_id,
        turn_id,
        source_id,
    }))
}

async fn finite_summary_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    stored: StoredChannel,
) -> Result<Option<HomeChannelSummaryV1>> {
    let definition = stored.definition;
    let session = stored.session;
    if definition.archived {
        return Ok(None);
    }
    if let ChannelSource::Collection { collection_id } =
        definition.preview.request.source
    {
        if !collection_available_on(tx, corpus, collection_id).await? {
            return Ok(None);
        }
    }
    let active = session.has_started
        && session.status != ChannelSessionStatus::Exhausted;
    let current = if active {
        if let Some(entry) = session.lineup.entries.get(session.cursor) {
            item_on(
                tx,
                corpus,
                entry.media_id,
                None,
                Some(entry.occurrence_id),
                None,
                None,
            )
            .await?
        } else {
            None
        }
    } else {
        None
    };
    let next_index = session.cursor.saturating_add(usize::from(active));
    let next_preview = if session.status != ChannelSessionStatus::Exhausted {
        if let Some(entry) = session.lineup.entries.get(next_index) {
            item_on(
                tx,
                corpus,
                entry.media_id,
                None,
                Some(entry.occurrence_id),
                None,
                None,
            )
            .await?
        } else {
            None
        }
    } else {
        None
    };
    let preview_stale = active && current.is_none()
        || session.lineup.entries.get(next_index).is_some()
            && next_preview.is_none()
            && session.status != ChannelSessionStatus::Exhausted;
    Ok(Some(HomeChannelSummaryV1 {
        channel_id: definition.id,
        kind: HomeChannelKindV1::Finite,
        title: definition.preview.request.title,
        definition_revision: definition.revision,
        session_id: session.id,
        session_revision: session.revision,
        server_state: HomeChannelServerStateV1::Finite(session.status),
        follow_role: None,
        source_count: 1,
        future_empty: false,
        current,
        next_preview,
        preview_revision: (!preview_stale)
            .then_some(session.lineup.content_hash),
        preview_stale,
    }))
}

async fn personal_summary_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    stored: personal::StoredPersonal,
    watch_revision: Option<i64>,
) -> Result<Option<HomeChannelSummaryV1>> {
    let definition = stored.definition;
    let session = stored.session;
    if definition.archived {
        return Ok(None);
    }
    let mut current = None;
    let mut next_preview = None;
    let mut preview_revision = None;
    let mut preview_stale = false;
    if let Some(turn) = &session.current_turn {
        for (offset, slot) in [(0, &mut current), (1, &mut next_preview)] {
            if let Some(item) =
                turn.items.get(usize::from(session.item_index) + offset)
            {
                *slot = item_on(
                    tx,
                    corpus,
                    item.media_id,
                    Some(item.canonical_media_key),
                    Some(item.occurrence_id),
                    Some(turn.turn_id),
                    Some(turn.source_id),
                )
                .await?;
                preview_stale |= slot.is_none();
            }
        }
        if next_preview.is_some() {
            preview_revision = Some(turn.content_hash.clone());
        }
    }
    if next_preview.is_none()
        && !preview_stale
        && !definition.sources.is_empty()
    {
        let future = &session.future;
        let age = Utc::now()
            .timestamp_millis()
            .saturating_sub(future.evaluated_at);
        // Collection membership revisions are not recorded in the cached forecast.
        // Its freshness cannot be proven here without resolving future programming.
        let fresh = !future.stale
            && !future.forecast_revision.is_empty()
            && future.definition_revision == definition.revision
            && future.scheduler_revision == session.scheduler_revision
            && watch_revision.and_then(|r| u64::try_from(r).ok())
                == Some(future.watch_revision)
            && future.policy_revision == corpus.policy_revision()
            && future.corpus_revision == corpus.corpus_revision()
            && age >= 0
            && u64::try_from(age)
                .ok()
                .is_some_and(|age| age < future.refresh_after_ms)
            && definition.sources.iter().all(|source| {
                matches!(source.source, PersonalChannelSource::Series { .. })
            });
        preview_stale = !fresh;
        if fresh {
            if let Some(turn) = future.turns.first() {
                if let Some(item) = turn.items.first() {
                    next_preview = item_on(
                        tx,
                        corpus,
                        item.media_id,
                        Some(item.canonical_media_key),
                        None,
                        None,
                        Some(turn.source_id),
                    )
                    .await?;
                    preview_stale = next_preview.is_none();
                }
            }
            if !preview_stale {
                preview_revision = Some(future.forecast_revision.clone());
            }
        }
    }
    Ok(Some(HomeChannelSummaryV1 {
        channel_id: definition.id,
        kind: HomeChannelKindV1::Personal,
        title: definition.title,
        definition_revision: definition.revision,
        session_id: session.id,
        session_revision: session.revision,
        server_state: HomeChannelServerStateV1::Personal(session.status),
        follow_role: definition.follow_role,
        source_count: u16::try_from(definition.sources.len())
            .map_err(|_| invalid("channel_source_limit_exceeded"))?,
        future_empty: definition.sources.is_empty(),
        current,
        next_preview,
        preview_revision,
        preview_stale,
    }))
}
