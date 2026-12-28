//! The trailers that lie beside a film or a series. Its page asks for them
//! each time it is opened. A trailer has no page and no history of its own:
//! it plays from its beginning, and nobody's progress is reported for it.
use super::{PlaybackMessage, intent, ordinary};
use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::{
        player::{messages::PlayerMessage, update::update_player},
        ui::{
            channels::{
                authoring::personal::guide_clock, playback_bridge::personal,
            },
            feedback_ui::ToastNotification,
            messages::UiMessage,
            shell_ui::tenfoot::current_detail_context,
            types::ViewState,
        },
    },
    state::State,
};
use ferrex_core::{
    api::types::trailers::Trailer,
    player_prelude::{Media, MediaID, MovieLike, SeriesLike},
};
use ferrex_presentation::{
    navigation::CallerToken,
    play_intent::{LaunchGate, launch_gate},
};
use iced::Task;
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

#[cfg(test)]
pub(crate) mod tests;

#[derive(Clone)]
pub enum Message {
    /// The answer to one opening of a page.
    Loaded {
        caller: CallerToken,
        files: Vec<Trailer>,
    },
    /// Play this file from its beginning.
    Play(Uuid),
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Loaded { files, .. } => write!(f, "Loaded({})", files.len()),
            Self::Play(file) => write!(f, "Play({file})"),
        }
    }
}

/// What is known about the page that was opened last.
#[derive(Debug, Default)]
pub(crate) struct Trailers(Option<Page>);

#[derive(Debug)]
struct Page {
    /// Its opening, which a new sign-in makes another.
    caller: CallerToken,
    media: MediaID,
    files: Vec<Trailer>,
}

/// The film or the series whose page is shown.
fn shown(state: &State) -> Option<MediaID> {
    match state.domains.ui.state.view {
        ViewState::MovieDetail { movie_id, .. } => {
            Some(MediaID::Movie(movie_id))
        }
        ViewState::SeriesDetail { series_id, .. } => {
            Some(MediaID::Series(series_id))
        }
        _ => None,
    }
}

/// Ask for the trailers of a page that was just opened. This runs after every
/// message, so it first looks at what costs nothing.
pub(crate) fn reconcile(state: &mut State) -> Task<DomainMessage> {
    let Some(media) = shown(state) else {
        return Task::none();
    };
    let ui = &state.domains.ui.state;
    let caller = ui.navigation.caller();
    let known = ui.trailers.0.as_ref();
    if known.is_some_and(|page| page.caller == caller && page.media == media)
        || !state.connection.network_actions()
        || current_detail_context(state) != Some(media)
    {
        return Task::none();
    }
    // The same title opened again keeps its button until the new answer.
    let known = &mut state.domains.ui.state.trailers.0;
    let files = known
        .take()
        .filter(|page| page.media == media && page.caller.epoch == caller.epoch)
        .map(|page| page.files)
        .unwrap_or_default();
    *known = Some(Page {
        caller,
        media,
        files,
    });
    let api = Arc::clone(&state.api_service);
    Task::future(async move {
        // An older server knows no trailers, and says so with an error.
        let files = api.trailers(*media.as_uuid()).await.unwrap_or_default();
        let message = Message::Loaded { caller, files };
        DomainMessage::Ui(PlaybackMessage::Trailers(message).into())
    })
}

/// What the page of `media` offers to play. A watch party plays titles
/// together, and a trailer is none.
pub(crate) fn offered(state: &State, media: MediaID) -> &[Trailer] {
    match &state.domains.ui.state.trailers.0 {
        Some(page)
            if page.media == media && !crate::remote::party::active(state) =>
        {
            &page.files
        }
        _ => &[],
    }
}

/// Why none can start now. Play beside them says the same.
pub(crate) fn blocked(state: &State) -> Option<String> {
    match launch_gate(&intent::readiness(state)) {
        LaunchGate::Blocked { copy, .. } => Some(copy.en),
        LaunchGate::Open => None,
    }
}

/// What a page calls them.
pub(crate) fn name(files: &[Trailer]) -> &'static str {
    match files {
        [_] => "Trailer",
        _ => "Trailers",
    }
}

pub(crate) fn press(trailer: &Trailer) -> UiMessage {
    PlaybackMessage::Trailers(Message::Play(trailer.id)).into()
}

/// One of several, as a menu lists it: `Trailer 2 · 2:31`.
pub(crate) fn line(trailer: &Trailer) -> String {
    match trailer.seconds {
        Some(seconds) => format!(
            "{} · {}",
            trailer.name,
            guide_clock(u64::from(seconds) * 1000)
        ),
        None => trailer.name.clone(),
    }
}

/// What the player's top line says: `Dune (2021) · Trailer`.
fn words(state: &State, media: MediaID, trailer: &Trailer) -> String {
    let repo = &state.domains.ui.state.repo_accessor;
    let (title, year) = match repo.get(&media) {
        Ok(Media::Movie(movie)) => (
            movie.title().to_owned(),
            movie.release_year().map(str::to_owned),
        ),
        Ok(Media::Series(series)) => (
            series.title().to_owned(),
            series.year().map(|year| year.to_string()),
        ),
        _ => return trailer.name.clone(),
    };
    match year {
        Some(year) => format!("{title} ({year}) · {}", trailer.name),
        None => format!("{title} · {}", trailer.name),
    }
}

pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> DomainUpdateResult {
    match message {
        Message::Loaded { caller, files } => {
            let known = state.domains.ui.state.trailers.0.as_mut();
            if let Some(page) = known.filter(|page| page.caller == caller) {
                page.files = files;
            }
            DomainUpdateResult::task(Task::none())
        }
        Message::Play(file) => play(state, file),
    }
}

fn play(state: &mut State, file: Uuid) -> DomainUpdateResult {
    let none = || DomainUpdateResult::task(Task::none());
    let Some(message) = shown(state).and_then(|media| {
        let trailer = offered(state, media).iter().find(|t| t.id == file)?;
        Some(PlayerMessage::PlayTrailer {
            file,
            words: words(state, media, trailer),
            length: trailer
                .seconds
                .map(|seconds| Duration::from_secs(seconds.into())),
        })
    }) else {
        return none();
    };
    // A channel that waits for its next turn is not this page's to end.
    let busy = !state.domains.player.state.idle()
        || personal::retained_ticket(state).is_some();
    let busy = busy.then(|| "End playback on this device first.".into());
    if let Some(reason) = blocked(state).or(busy) {
        state
            .domains
            .ui
            .state
            .toast_manager
            .push(ToastNotification::warning(reason), Duration::from_secs(6));
        return none();
    }
    // It takes the place of a film that was about to start.
    ordinary::cancel_pending(state);
    let retired = crate::remote::local_start(state);
    let mut result = update_player(state, message);
    result.task = Task::batch([retired, result.task]);
    result
}
