//! Which source plays the title whose page is open. The server has the words,
//! so that every app says the same. The page asks for them each time it is
//! opened, and once more after somebody wanted to watch: a source that is away
//! is often found out that way.
use super::{PlaybackMessage, asked::Asked};
use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::ui::types::ViewState,
    state::State,
};
use ferrex_core::{api::types::plays_from::PlaysFrom, player_prelude::MediaID};
use ferrex_presentation::navigation::CallerToken;
use iced::Task;
use std::sync::Arc;

#[cfg(test)]
pub(crate) mod tests;

/// The answer to one opening of a page.
#[derive(Debug, Clone)]
pub struct Answer {
    caller: CallerToken,
    from: PlaysFrom,
}

pub(crate) type Source = Asked<PlaysFrom>;

pub(crate) fn reconcile(state: &mut State) -> Task<DomainMessage> {
    let media = match state.domains.ui.state.view {
        ViewState::MovieDetail { movie_id } => MediaID::Movie(movie_id),
        ViewState::SeriesDetail { series_id } => MediaID::Series(series_id),
        ViewState::EpisodeDetail { episode_id } => MediaID::Episode(episode_id),
        ViewState::Player
        | ViewState::LoadingVideo { .. }
        | ViewState::VideoError { .. } => {
            state.domains.ui.state.plays_from.outdate();
            return Task::none();
        }
        _ => return Task::none(),
    };
    let known = &state.domains.ui.state.plays_from;
    let Some(caller) = known.due(state, media) else {
        return Task::none();
    };
    state.domains.ui.state.plays_from.begin(caller, media);
    let api = Arc::clone(&state.api_service);
    Task::future(async move {
        // An older server does not know, and says so with an error.
        let from = api.plays_from(*media.as_uuid()).await.unwrap_or_default();
        let answer = Answer { caller, from };
        DomainMessage::Ui(PlaybackMessage::PlaysFrom(answer).into())
    })
}

pub(crate) fn update(state: &mut State, answer: Answer) -> DomainUpdateResult {
    let Answer { caller, from } = answer;
    state.domains.ui.state.plays_from.take(caller, from);
    DomainUpdateResult::task(Task::none())
}

/// The words on the page of `media`, and whether nothing comes from there.
/// What this server plays from its own files has none.
pub(crate) fn words(state: &State, media: MediaID) -> Option<(&str, bool)> {
    let from = state.domains.ui.state.plays_from.about(media)?;
    Some((from.words.as_deref()?, from.is_away))
}
