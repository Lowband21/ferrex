//! Read existing channel state in one snapshot; never run a programming command.
use super::*;
use crate::{
    database::repositories::{
        collections::channel_source::corpus_on,
        watch_status::programme_identities_on,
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
            r#"SELECT id,document FROM channels WHERE owner_id=$1 AND id=ANY($2)
                 AND CASE WHEN document->>'kind'='personal' THEN true ELSE
                    content_account_can_read_channel_preview($1,document->'definition'->'preview')
                    AND content_account_can_read_entries($1,document->'session'->'lineup'->'entries') END"#,
            owner,&request.channel_ids,
        ).fetch_all(&mut *tx).await?;
        let mut documents = values
            .into_iter()
            .map(|r| (r.id, r.document))
            .collect::<HashMap<_, _>>();
        let mut drafts = HashMap::new();
        let mut collections = HashSet::new();
        for &id in &request.channel_ids {
            let Some(value) = documents.remove(&id) else {
                continue;
            };
            let draft = if value["kind"] == "personal" {
                personal_summary(
                    &corpus,
                    serde_json::from_value(value)?,
                    watch_revision,
                )?
            } else {
                finite_summary(serde_json::from_value(value)?)
            };
            if let Some(draft) = draft {
                if draft.card.channel_id != id {
                    return Err(invalid("channel_home_document_invalid"));
                }
                collections.extend(draft.collection);
                drafts.insert(id, draft);
            }
        }
        let (_, readable) =
            readable_sources_on(&mut tx, &corpus, HashSet::new(), collections)
                .await?;
        drafts.retain(|_, draft| {
            draft.collection.is_none_or(|id| readable.contains(&id))
        });
        // The same programme can occupy both rows and multiple channels.
        // Authorize each unique title once without resolving any future turns.
        let media = drafts
            .values()
            .flat_map(|draft| [draft.current, draft.next])
            .flatten()
            .map(|programme| programme.media_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let programmes =
            programme_identities_on(&mut tx, &corpus, &media).await?;
        let mut cards = Vec::new();
        let mut unavailable_channel_ids = Vec::new();
        for id in request.channel_ids {
            if let Some(draft) = drafts.remove(&id) {
                cards.push(draft.finish(&programmes));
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

async fn readable_sources_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    series: HashSet<Uuid>,
    collections: HashSet<Uuid>,
) -> Result<(HashSet<Uuid>, HashSet<Uuid>)> {
    let mut readable_series = HashSet::new();
    let mut readable_collections = HashSet::new();
    if !series.is_empty() || !collections.is_empty() {
        let libraries = corpus
            .library_ids()
            .iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        let series = series.into_iter().collect::<Vec<_>>();
        let collections = collections.into_iter().collect::<Vec<_>>();
        for row in sqlx::query!(
                r#"SELECT id AS "id!", false AS "collection!" FROM series WHERE id=ANY($1) AND library_id=ANY($2)
                   UNION ALL
                   SELECT id,true FROM collection_definitions WHERE id=ANY($3) AND owner_type='user'
                       AND owner_user_id=$4 AND visibility='private' AND kind<>'system'
                       AND archived_at IS NULL AND deleted_at IS NULL AND (library_id IS NULL OR library_id=ANY($2))"#,
                &series,&libraries,&collections,corpus.account_id()
            ).fetch_all(&mut **tx).await? {
                if row.collection { readable_collections.insert(row.id); } else { readable_series.insert(row.id); }
            }
    }

    Ok((readable_series, readable_collections))
}

type Programmes = HashMap<MediaID, (CanonicalMediaKey, String)>;

#[derive(Clone, Copy)]
struct Programme {
    media_id: MediaID,
    expected_key: Option<CanonicalMediaKey>,
    occurrence_id: Option<Uuid>,
    turn_id: Option<Uuid>,
    source_id: Option<Uuid>,
}
impl Programme {
    fn resolve(self, programmes: &Programmes) -> Option<ChannelSummaryItemV1> {
        let (key, title) = programmes.get(&self.media_id)?;
        if self.expected_key.is_some_and(|expected| expected != *key) {
            return None;
        }
        Some(ChannelSummaryItemV1 {
            media_id: self.media_id,
            canonical_media_key: Some(*key),
            title: title.clone(),
            occurrence_id: self.occurrence_id,
            turn_id: self.turn_id,
            source_id: self.source_id,
        })
    }
}

struct SummaryDraft {
    collection: Option<Uuid>,
    current: Option<Programme>,
    next: Option<Programme>,
    card: HomeChannelSummaryV1,
}
impl SummaryDraft {
    fn finish(mut self, programmes: &Programmes) -> HomeChannelSummaryV1 {
        let card = &mut self.card;
        card.current = self.current.and_then(|item| item.resolve(programmes));
        let missing = self.current.is_some() && card.current.is_none();
        // A committed occurrence may survive an unavailable current item.
        // A speculative forecast never does.
        card.next_preview = self
            .next
            .filter(|item| !missing || item.occurrence_id.is_some())
            .and_then(|item| item.resolve(programmes));
        card.preview_stale |=
            missing || self.next.is_some() && card.next_preview.is_none();
        if card.preview_stale
            && (card.kind == HomeChannelKindV1::Finite
                || card.next_preview.is_none())
        {
            card.preview_revision = None;
        }
        self.card
    }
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
    let programmes = programme_identities_on(tx, corpus, &[media_id]).await?;
    Ok(Programme {
        media_id,
        expected_key,
        occurrence_id,
        turn_id,
        source_id,
    }
    .resolve(&programmes))
}

fn finite_summary(stored: StoredChannel) -> Option<SummaryDraft> {
    let definition = stored.definition;
    let session = stored.session;
    if definition.archived {
        return None;
    }
    let collection = match definition.preview.request.source {
        ChannelSource::Collection { collection_id } => Some(collection_id.0),
        _ => None,
    };
    let available = session.status != ChannelSessionStatus::Exhausted;
    let active = session.has_started && available;
    let at = |index: usize| {
        session.lineup.entries.get(index).map(|entry| Programme {
            media_id: entry.media_id,
            expected_key: None,
            occurrence_id: Some(entry.occurrence_id),
            turn_id: None,
            source_id: None,
        })
    };
    let current = if active { at(session.cursor) } else { None };
    let next = if available {
        at(session.cursor.saturating_add(usize::from(active)))
    } else {
        None
    };
    Some(SummaryDraft {
        collection,
        current,
        next,
        card: HomeChannelSummaryV1 {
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
            current: None,
            next_preview: None,
            preview_revision: Some(session.lineup.content_hash),
            preview_stale: active && current.is_none(),
        },
    })
}

fn personal_summary(
    corpus: &AuthorizedCorpus,
    stored: personal::StoredPersonal,
    watch_revision: Option<i64>,
) -> Result<Option<SummaryDraft>> {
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
                *slot = Some(Programme {
                    media_id: item.media_id,
                    expected_key: Some(item.canonical_media_key),
                    occurrence_id: Some(item.occurrence_id),
                    turn_id: Some(turn.turn_id),
                    source_id: Some(turn.source_id),
                });
            }
        }
        if next_preview.is_some() {
            preview_revision = Some(turn.content_hash.clone());
        }
    }
    if next_preview.is_none() && !definition.sources.is_empty() {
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
                    next_preview = Some(Programme {
                        media_id: item.media_id,
                        expected_key: Some(item.canonical_media_key),
                        occurrence_id: None,
                        turn_id: None,
                        source_id: Some(turn.source_id),
                    });
                }
            }
            preview_revision = Some(future.forecast_revision.clone());
        }
    }
    Ok(Some(SummaryDraft {
        collection: None,
        current,
        next: next_preview,
        card: HomeChannelSummaryV1 {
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
            current: None,
            next_preview: None,
            preview_revision,
            preview_stale,
        },
    }))
}
