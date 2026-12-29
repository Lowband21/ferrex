//! Factual queue adapter for the existing playback and channel owners.

use crate::{
    activity::{Activity, activity},
    domains::library::series::{self, SeriesStatus},
    state::State,
};
use ferrex_core::player_prelude::{
    EpisodeID, MediaID, MediaIDLike, UserWatchState,
};
use ferrex_model::{EpisodeReference, Media};
use ferrex_player_playback::state::{ChannelLineupAction, SeriesEpisodes};
use ferrex_presentation::{
    play_intent::{EpisodeWatch, MediaKey, ms_from_seconds},
    queue::{
        QueueFacts, QueueItem, QueueSource, queue_for_role, queue_window,
        queue_window_offset,
    },
};

/// Factual remaining ordinary order for the current native source, bounded by the link contract.
pub(crate) fn upcoming(state: &State) -> Vec<ferrex_remote_core::wire::Item> {
    let player = &state.domains.player.state;
    let Some(queue) = player
        .queue
        .as_ref()
        .filter(|queue| queue.facts.source == QueueSource::Series)
    else {
        return Vec::new();
    };
    let Some(current) =
        player.current_media_id.map(|id| id.to_uuid().to_string())
    else {
        return Vec::new();
    };
    if queue.facts.current_key.as_ref() != Some(&current) {
        return Vec::new();
    }
    let Some(index) = player
        .queue_items
        .iter()
        .position(|item| item.key == current)
    else {
        return Vec::new();
    };
    player
        .queue_items
        .iter()
        .skip(index + 1)
        .filter_map(|item| item.media_id)
        .take(64)
        .map(|media| ferrex_remote_core::wire::Item {
            id: media.0,
            kind: ferrex_remote_core::wire::Kind::Video,
        })
        .collect()
}

