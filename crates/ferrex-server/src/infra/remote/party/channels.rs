//! A party tunes a private channel by copying its permitted schedule. Never
//! transfer channel mode, issue a channel ticket or advance a personal cursor.
use super::*;
use ferrex_core::{
    api::types::channels::*,
    database::repositories::channels::PostgresChannelRepository,
};
use ferrex_remote_core::{
    hub::{ChannelItem, ChannelRef, PartyChannel},
    party::{PartyChoice, PartyResult},
};
use std::collections::VecDeque;

const VERSIONS: ChannelNegotiation = ChannelNegotiation {
    personal_channels_version: Some(PERSONAL_CHANNELS_VERSION),
    collection_source_version: Some(COLLECTION_SOURCE_VERSION),
};

fn repo(state: &AppState) -> PostgresChannelRepository {
    PostgresChannelRepository::new(state.postgres().pool().clone())
}

fn description(document: ChannelDocument) -> Option<(Uuid, u64, Text)> {
    match document {
        ChannelDocument::Finite(d) if !d.archived => {
            Some((d.id, d.revision, label(d.preview.request.title)?))
        }
        ChannelDocument::Personal(d) if !d.archived => {
            Some((d.id, d.revision, label(d.title)?))
        }
        _ => None,
    }
}

pub(super) async fn list(
    state: &AppState,
    owner: Uuid,
) -> Option<Vec<PartyResult>> {
    let documents = repo(state).list_negotiated(owner, VERSIONS).await.ok()?;
    let mut choices: Vec<_> = documents
        .into_iter()
        .filter_map(description)
        .map(|(channel, revision, title)| PartyResult {
            choice: PartyChoice::Channel { channel, revision },
            title,
        })
        .collect();
    choices.sort_by(|a, b| a.title.as_str().cmp(b.title.as_str()));
    Some(choices)
}

pub(super) async fn definition(
    state: &AppState,
    source: ChannelRef,
) -> Option<(Text, bool)> {
    let repo = repo(state);
    let ChannelRef {
        owner,
        id,
        revision,
    } = source;
    let personal = repo.is_personal_channel(owner, id).await.ok()?;
    let document = if personal {
        ChannelDocument::Personal(
            repo.personal_get(owner, id, VERSIONS).await.ok()?,
        )
    } else {
        ChannelDocument::Finite(
            repo.get_qualified(owner, id, VERSIONS.collection_source_version)
                .await
                .ok()?,
        )
    };
    let (channel, current, title) = description(document)?;
    (channel == id && current == revision).then_some((title, personal))
}

fn entry(media: MediaID, ms: u64) -> Option<ChannelItem> {
    let (item, episode) = match media {
        MediaID::Movie(id) => (id.0, false),
        MediaID::Episode(id) => (id.0, true),
        _ => return None,
    };
    (!item.is_nil()).then_some(ChannelItem {
        item,
        episode,
        position_us: ms.saturating_mul(1_000),
    })
}

pub(super) async fn tune(
    state: &AppState,
    source: ChannelRef,
) -> Option<(ChannelItem, PartyChannel)> {
    let (title, personal) = definition(state, source).await?;
    let mut remaining = VecDeque::new();
    let repo = repo(state);
    let ChannelRef {
        owner,
        id,
        revision,
    } = source;
    if personal {
        let session = repo.personal_session(owner, id, VERSIONS).await.ok()?;
        if session.definition_revision != revision
            || session.status == PersonalSessionStatus::NeedsAttention
        {
            return None;
        }
        if let Some(turn) = session.current_turn {
            for (index, item) in turn
                .items
                .into_iter()
                .skip(usize::from(session.item_index))
                .enumerate()
            {
                let ms = if index == 0 {
                    session.position_ms
                } else {
                    item.initial_position_ms
                };
                remaining.push_back(entry(item.media_id, ms)?);
            }
        }
        // The scheduler simulates completion of the protected turn on copies
        // before generating these turns. Their media IDs are proposals only,
        // checked again for every account on each ordinary party start.
        for turn in session.future.turns {
            for item in turn.items {
                remaining
                    .push_back(entry(item.media_id, item.resume_position_ms)?);
            }
        }
    } else {
        let session = repo.session(owner, id).await.ok()?;
        if session.lineup.definition_revision != revision
            || session.status == ChannelSessionStatus::NeedsAttention
        {
            return None;
        }
        let exhausted = session.status == ChannelSessionStatus::Exhausted;
        let cursor = if exhausted { 0 } else { session.cursor };
        for (index, item) in
            session.lineup.entries.into_iter().skip(cursor).enumerate()
        {
            let ms = if index == 0 && !exhausted {
                session.position_ms
            } else {
                item.resume_position_ms
            };
            remaining.push_back(entry(item.media_id, ms)?);
        }
    }
    Some((
        remaining.pop_front()?,
        PartyChannel {
            source,
            title,
            remaining,
        },
    ))
}
