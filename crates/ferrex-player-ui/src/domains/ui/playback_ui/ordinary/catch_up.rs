//! A desktop detail press follows ordinary playback to one matching,
//! paused decoder. Story consumes the intention when its source resolves.
use super::{Media, MediaID, Scope, Start, State, Uuid};
use crate::domains::{
    media::selectors,
    ui::{playback_ui::PlaybackMessage, types::ViewState},
};
use ferrex_player_api::catalog::story::StoryConnection;
use ferrex_presentation::{
    navigation::VisitId,
    play_intent::{self, EpisodeWatch, StartChoice},
};

#[cfg(test)]
mod tests;

#[derive(Clone)]
pub struct CatchUp {
    media: MediaID,
    file: Uuid,
    position_ms: u64,
    visit: VisitId,
    attempt: u64,
    scope: Scope,
    connection: StoryConnection,
}

impl std::fmt::Debug for CatchUp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatchUp").finish_non_exhaustive()
    }
}

pub(super) fn local(state: &State) -> bool {
    crate::remote::standalone_output(state) && ordinary_output(state)
}

pub(super) fn ordinary_output(state: &State) -> bool {
    !state.domains.player.state.companion_start_pending()
        && super::channels::playback_bridge::personal::retained_ticket(state)
            .is_none()
}

/// A single local match is enough to offer the action. Avoid loading and
/// sorting every episode of a long series to draw the button. The server
/// still checks access, editions, coverage and spoiler consent at playback.
fn has_earlier_episode(
    state: &State,
    episode: &ferrex_core::player_prelude::EpisodeReference,
    watch: &ferrex_core::player_prelude::UserWatchState,
    explicit: bool,
) -> bool {
    use super::super::start::progress_fact;
    let policy = ferrex_player_media::selectors::resume_policy(Some(watch));
    let here = (
        episode.season_number.value(),
        episode.episode_number.value(),
    );
    if here.0 == 0 || here.1 == 0 || here == (1, 1) {
        return false;
    }
    let repo = &state.domains.ui.state.repo_accessor;
    let Ok(seasons) = repo.get_series_seasons(&episode.series_id) else {
        return false;
    };
    for season in seasons {
        if season.library_id != episode.library_id
            || season.series_id != episode.series_id
            || !(1..=here.0).contains(&season.season_number.value())
        {
            continue;
        }
        let Ok(items) = repo.get_season_episodes(&season.id) else {
            continue;
        };
        if items.iter().any(|prior| {
            let id = MediaID::Episode(prior.id);
            let number =
                (prior.season_number.value(), prior.episode_number.value());
            prior.series_id == episode.series_id
                && prior.season_id == season.id
                && prior.library_id == episode.library_id
                && prior.file.library_id == episode.library_id
                && prior.file.media_id == id
                && !prior.file.id.is_nil()
                && prior.file.id != episode.file.id
                && number.0 > 0
                && number.1 > 0
                && number < here
                && (explicit
                    || play_intent::episode_watch(
                        &progress_fact(Some(watch), id, Some(prior.file.id)),
                        &policy,
                    ) != EpisodeWatch::Unwatched)
        }) {
            return true;
        }
    }
    false
}

// A viewer can deliberately pick a later episode on a new account.
// Never infer familiarity from an automatic series target. The server
// still requires confirmation to include unwatched earlier episodes.
fn target(state: &State, media: MediaID, position_ms: u64) -> Option<Uuid> {
    use super::super::start::progress_fact;
    let watch = state.domains.media.state.user_watch_state.as_ref()?;
    let policy = ferrex_player_media::selectors::resume_policy(Some(watch));
    let progress = progress_fact(
        Some(watch),
        media,
        super::super::start::file_id(state, media),
    );
    match play_intent::start_choice(&progress, &policy) {
        StartChoice::Resume { position_ms: at } if at == position_ms => {}
        StartChoice::Beginning
            if position_ms == 0
                && play_intent::episode_watch(&progress, &policy)
                    == EpisodeWatch::Unwatched => {}
        _ => return None,
    }

    let ui = &state.domains.ui.state;
    let file = match (ui.repo_accessor.get(&media).ok()?, &ui.view) {
        (Media::Movie(movie), ViewState::MovieDetail { movie_id })
            if movie.id == *movie_id
                && movie.file.library_id == movie.library_id
                && position_ms > 0 =>
        {
            movie.file
        }
        (Media::Episode(episode), view) => {
            match view {
                ViewState::EpisodeDetail { episode_id }
                    if episode.id == *episode_id => {}
                ViewState::SeriesDetail { series_id }
                    if episode.series_id == *series_id => {}
                _ => return None,
            }
            if episode.file.library_id != episode.library_id
                || (position_ms == 0
                    && !has_earlier_episode(
                        state,
                        &episode,
                        watch,
                        matches!(view, ViewState::EpisodeDetail { .. }),
                    ))
            {
                return None;
            }
            episode.file
        }
        _ => return None,
    };
    (file.media_id == media && !file.id.is_nil()).then_some(file.id)
}