/// Refresh the currently visible queue without creating a playback owner.
pub(crate) fn refresh(state: &mut State) {
    let navigate = state.domains.ui.state.channels.personal.item_navigation;
    state.domains.player.state.channel_item_navigation = false;
    state.domains.player.state.channel_lineup_action = None;
    if let Some((facts, items, extra)) = channel_queue(state, navigate) {
        let player = &mut state.domains.player.state;
        player.channel_item_navigation = navigate;
        player.channel_lineup_action = extra;
        let cursor = items
            .iter()
            .position(|item| Some(&item.key) == facts.current_key.as_ref())
            .unwrap_or(0);
        if player
            .queue
            .as_ref()
            .is_none_or(|queue| queue.facts.current_key != facts.current_key)
        {
            player.queue_offset = queue_window_offset(cursor as u32);
        }
        let offset =
            (player.queue_offset as usize).min(items.len().saturating_sub(1));
        player.queue =
            Some(queue_window(facts, offset as u32, &items[offset..]));
        player.queue_items = items;
        patch_progress(state);
        return;
    }
    let Some(current) = state.domains.player.state.current_media_id else {
        state.domains.player.state.queue = None;
        state.domains.player.state.queue_items.clear();
        return;
    };
    if !matches!(
        state.domains.player.state.playback_context,
        ferrex_player_playback::channel_mode::PlaybackContext::Ordinary
    ) {
        return;
    }
    if let MediaID::Episode(episode) = current {
        let player = &mut state.domains.player.state;
        if player.last_queue_episode.is_none_or(|origin| {
            origin.attempt != player.playback_attempt
                || origin.episode != episode
                || origin.layer.is_none()
        }) {
            let navigation = &state.domains.ui.state.navigation;
            player.last_queue_episode =
                Some(ferrex_player_playback::state::SeriesQueueReturnOrigin {
                    attempt: player.playback_attempt,
                    episode,
                    caller: navigation.caller(),
                    layer: navigation.view().playback,
                });
        }
    } else {
        state.domains.player.state.last_queue_episode = None;
    }
    let key = current.to_uuid().to_string();
    let series = series::playing(state);
    state.domains.player.state.series_episodes = match series {
        Some(SeriesStatus::Loading | SeriesStatus::NotLoaded) => {
            SeriesEpisodes::Loading
        }
        Some(SeriesStatus::Failed) => SeriesEpisodes::Failed,
        Some(SeriesStatus::Loaded) | None => SeriesEpisodes::Known,
    };
    let catalogue_generation = state
        .domains
        .ui
        .state
        .repo_accessor
        .catalogue_generation()
        .ok();
    if state
        .domains
        .player
        .state
        .queue
        .as_ref()
        .is_some_and(|queue| queue.facts.current_key.as_deref() == Some(&key))
        && state.domains.player.state.queue_catalogue_generation
            == catalogue_generation
    {
        patch_progress(state);
        return;
    }
    let repo = &state.domains.ui.state.repo_accessor;
    let watch = state.domains.media.state.get_watch_state();
    let mut items = Vec::new();
    let mut source = QueueSource::OneOff;
    let mut title = crate::domains::ui::playback_ui::ordinary::catalog_title(
        state, current,
    )
    .unwrap_or_else(|| "Now Playing".into());
    let episode = match repo.get(&current) {
        Ok(Media::Episode(episode)) => Some(episode),
        _ => None,
    };
    let sequence = super::update::episode_sequence(state);
    let rows = episode.as_ref().map(|episode| {
        if let Some(order) = sequence {
            return ferrex_player_media::selectors::ticket_episode_rows(
                repo,
                watch.as_ref(),
                episode.series_id,
                order,
            );
        }
        crate::domains::media::selectors::series_episode_rows_with_repo(
            repo,
            watch.as_ref(),
            episode.series_id,
        )
    });
    if let Some(episode) = episode.as_ref()
        && let Ok(Media::Series(series)) =
            repo.get(&MediaID::Series(episode.series_id))
    {
        title = series.title.to_string();
    }
    if let Some(Ok(rows)) = &rows {
        for row in rows {
            let id = EpisodeID(row.media.0);
            let Ok(Media::Episode(entry)) = repo.get(&MediaID::Episode(id))
            else {
                continue;
            };
            items.push(episode_item(
                &entry,
                watch.as_ref(),
                row.watch == EpisodeWatch::Completed,
            ));
        }
        if items.iter().any(|item| item.key == key) {
            source = QueueSource::Series;
        } else {
            items.clear();
        }
    }
    if matches!(current, MediaID::Episode(_)) && !matches!(rows, Some(Ok(_))) {
        // An episode is never a single film. Its neighbours follow when the
        // series arrives, which changes the catalogue generation.
        source = QueueSource::Series;
        items.extend(
            episode
                .as_ref()
                .map(|episode| episode_item(episode, watch.as_ref(), false)),
        );
    }
    if items.is_empty() {
        items.push(QueueItem {
            key: key.clone(),
            media_id: Some(MediaKey(current.to_uuid())),
            title: title.clone(),
            subtitle: String::new(),
            poster: None,
            duration_ms: None,
            position_ms: 0,
            played: false,
            needs_attention: false,
            available: true,
        });
    }
    let cursor = items.iter().position(|item| item.key == key).unwrap_or(0);
    let facts = QueueFacts {
        source,
        title,
        current_key: Some(key),
        total_entries: items.len() as u32,
        previous: cursor
            .checked_sub(1)
            .and_then(|index| items.get(index))
            .cloned(),
        next: items.get(cursor + 1).cloned(),
        channel_can_next: false,
        up_next: None,
        channel_next_turn: false,
    };
    let player = &mut state.domains.player.state;
    player.queue_offset = queue_window_offset(cursor as u32);
    player.queue = Some(queue_window(
        facts,
        player.queue_offset,
        &items[player.queue_offset as usize..],
    ));
    player.queue_items = items;
    player.queue_catalogue_generation = catalogue_generation;
    patch_progress(state);
}

fn episode_item(
    episode: &EpisodeReference,
    watch: Option<&UserWatchState>,
    played: bool,
) -> QueueItem {
    let id = episode.id.to_uuid();
    QueueItem {
        key: id.to_string(),
        media_id: Some(MediaKey(id)),
        title: episode.details.name.clone(),
        subtitle: format!(
            "S{:02} E{:02}",
            episode.season_number.value(),
            episode.episode_number.value()
        ),
        poster: episode.details.primary_still_iid.map(|iid| iid.to_string()),
        duration_ms: episode
            .file
            .media_file_metadata
            .as_ref()
            .and_then(|metadata| metadata.duration)
            .and_then(ms_from_seconds)
            .filter(|duration| *duration > 0),
        position_ms: watch
            .and_then(|watch| watch.in_progress.get(&id))
            .and_then(|progress| ms_from_seconds(f64::from(progress.position)))
            .unwrap_or(0),
        played,
        needs_attention: false,
        available: true,
    }
}

