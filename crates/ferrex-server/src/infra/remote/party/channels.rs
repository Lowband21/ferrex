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
            Some((d.id, d.revision, label(d.preview.request.title).ok()?))
        }
        ChannelDocument::Personal(d) if !d.archived => {
            Some((d.id, d.revision, label(d.title).ok()?))
        }
        _ => None,
    }
}

pub(super) async fn list(
    state: &AppState,
    owner: Uuid,
) -> Look<Vec<PartyResult>> {
    let documents = repo(state).list_negotiated(owner, VERSIONS).await?;
    let mut choices: Vec<_> = documents
        .into_iter()
        .filter_map(description)
        .map(|(channel, revision, title)| PartyResult {
            choice: PartyChoice::Channel { channel, revision },
            title,
        })
        .collect();
    choices.sort_by(|a, b| a.title.as_str().cmp(b.title.as_str()));
    Ok(choices)
}

pub(super) async fn definition(
    state: &AppState,
    source: ChannelRef,
) -> Look<(Text, bool)> {
    let repo = repo(state);
    let ChannelRef {
        owner,
        id,
        revision,
    } = source;
    let personal = repo.is_personal_channel(owner, id).await?;
    let document = if personal {
        ChannelDocument::Personal(repo.personal_get(owner, id, VERSIONS).await?)
    } else {
        ChannelDocument::Finite(
            repo.get_qualified(owner, id, VERSIONS.collection_source_version)
                .await?,
        )
    };
    description(document)
        .filter(|(channel, current, _)| *channel == id && *current == revision)
        .map(|(_, _, title)| (title, personal))
        .ok_or(No::Refused)
}

fn entry(media: MediaID, ms: u64) -> Look<ChannelItem> {
    let (item, episode) = match media {
        MediaID::Movie(id) => (id.0, false),
        MediaID::Episode(id) => (id.0, true),
        _ => return Err(No::Refused),
    };
    (!item.is_nil())
        .then_some(ChannelItem {
            item,
            episode,
            position_us: ms.saturating_mul(1_000),
        })
        .ok_or(No::Refused)
}

pub(super) async fn tune(
    state: &AppState,
    source: ChannelRef,
) -> Look<(ChannelItem, PartyChannel)> {
    let (title, personal) = definition(state, source).await?;
    let mut remaining = VecDeque::new();
    let repo = repo(state);
    let ChannelRef {
        owner,
        id,
        revision,
    } = source;
    if personal {
        let session = repo.personal_session(owner, id, VERSIONS).await?;
        if session.definition_revision != revision
            || session.status == PersonalSessionStatus::NeedsAttention
        {
            return Err(No::Refused);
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
        let session = repo.session(owner, id).await?;
        if session.lineup.definition_revision != revision
            || session.status == ChannelSessionStatus::NeedsAttention
        {
            return Err(No::Refused);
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
    Ok((
        remaining.pop_front().ok_or(No::Refused)?,
        PartyChannel {
            source,
            title,
            remaining,
        },
    ))
}