impl CatchUp {
    pub(crate) fn offer(
        state: &State,
        media: MediaID,
        position_ms: u64,
    ) -> Option<Result<Box<Self>, &'static str>> {
        if !state.companion_api.story_supported() {
            return None;
        }
        let file = target(state, media, position_ms)?;
        if !state.connection.network_actions() {
            return Some(Err("Reconnect to use Story."));
        }
        if !local(state) {
            return Some(Err("Use Story during solo playback on this device."));
        }
        let scope = Scope::capture(state)?;
        let Ok(connection) = state
            .companion_api
            .story_connection(scope.content.account_id)
        else {
            return Some(Err("Reconnect to refresh your access to Story."));
        };
        Some(Ok(Box::new(Self {
            media,
            file,
            position_ms,
            visit: state.domains.ui.state.navigation.view().top.visit,
            attempt: state.domains.player.state.playback_attempt,
            scope,
            connection,
        })))
    }

    fn current(&self, state: &State) -> bool {
        state.is_authenticated
            && state.connection.network_actions()
            && state.content_access.is_some()
            && !state.domains.ui.state.connections.active()
            && self.scope.is_current(state)
            && self.connection.current()
            && local(state)
    }

    fn seconds(&self) -> f32 {
        play_intent::seconds_from_ms(self.position_ms) as f32
    }

    pub(super) fn accepts(&self, state: &State, start: &Start) -> bool {
        self.current(state)
            && start.start_paused
            && !start.replay
            && start.media.media_id == self.media
            && start.media.id == self.file
            && start.position == Some(self.seconds())
    }

    /// A confirmed switch can retire the earlier local decoder. Rebind
    /// only that attempt, then repeat every visit, file and access check.
    pub(crate) fn after_local_stop(
        &mut self,
        state: &State,
        previous: u64,
    ) -> bool {
        if self.attempt != previous || !state.domains.player.state.idle() {
            return false;
        }
        self.attempt = state.domains.player.state.playback_attempt;
        self.activation(state).is_some()
    }

    pub(crate) fn activation(&self, state: &State) -> Option<PlaybackMessage> {
        let ui = &state.domains.ui.state;
        if !self.current(state)
            || self.attempt != state.domains.player.state.playback_attempt
            || self.visit != ui.navigation.view().top.visit
            || target(state, self.media, self.position_ms) != Some(self.file)
        {
            return None;
        }
        if let ViewState::SeriesDetail { series_id } = ui.view
            && selectors::select_next_episode_for_series(state, series_id)
                .map(MediaID::Episode)
                != Some(self.media)
        {
            return None;
        }
        Some(PlaybackMessage::PlayMediaWithIdAt(
            self.media,
            self.seconds(),
        ))
    }

    fn attached(&self, state: &State) -> bool {
        let player = &state.domains.player.state;
        self.current(state)
            && self.attempt == player.playback_attempt
            && player.current_media_id == Some(self.media)
            && player
                .current_media
                .as_ref()
                .is_some_and(|m| m.id == self.file && m.media_id == self.media)
            && matches!(
                state.domains.ui.state.view,
                ViewState::LoadingVideo { .. } | ViewState::Player
            )
    }
}

pub(super) fn installed(state: &mut State, request: Option<Box<CatchUp>>) {
    state.ordinary_playback.catch_up = request.and_then(|mut request| {
        request.attempt = state.domains.player.state.playback_attempt;
        request.attached(state).then_some(request)
    });
}

pub(super) fn synchronize(state: &mut State) {
    // A network or output transition during admission cancels the local
    // intention permanently. Let an issued ordinary request settle normally.
    if state.ordinary_playback.begin.as_ref().is_some_and(|begin| {
        begin.deliver
            && begin
                .start
                .catch_up
                .as_ref()
                .is_some_and(|request| !request.current(state))
    }) && let Some(begin) = &mut state.ordinary_playback.begin
    {
        begin.deliver = false;
    }
    if state
        .ordinary_playback
        .catch_up
        .as_ref()
        .is_some_and(|request| !request.attached(state))
    {
        state.ordinary_playback.catch_up = None;
    }
}

/// Take on the first source response, success or failure. No replay
/// request may use this offset as evidence of a watched interval.
pub(crate) fn take_catch_up(state: &mut State) -> Option<u64> {
    let request = state.ordinary_playback.catch_up.take()?;
    request.attached(state).then_some(request.position_ms)
}