fn channel_queue(
    state: &State,
    navigate: bool,
) -> Option<(QueueFacts, Vec<QueueItem>, Option<ChannelLineupAction>)> {
    use crate::domains::ui::channels::{
        playback_bridge::personal, remote_playback,
    };
    let session = remote_playback::queue_session(state)?;
    let title = remote_playback::descriptor(state)
        .map(|(_, _, title)| title)
        .unwrap_or_else(|| "Channel".into());
    let current = personal::retained_ticket(state)
        .map(|ticket| ticket.ticket.occurrence_id)
        .or_else(|| match &state.domains.player.state.playback_context {
            ferrex_player_playback::channel_mode::PlaybackContext::Channel(
                ticket,
            ) => Some(ticket.occurrence_id),
            _ => None,
        })
        .map(|key| key.to_string());
    let allow_next = remote_playback::queue_can_next(state);
    let extra = match &session {
        ferrex_core::api::types::channels::ChannelSessionDocument::Personal(
            s,
        ) if allow_next && s.current_turn.is_some() && !s.replaying_item() => {
            Some(ChannelLineupAction::SkipTurn)
        }
        ferrex_core::api::types::channels::ChannelSessionDocument::Finite(
            s,
        ) if allow_next
            && s.has_started
            && s.cursor.checked_add(1) == Some(s.lineup.entries.len())
            && s.lineup.entries.get(s.cursor).is_some_and(|row| {
                Some(&row.occurrence_id.to_string()) == current.as_ref()
            }) =>
        {
            Some(ChannelLineupAction::LastTitle)
        }
        _ => None,
    };
    let (facts, items) =
        document_queue(state, session, title, current, allow_next, navigate)?;
    Some((facts, items, extra))
}

pub(crate) fn channel_document_queue(
    state: &State,
    session: ferrex_core::api::types::channels::ChannelSessionDocument,
    title: String,
    current: Option<String>,
    allow_next: bool,
) -> Option<(QueueFacts, Vec<QueueItem>)> {
    // A followed destination has its own capability and action contract.
    document_queue(state, session, title, current, allow_next, false)
}

