//! Reuse the active viewing ticket's sequence, including its boundaries.
//! A season is finite. A suggestion for its successor is never autoplay.
use super::*;
use ferrex_core::player_prelude::EpisodeID;
use ferrex_model::Media;

fn resolve(state: &State, id: MediaID) -> Option<(PlayTarget, String)> {
    let repo = &state.domains.ui.state.repo_accessor;
    let (library, file, title) = match repo.get(&id).ok()? {
        Media::Movie(movie) => {
            (movie.library_id, movie.file, movie.title.to_string())
        }
        Media::Episode(episode) => {
            let title = format!(
                "S{:02} E{:02}  {}",
                episode.season_number.value(),
                episode.episode_number.value(),
                episode.details.name
            );
            (episode.library_id, episode.file, title)
        }
        _ => return None,
    };
    if file.library_id != library
        || file.media_id != id
        || file.id.is_nil()
        || !state
            .content_access
            .as_ref()?
            .permitted_library_ids
            .contains(&library)
    {
        return None;
    }
    let mut target = PlayTarget::video(library, id)?;
    target.version = Some(file.id);
    Some((target, title))
}

pub(crate) fn video(
    state: &State,
    id: MediaID,
) -> Option<(PlayTarget, String)> {
    resolve(state, id)
}

pub(super) fn bookmark(state: &State, target: PlayTarget) -> Option<u64> {
    use super::super::start::{progress_fact, resume_policy};
    use ferrex_presentation::play_intent::{StartChoice, start_choice};
    let progress = progress_fact(
        state.domains.media.state.user_watch_state.as_ref(),
        target.video_id()?,
        target.version,
    );
    match start_choice(&progress, &resume_policy(state)) {
        StartChoice::Resume { position_ms } if position_ms > 0 => {
            Some(position_ms)
        }
        _ => None,
    }
}

pub(super) fn selection(
    state: &State,
    id: MediaID,
    autoplay: bool,
) -> Option<Selection> {
    use crate::domains::{media::selectors, player::update::episode_sequence};
    let repo = &state.domains.ui.state.repo_accessor;
    if let MediaID::Series(series) = id {
        let episode = selectors::select_next_episode_for_series(state, series)?;
        return selection(state, MediaID::Episode(episode), autoplay);
    }
    if let MediaID::Season(season) = id {
        let mut episodes = repo.get_season_episodes(&season).ok()?;
        episodes.retain(|episode| episode.season_id == season);
        episodes.sort_by_key(|episode| {
            (episode.episode_number.value(), episode.id.0)
        });
        return selection(state, MediaID::Episode(episodes.first()?.id), true);
    }
    let (first, name) = resolve(state, id)?;
    let mut result = Selection::single(first, name);
    let MediaID::Episode(current) = id else {
        return Some(result);
    };
    if !autoplay {
        return Some(result);
    }
    let Media::Episode(episode) = repo.get(&id).ok()? else {
        return None;
    };
    if crate::domains::library::series::status(state, episode.series_id)
        != crate::domains::library::series::SeriesStatus::Loaded
    {
        return Some(result);
    }
    let watch = state.domains.media.state.get_watch_state();
    let ticket = (state.domains.player.state.current_media_id == Some(id))
        .then(|| episode_sequence(state))
        .flatten();
    let rows = if let Some(order) = ticket {
        ferrex_player_media::selectors::ticket_episode_rows(
            repo,
            watch.as_ref(),
            episode.series_id,
            order,
        )
    } else {
        selectors::series_episode_rows_with_repo(
            repo,
            watch.as_ref(),
            episode.series_id,
        )
    };
    let mut block = PlayBlock {
        id: Uuid::new_v4(),
        parent: ItemRef::from_video(
            episode.library_id,
            MediaID::Season(episode.season_id),
        ),
        kind: PlayBlockKind::Season,
        following: None,
        stop: None,
    };
    let mut previous = current;
    let mut found = false;
    let Ok(rows) = rows else { return Some(result) };
    for row in rows {
        let next = EpisodeID(row.media.0);
        if !found {
            found = next == current;
            continue;
        }
        if ticket.is_some_and(|t| t.stop_after.contains(&previous.0)) {
            block.stop = Some(
                ferrex_core::api::types::catalog::EpisodeBoundary::NumberingGap,
            );
            break;
        }
        let media = MediaID::Episode(next);
        let Ok(Media::Episode(candidate)) = repo.get(&media) else {
            break;
        };
        if candidate.library_id != episode.library_id
            || candidate.series_id != episode.series_id
        {
            break;
        }
        if candidate.season_id == episode.season_id
            && ticket.is_none()
            && candidate.season_number.value() > 0
            && let Ok(Media::Episode(last)) =
                repo.get(&MediaID::Episode(previous))
            && (candidate.file.id == last.file.id
                || candidate.episode_number.value()
                    > last.episode_number.value().saturating_add(1))
        {
            block.stop = Some(
                ferrex_core::api::types::catalog::EpisodeBoundary::NumberingGap,
            );
            break;
        }
        if candidate.season_id != episode.season_id {
            block.following = Some(ItemRef::from_video(
                candidate.library_id,
                MediaID::Season(candidate.season_id),
            ));
            break;
        }
        let Some((target, caption)) = resolve(state, media) else {
            block.stop = Some(
                ferrex_core::api::types::catalog::EpisodeBoundary::Unavailable,
            );
            break;
        };
        result
            .entries
            .push(play_order::entry(target, EntryStart::Beginning));
        result.titles.push(caption);
        previous = next;
    }
    if !found {
        return Some(result);
    }
    for entry in &mut result.entries {
        entry.block = Some(block.id);
    }
    result.blocks.push(block);
    Some(result)
}

