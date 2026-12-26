//! Read existing channel state in one snapshot; never run a programming command.
use super::*;
use crate::{
    api::types::home::HomeChannelSlot,
    application::channels::shared_run::Selection,
    database::repositories::{
        collections::channel_source::corpus_on,
        watch_status::programme_identities_on,
    },
    domain::{content_access::AuthorizedCorpus, watch::CanonicalMediaKey},
};

impl PostgresChannelRepository {
    /// A Home window needs the kind and the saved cursor. Keep the full
    /// session (including its ticket and programme) out of this display read.
    pub(crate) async fn authorized_channel_slots_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        requested_ids: &[Uuid],
    ) -> Result<Vec<HomeChannelSlot>> {
        let headers = self
            .authorized_headers_on(tx, corpus, requested_ids)
            .await?;
        let snapshots =
            shared::snapshot_on(tx, corpus.account_id(), requested_ids).await?;
        Ok(headers
            .into_iter()
            .map(|header| {
                let (position_ms, duration_ms) =
                    snapshots.get(&header.id).map_or(
                        (header.position_ms, header.duration_ms),
                        |group| (group.position_ms, None),
                    );
                HomeChannelSlot {
                    channel_id: header.id,
                    title: header.title,
                    kind: header.kind,
                    poster: None,
                    backdrop: None,
                    session_id: header.session_id,
                    session_revision: header.session_revision,
                    position_ms,
                    duration_ms,
                    continue_index: None,
                }
            })
            .collect())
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
        let mode = read::mode_on(&mut tx, owner).await?;
        let watch_revision: Option<i64> = sqlx::query_scalar!(r#"SELECT sequence AS "sequence!" FROM catalog_index_watch_sequence WHERE account_id=$1"#,
            owner).fetch_optional(&mut *tx).await?;
        let mut documents =
            read::documents_on(&mut tx, owner, &request.channel_ids).await?;
        let shared =
            shared::snapshot_on(&mut tx, owner, &request.channel_ids).await?;
        let mut drafts = HashMap::new();
        let mut query = read::SourceQuery::default();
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
            if let Some(mut draft) = draft {
                if draft.card.channel_id != id {
                    return Err(invalid("channel_home_document_invalid"));
                }
                if let Some(snapshot) = shared.get(&id) {
                    draft.use_shared(*snapshot);
                }
                if let Some(id) = draft.collection {
                    query.add_collection(id);
                }
                drafts.insert(id, draft);
            }
        }
        let readable = query.readable_on(&mut tx, &corpus).await?;
        drafts.retain(|_, draft| {
            draft
                .collection
                .is_none_or(|id| readable.has_collection(id))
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
    /// The session ids still fence the viewer's own local commands. The
    /// display never substitutes their personal place for the shared run.
    fn use_shared(&mut self, snapshot: shared::SharedSnapshot) {
        let programme = |item: Selection, occurrence_id| Programme {
            media_id: item.media,
            expected_key: item.identity,
            occurrence_id,
            turn_id: item.turn.map(|(turn, _)| turn),
            source_id: item.turn.map(|(_, source)| source),
        };
        self.current = snapshot
            .current
            .map(|item| programme(item, snapshot.occurrence));
        self.next = snapshot.next.map(|item| programme(item, None));
        self.card.preview_stale = false;
        self.card.preview_revision =
            snapshot.occurrence.map(|id| id.to_string());
        let ended = snapshot.occurrence.is_some() && self.current.is_none();
        self.card.server_state = match self.card.kind {
            HomeChannelKindV1::Finite => {
                HomeChannelServerStateV1::Finite(if ended {
                    ChannelSessionStatus::Exhausted
                } else {
                    ChannelSessionStatus::Paused
                })
            }
            HomeChannelKindV1::Personal => {
                HomeChannelServerStateV1::Personal(if ended {
                    PersonalSessionStatus::Waiting
                } else {
                    PersonalSessionStatus::Paused
                })
            }
        };
    }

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