fn document_queue(
    state: &State,
    session: ferrex_core::api::types::channels::ChannelSessionDocument,
    title: String,
    current: Option<String>,
    allow_next: bool,
    navigate: bool,
) -> Option<(QueueFacts, Vec<QueueItem>)> {
    use ferrex_core::api::types::channels::{
        ChannelSessionDocument, ChannelSessionStatus, PersonalSessionStatus,
    };
    let mut rows = Vec::new();
    let previous;
    let next;
    let natural_next;
    let next_turn;
    let can_next;
    match session {
        ChannelSessionDocument::Finite(session) => {
            for (index, entry) in session.lineup.entries.iter().enumerate() {
                let mut row = channel_item(
                    state,
                    entry.occurrence_id.to_string(),
                    entry.media_id,
                    entry.title.clone(),
                    entry.duration_ms,
                    entry.resume_position_ms,
                    index < session.cursor,
                    false,
                );
                if entry.locked {
                    if !row.subtitle.is_empty() {
                        row.subtitle.push_str(" · ");
                    }
                    row.subtitle.push_str("Required");
                }
                if Some(&row.key) == current.as_ref() {
                    row.position_ms = session.position_ms;
                    row.duration_ms = session.duration_ms.or(row.duration_ms);
                    row.needs_attention =
                        session.status == ChannelSessionStatus::NeedsAttention;
                }
                rows.push(row);
            }
            previous = session
                .cursor
                .checked_sub(1)
                .filter(|_| {
                    navigate
                        && allow_next
                        && session.status != ChannelSessionStatus::Exhausted
                })
                .and_then(|index| rows.get(index))
                .cloned();
            next = rows.get(session.cursor + 1).cloned();
            natural_next = next.clone();
            next_turn = false;
            can_next = allow_next
                && next.is_some()
                && session.status != ChannelSessionStatus::Exhausted;
        }
        ChannelSessionDocument::Personal(session) => {
            if let Some(turn) = &session.current_turn {
                for (index, entry) in turn.items.iter().enumerate() {
                    let withdrawn = session.item_withdrawn(entry.occurrence_id);
                    let mut row = channel_item(
                        state,
                        entry.occurrence_id.to_string(),
                        entry.media_id,
                        entry.title.clone(),
                        entry.duration_ms,
                        entry.initial_position_ms,
                        index < usize::from(session.item_index),
                        withdrawn,
                    );
                    if !withdrawn && Some(&row.key) == current.as_ref() {
                        row.position_ms = session.position_ms;
                        row.duration_ms =
                            session.duration_ms.or(row.duration_ms);
                        row.needs_attention |= session.status
                            == PersonalSessionStatus::NeedsAttention;
                    }
                    rows.push(row);
                }
            }
            // A replay is one delivery long. Its real successor can belong
            // to another turn, with more history before the next forecast.
            let replay = session.next_item.as_ref().filter(|entry| {
                !rows
                    .iter()
                    .any(|row| row.key == entry.occurrence_id.to_string())
            });
            if let Some(entry) = replay {
                rows.push(channel_item(
                    state,
                    entry.occurrence_id.to_string(),
                    entry.media_id,
                    entry.title.clone(),
                    entry.duration_ms,
                    entry.initial_position_ms,
                    false,
                    session.item_withdrawn(entry.occurrence_id),
                ));
            }
            let next_turn_offset = rows.len();
            if !session.future.stale {
                for turn in &session.future.turns {
                    for (index, entry) in turn.items.iter().enumerate() {
                        let mut row = channel_item(
                            state,
                            format!(
                                "forecast:{}:{index}",
                                turn.preview_turn_key
                            ),
                            entry.media_id,
                            entry.title.clone(),
                            entry.duration_ms,
                            entry.resume_position_ms,
                            false,
                            false,
                        );
                        row.available = false;
                        rows.push(row);
                    }
                }
            }
            // A previous delivery can be in another turn. Its authorized
            // occurrence is the only source of a Previous label or action.
            let neighbor = |entry: &ferrex_core::api::types::channels::CommittedTurnItem| {
                channel_item(state, entry.occurrence_id.to_string(), entry.media_id,
                    entry.title.clone(), entry.duration_ms, 0, false, false)
            };
            previous = session
                .previous_item
                .as_ref()
                .filter(|entry| {
                    navigate
                        && allow_next
                        && !session.item_withdrawn(entry.occurrence_id)
                })
                .map(neighbor);
            natural_next = session
                .next_item
                .as_ref()
                .and_then(|entry| {
                    rows.iter()
                        .find(|row| row.key == entry.occurrence_id.to_string())
                })
                .cloned()
                .or_else(|| {
                    rows.iter()
                        .position(|row| Some(&row.key) == current.as_ref())
                        .and_then(|index| rows.get(index + 1))
                        .cloned()
                });
            next = if navigate {
                natural_next.clone()
            } else if session.replaying_item() {
                None
            } else {
                rows.get(next_turn_offset).cloned()
            };
            next_turn = !navigate;
            can_next = allow_next && (navigate || !session.replaying_item());
        }
    }
    Some((
        QueueFacts {
            source: QueueSource::Channel,
            title,
            current_key: current,
            total_entries: rows.len() as u32,
            previous,
            next,
            channel_can_next: can_next,
            up_next: natural_next,
            channel_next_turn: next_turn,
        },
        rows,
    ))
}