/// A normal Play request can come from a remote search result or a
/// series whose episode page hasn't been visited on this device.
pub(super) fn check_direct(
    state: &State,
    request: &PlaybackMessage,
) -> Option<impl Future<Output = Result<(), Failure>> + Send + use<>> {
    let activated;
    let message = if let PlaybackMessage::CatchUp(catch_up) = request {
        activated = catch_up.activation(state)?;
        &activated
    } else {
        request
    };
    let mut lookup = None;
    let media;
    match message {
        PlaybackMessage::PlayMediaWithId(id)
        | PlaybackMessage::PlayMediaWithIdAt(id, _)
        | PlaybackMessage::PlayMediaWithOptions { id, .. }
        | PlaybackMessage::PlayMediaWithIdFromStart(id) => media = Some(*id),
        PlaybackMessage::PlaySeriesNextEpisode(series) => {
            let tmdb = match state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&MediaID::Series(*series))
            {
                Ok(Media::Series(meta)) => Some(meta.tmdb_id),
                _ => None,
            };
            let episode=crate::domains::media::selectors::select_next_episode_for_series(state,*series);
            media = episode.map(MediaID::Episode);
            if let (Some(api), Some(tmdb)) =
                (state.domains.media.state.api_service.clone(), tmdb)
            {
                lookup = Some((api, series.0, tmdb));
            }
        }
        _ => return None,
    }
    let fallback = media
        .and_then(|id| check_file(state, id, video(state, id).map(|v| v.0)));
    Some(async move {
        if let Some((api, series, tmdb)) = lookup {
            let rows = if tmdb == 0 {
                api.get_next_for_series_id(series).await
            } else {
                api.get_series_next_episode(tmdb).await
            };
            if rows.is_ok_and(|row| {
                row.is_some_and(|r| r.playable_media_id.is_some())
            }) {
                return Ok(());
            }
        }
        fallback.ok_or(Failure::Unavailable)?.await
    })
}

/// The selected file can belong to a library this client has never
/// browsed. Check the current server projection before giving up the
/// previous decoder. The ordinary opener hydrates again under its own
/// attempt and checks the same identity before any viewing receipt.
pub(super) fn check(
    state: &State,
    target: PlayTarget,
) -> Option<impl Future<Output = Result<(), Failure>> + Send + use<>> {
    check_file(state, target.video_id()?, Some(target))
}

fn check_file(
    state: &State,
    id: MediaID,
    expected: Option<PlayTarget>,
) -> Option<impl Future<Output = Result<(), Failure>> + Send + use<>> {
    use ferrex_player_api::media_references::ReferenceHydrationRequest;
    let request = ReferenceHydrationRequest {
        request_id: Uuid::new_v4(),
        authority: state.content_access.clone()?,
        media_ids: vec![id],
    };
    let read = state.api_service.hydrate_media_references(request.clone());
    Some(async move {
        let reply =
            tokio::time::timeout(std::time::Duration::from_secs(15), read)
                .await
                .map_err(|_| Failure::Retry)?
                .map_err(|_| Failure::Disconnected)?;
        request
            .validate_response(&reply)
            .map_err(|_| Failure::Unavailable)?;
        let (item, library) = reply
            .items
            .into_iter()
            .find(|r| r.media_id == id)
            .and_then(|r| r.media.zip(r.library_id))
            .ok_or(Failure::Unavailable)?;
        if !request.authority.permitted_library_ids.contains(&library)
            || expected
                .is_some_and(|target| target.reference.library != library)
        {
            return Err(Failure::Unavailable);
        }
        let file = match item {
            Media::Movie(movie) => movie.file,
            Media::Episode(episode) => episode.file,
            _ => return Err(Failure::Unavailable),
        };
        if file.id.is_nil()
            || file.media_id != id
            || file.library_id != library
            || expected
                .and_then(|target| target.version)
                .is_some_and(|file_id| file_id != file.id)
        {
            return Err(Failure::Unavailable);
        }
        Ok(())
    })
}

pub(super) fn launch(state: &State, start: Start) -> Option<PlaybackMessage> {
    let entry = start.entry;
    let media = entry.target.video_id()?;
    if !state
        .content_access
        .as_ref()?
        .permitted_library_ids
        .contains(&entry.target.reference.library)
    {
        return None;
    }
    // Collection reads may contain an authorized but not-yet-hydrated
    // title. Let normal play intent resolve those. Never substitute a
    // different file for an explicitly selected version.
    if let Some((live, _)) = resolve(state, media) {
        if live.reference != entry.target.reference
            || (entry.target.version.is_some()
                && entry.target.version != live.version)
        {
            return None;
        }
    } else if state.domains.ui.state.repo_accessor.get(&media).is_ok() {
        return None;
    }
    Some(if start.cursor.position_ms > 0 {
        PlaybackMessage::PlayMediaWithIdAt(
            media,
            start.cursor.position_ms as f32 / 1000.,
        )
    } else {
        PlaybackMessage::PlayMediaWithIdFromStart(media)
    })
}