fn channel_item(
    state: &State,
    key: String,
    media: MediaID,
    title: String,
    duration_ms: Option<u64>,
    position_ms: u64,
    played: bool,
    redacted: bool,
) -> QueueItem {
    if redacted {
        // Keep the row in order, without rehydrating revoked metadata from the local catalogue.
        return QueueItem {
            key,
            media_id: None,
            title: "Unavailable programme".into(),
            subtitle: String::new(),
            poster: None,
            duration_ms: None,
            position_ms: 0,
            played: false,
            needs_attention: true,
            available: false,
        };
    }
    let episode = state
        .domains
        .ui
        .state
        .repo_accessor
        .get(&media)
        .ok()
        .and_then(|media| match media {
            Media::Episode(episode) => Some(episode),
            _ => None,
        });
    QueueItem {
        key,
        media_id: Some(MediaKey(media.to_uuid())),
        title,
        subtitle: episode
            .as_ref()
            .map(|episode| {
                format!(
                    "S{:02} E{:02}",
                    episode.season_number.value(),
                    episode.episode_number.value()
                )
            })
            .unwrap_or_default(),
        poster: episode
            .and_then(|episode| episode.details.primary_still_iid)
            .map(|iid| iid.to_string()),
        duration_ms,
        position_ms,
        played,
        needs_attention: false,
        available: true,
    }
}

fn patch_progress(state: &mut State) {
    let follower = activity(state) == Activity::Following;
    let watch = state.domains.media.state.get_watch_state();
    let player = &mut state.domains.player.state;
    if player
        .queue
        .as_ref()
        .is_some_and(|queue| queue.facts.source != QueueSource::Channel)
    {
        if let Some(watch) = watch {
            for item in &mut player.queue_items {
                if let Some(media) = item.media_id {
                    item.played = watch.completed.contains(&media.0);
                    if let Some(progress) = watch.in_progress.get(&media.0) {
                        item.position_ms =
                            ms_from_seconds(f64::from(progress.position))
                                .unwrap_or(0);
                        item.duration_ms =
                            ms_from_seconds(f64::from(progress.duration))
                                .filter(|value| *value > 0)
                                .or(item.duration_ms);
                    } else {
                        item.position_ms = 0;
                    }
                }
            }
        }
    }
    let position = ms_from_seconds(player.last_valid_position).unwrap_or(0);
    let duration = player
        .source_duration
        .or(Some(player.last_valid_duration))
        .and_then(ms_from_seconds)
        .filter(|duration| *duration > 0);
    if let Some(queue) = &mut player.queue {
        *queue = queue_for_role(
            queue_window(
                queue.facts.clone(),
                queue.offset,
                player
                    .queue_items
                    .get(queue.offset as usize..)
                    .unwrap_or_default(),
            ),
            follower,
        );
        for row in &mut queue.entries {
            if row.is_current && row.item.media_id.is_some() {
                row.item.position_ms = duration
                    .map_or(position, |duration| position.min(duration));
                row.item.duration_ms = duration.or(row.item.duration_ms);
                row.progress_bp = row.item.duration_ms.map(|duration| {
                    ((u128::from(row.item.position_ms) * 10_000
                        / u128::from(duration)) as u32)
                        .min(10_000)
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_presentation::queue::{QueueEntryStatus, QueueSource};
    #[tokio::test]
    async fn catalog_profile_queue_uses_the_ticket_after_the_library_arrives() {
        use ferrex_core::api::types::catalog::EpisodeSequence;
        use ferrex_player_playback::contract::PlaybackSource;
        let (mut state, _, _, episodes) =
            crate::domains::ui::views::tenfoot::detail::tests::series_detail_state(
                2, 3, 0, false,
            ).await;
        state.domains.player.state.current_media_id =
            Some(MediaID::Episode(episodes[0]));
        state.domains.player.state.playback_attempt = 1;
        refresh(&mut state);
        let sequence = EpisodeSequence {
            markers: Vec::new(),
            dialogue: None,
            episodes: vec![episodes[5].0, episodes[0].0, episodes[3].0],
            stop_after: vec![episodes[0].0],
        };
        let player = &mut state.domains.player.state;
        assert!(player.queue.is_some());
        let source =
            PlaybackSource::new("http://127.0.0.1:9/fixture".parse().unwrap());
        player.set_playback_source(
            source.clone().with_episode_sequence(Some(sequence.clone())),
        );
        refresh(&mut state);
        let rows = &state.domains.player.state.queue_items;
        assert_eq!(
            rows.iter()
                .map(|row| row.media_id.unwrap().0)
                .collect::<Vec<_>>(),
            sequence.episodes,
        );
        let repo = &state.domains.ui.state.repo_accessor;
        for (forward, expected) in [(true, 3), (false, 5)] {
            assert_eq!(
                ferrex_player_media::selectors::ticket_neighbor(
                    repo,
                    episodes[0],
                    &sequence,
                    forward,
                )
                .unwrap(),
                Some(episodes[expected])
            );
        }
        state.domains.player.state.set_playback_source(source);
        refresh(&mut state);
        assert_eq!(state.domains.player.state.queue_items.len(), 6);
    }

    #[tokio::test]
    async fn current_queue_recovers_after_late_bundle_and_reflects_watch_changes_at_page_boundaries()
     {
        let (mut state,_,_,episodes)=crate::domains::ui::views::tenfoot::detail::tests::series_detail_state(3,257,0,false).await;
        let repo = state.media_repo.write().take().unwrap();
        state.domains.player.state.current_media_id =
            Some(MediaID::Episode(episodes[256]));
        state.domains.player.state.playback_attempt = 1;
        refresh(&mut state);
        // Not even the episode is known yet, which does not make it a film.
        let player = &state.domains.player.state;
        let unknown = player.queue.as_ref().unwrap();
        assert_eq!(unknown.facts.source, QueueSource::Series);
        assert!(!unknown.can_previous && !unknown.can_next);
        assert_eq!(player.series_episodes, SeriesEpisodes::Loading);
        *state.media_repo.write() = Some(repo);
        refresh(&mut state);
        let recovered = state.domains.player.state.queue.as_ref().unwrap();
        assert_eq!(recovered.facts.source, QueueSource::Series);
        assert_eq!(
            recovered
                .entries
                .iter()
                .find(|row| row.is_current)
                .unwrap()
                .item
                .media_id,
            Some(MediaKey(episodes[256].to_uuid()))
        );
        assert_eq!(recovered.offset, 256);
        for cursor in [255usize, 256, 257, 511, 512, 513, 770] {
            state.domains.player.state.current_media_id =
                Some(MediaID::Episode(episodes[cursor]));
            refresh(&mut state);
            let queue = state.domains.player.state.queue.as_ref().unwrap();
            assert_eq!(queue.facts.source, QueueSource::Series);
            assert_eq!(
                queue.entries.iter().filter(|row| row.is_current).count(),
                1
            );
            assert_eq!(
                queue
                    .entries
                    .iter()
                    .find(|row| row.is_current)
                    .unwrap()
                    .item
                    .media_id,
                Some(MediaKey(episodes[cursor].to_uuid()))
            );
            assert_eq!(queue.offset, queue_window_offset(cursor as u32));
            assert_eq!(queue.can_previous, cursor > 0);
            assert_eq!(queue.can_next, cursor < 770);
        }
        state.domains.player.state.current_media_id =
            Some(MediaID::Episode(episodes[256]));
        let next = episodes[257].to_uuid();
        state.domains.media.state.user_watch_state =
            Some(ferrex_core::domain::watch::UserWatchState {
                resume_policy: Default::default(),
                in_progress: Default::default(),
                completed: std::collections::HashSet::from([next]),
            });
        refresh(&mut state);
        assert_eq!(
            state.domains.player.state.queue.as_ref().unwrap().entries[1]
                .status,
            QueueEntryStatus::Played
        );
        let watch =
            state.domains.media.state.user_watch_state.as_mut().unwrap();
        watch.completed.clear();
        watch.in_progress.insert(
            next,
            ferrex_core::domain::watch::InProgressItem {
                ending_file_id: None,
                media_id: next,
                position: 70.0,
                duration: 100.0,
                last_watched: 0,
            },
        );
        refresh(&mut state);
        assert_eq!(
            state.domains.player.state.queue.as_ref().unwrap().entries[1]
                .item
                .position_ms,
            70_000
        );
        state
            .domains
            .media
            .state
            .user_watch_state
            .as_mut()
            .unwrap()
            .in_progress
            .clear();
        refresh(&mut state);
        let entry =
            &state.domains.player.state.queue.as_ref().unwrap().entries[1];
        assert_eq!(entry.status, QueueEntryStatus::Upcoming);
        assert_eq!(entry.item.position_ms, 0);
    }
}
