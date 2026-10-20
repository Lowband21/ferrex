use ferrex_core::player_prelude::MediaOps;
use iced::{Task, window};

use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::{
        search::types::{SearchMode, SearchPresentation},
        ui::windows::WindowKind,
    },
    state::State,
};
pub(crate) mod viewport;

#[derive(Debug)]
pub(crate) struct SearchDetailReturn {
    media: crate::infra::api_types::Media,
    generation: u64,
    authority: crate::common::messages::ContentTaskAuthority,
    origin: super::collection_save::OriginContext,
}

#[derive(Debug)]
pub(crate) struct DetailRequest {
    id: uuid::Uuid,
    media: ferrex_model::MediaID,
    input_generation: u64,
    authority: crate::common::messages::ContentTaskAuthority,
}

/// Retire a visible loading state even when the outer content-authority fence
/// drops its callback. The request itself may finish, but cannot navigate later.
pub(crate) fn reconcile_detail_request(state: &mut State) {
    if state
        .domains
        .ui
        .state
        .search_sessions
        .detail_request
        .as_ref()
        .is_some_and(|request| {
            !request.authority.is_current(state)
                || request.input_generation != state.focus.input_generation()
                || !state.domains.search.state.presentation.is_open()
        })
    {
        state.domains.ui.state.search_sessions.detail_request = None;
    }
}

/// Search cards are authorized server responses, but need not be in a loaded
/// library batch. Seed only the selected card into the existing transient
/// repository overlay so detail and canonical Save share the same identity.
pub(crate) fn prepare_result(state: &mut State, index: usize) -> bool {
    use crate::infra::api_types::Media;
    let Some(result) = state.domains.search.state.results.get(index) else {
        return false;
    };
    let Some(media) = result.media_ref.clone() else {
        return false;
    };
    let library = match &media {
        Media::Movie(m) => m.library_id,
        Media::Series(m) => m.library_id,
        Media::Season(m) => m.library_id,
        Media::Episode(m) => m.library_id,
    };
    let authority =
        crate::common::messages::ContentTaskAuthority::capture(state);
    let permitted = authority.as_ref().is_some_and(|a| {
        a.is_current(state)
            && a.snapshot.as_ref().is_some_and(|s| {
                s.account_id == a.account_id
                    && s.permitted_library_ids.contains(&library)
            })
    });
    if !permitted || result.library_id.is_some_and(|id| id != library) {
        state.domains.search.state.error =
            Some("Reconnect to verify access to this title.".into());
        return false;
    }
    use ferrex_core::player_prelude::MediaOps;
    let accessor = &state.domains.library.state.repo_accessor;
    if accessor.get(&media.media_id()).is_err()
        && let Err(error) = accessor.upsert(media, &library)
    {
        log::warn!("Could not prepare selected search card: {error}");
        state.domains.search.state.error =
            Some("This title could not be opened. Try searching again.".into());
        return false;
    }
    true
}

pub fn inspect_result(
    state: &mut State,
    media: crate::infra::api_types::Media,
) -> DomainUpdateResult {
    if !state.domains.search.state.presentation.is_open() {
        return DomainUpdateResult::task(Task::none());
    }
    // Accept only a currently returned, hydrated identity. A missing card is
    // visible in the results but does not manufacture a detail/navigation grant.
    let Some(index) = state
        .domains
        .search
        .state
        .results
        .iter()
        .position(|r| r.media_ref.as_ref() == Some(&media))
    else {
        return DomainUpdateResult::task(Task::none());
    };
    if !prepare_result(state, index) {
        return DomainUpdateResult::task(Task::none());
    }
    let Some(authority) =
        crate::common::messages::ContentTaskAuthority::capture(state)
    else {
        return DomainUpdateResult::task(Task::none());
    };
    if let Some((library, series)) = series_parent(&media)
        && !state
            .domains
            .library
            .state
            .repo_accessor
            .is_series_backed_by_bundle(&series)
            .unwrap_or(false)
    {
        if state
            .domains
            .ui
            .state
            .search_sessions
            .detail_request
            .as_ref()
            .is_some_and(|pending| {
                pending.media == media.media_id()
                    && pending.input_generation
                        == state.focus.input_generation()
                    && pending.authority.is_current(state)
            })
        {
            return DomainUpdateResult::task(Task::none());
        }
        let request = uuid::Uuid::new_v4();
        let session = state.domains.ui.state.search_sessions.active;
        let generation = state.domains.search.state.generation;
        state.domains.ui.state.search_sessions.detail_request =
            Some(DetailRequest {
                id: request,
                media: media.media_id(),
                input_generation: state.focus.input_generation(),
                authority: authority.clone(),
            });
        state.domains.search.state.error = None;
        let api = state.api_service.clone();
        return DomainUpdateResult::task(Task::perform(
            async move {
                api.fetch_series_bundle(library, series)
                    .await
                    .map_err(|error| error.to_string())
            },
            move |result| DomainMessage::ContentScoped {
                authority: authority.clone(),
                message: Box::new(DomainMessage::Ui(
                    super::messages::UiMessage::SearchSession(
                        super::search_sessions::Message::DetailLoaded {
                            request,
                            session,
                            generation,
                            media: media.clone(),
                            result,
                        },
                    ),
                )),
            },
        ));
    }
    state.domains.ui.state.search_sessions.detail_request = None;
    state.domains.search.state.selected_index = Some(index);
    state.domains.search.state.escape_pending = true;
    let Some(origin) = super::collection_save::capture_origin(state, None)
    else {
        return DomainUpdateResult::task(Task::none());
    };
    state.domains.ui.state.search_detail_return = Some(SearchDetailReturn {
        media: media.clone(),
        generation: state.domains.search.state.generation,
        authority: authority.clone(),
        origin,
    });
    // Retain a detached window and its geometry while detail owns the main
    // window. Back reveals the same native surface, with its original caller.
    let retained = super::search_sessions::remember(state);
    let suspended = suspend_for_child(state);
    DomainUpdateResult::task(Task::batch([
        retained,
        suspended.chain(Task::done(DomainMessage::ContentScoped {
            authority,
            message: Box::new(DomainMessage::Event(
                crate::common::messages::CrossDomainEvent::NavigateToMedia(
                    media,
                ),
            )),
        })),
    ]))
}

fn series_parent(
    media: &crate::infra::api_types::Media,
) -> Option<(ferrex_model::LibraryId, ferrex_model::SeriesID)> {
    use crate::infra::api_types::Media;
    match media {
        Media::Series(series) => Some((series.library_id, series.id)),
        Media::Season(season) => Some((season.library_id, season.series_id)),
        Media::Episode(episode) => {
            Some((episode.library_id, episode.series_id))
        }
        Media::Movie(_) => None,
    }
}

/// Only the still-open selected result can install its bounded canonical series
/// hierarchy and navigate. Closing, editing, or starting another session revokes
/// the request; ContentScoped independently fences account/policy changes.
pub(crate) fn detail_loaded(
    state: &mut State,
    request: uuid::Uuid,
    session: uuid::Uuid,
    generation: u64,
    media: crate::infra::api_types::Media,
    result: Result<rkyv::util::AlignedVec, String>,
) -> DomainUpdateResult {
    let sessions = &mut state.domains.ui.state.search_sessions;
    if sessions.detail_request.as_ref().map(|pending| pending.id)
        != Some(request)
    {
        return DomainUpdateResult::task(Task::none());
    }
    let pending = sessions.detail_request.take().unwrap();
    if sessions.active != session
        || state.domains.search.state.generation != generation
        || pending.media != media.media_id()
        || pending.input_generation != state.focus.input_generation()
        || !pending.authority.is_current(state)
        || !state.domains.search.state.presentation.is_open()
        || !state
            .domains
            .search
            .state
            .results
            .iter()
            .any(|r| r.media_ref.as_ref() == Some(&media))
    {
        return DomainUpdateResult::task(Task::none());
    }
    let Some((library, series)) = series_parent(&media) else {
        return DomainUpdateResult::task(Task::none());
    };
    if !pending.authority.snapshot.as_ref().is_some_and(|snapshot| {
        snapshot.permitted_library_ids.contains(&library)
    }) {
        return DomainUpdateResult::task(Task::none());
    }
    let installed = result.and_then(|bytes| {
        state
            .domains
            .library
            .state
            .repo_accessor
            .install_series_bundle(library, series, bytes)
            .map_err(|error| error.to_string())
    });
    match installed {
        Ok(outcome) => {
            state
                .domains
                .ui
                .state
                .series_yoke_cache
                .remove(&outcome.series_id);
            inspect_result(state, media)
        }
        Err(error) => {
            log::warn!("Could not load selected Search series bundle: {error}");
            state.domains.search.state.error = Some(
                "This title could not be loaded. Try Details again.".into(),
            );
            DomainUpdateResult::task(Task::none())
        }
    }
}

pub fn return_from_detail(state: &mut State) -> Option<DomainUpdateResult> {
    use super::types::ViewState;
    use crate::infra::api_types::Media;
    let context = state.domains.ui.state.search_detail_return.as_ref()?;
    let exact_detail = match (&context.media, &state.domains.ui.state.view) {
        (Media::Movie(m), ViewState::MovieDetail { movie_id, .. }) => {
            m.id == *movie_id
        }
        (Media::Series(m), ViewState::SeriesDetail { series_id, .. }) => {
            m.id == *series_id
        }
        (Media::Season(m), ViewState::SeasonDetail { season_id, .. }) => {
            m.id == *season_id
        }
        (Media::Episode(m), ViewState::EpisodeDetail { episode_id, .. }) => {
            m.id == *episode_id
        }
        _ => false,
    };
    if !exact_detail
        || context.generation != state.domains.search.state.generation
        || !context.authority.is_current(state)
        || !context.origin.is_parent_of_current(state)
    {
        return None;
    }
    let context = state.domains.ui.state.search_detail_return.take().unwrap();
    let restored = context.origin.return_to_origin(state);
    Some(DomainUpdateResult::task(restored))
}

pub(crate) fn suspend_for_child(state: &mut State) -> Task<DomainMessage> {
    state.domains.search.state.presentation = SearchPresentation::Hidden;
    let hidden = state
        .search_window_id
        .map(|id| window::set_mode(id, window::Mode::Hidden))
        .unwrap_or_else(Task::none);
    hidden.chain(
        state
            .windows
            .get(WindowKind::Main)
            .map(window::gain_focus)
            .unwrap_or_else(Task::none),
    )
}

pub(crate) fn resume_current(state: &mut State) -> Task<DomainMessage> {
    if state.domains.search.state.presentation
        == SearchPresentation::DetachedWindow
    {
        if let Some(id) = state.search_window_id {
            return window::set_mode(id, window::Mode::Windowed)
                .chain(window::gain_focus(id));
        }
        state.domains.search.state.presentation = SearchPresentation::Overlay;
    }
    Task::none()
}

/// Global Search is a new editor; presentation changes below never create a session.
pub fn open_overlay(
    state: &mut State,
    seed: Option<String>,
) -> DomainUpdateResult {
    super::search_sessions::fresh(state, seed)
}

/// Present the active ten-foot session over its existing caller. The session
/// controller owns creation/retention; this only owns the current surface.
pub(crate) fn present_tenfoot(
    state: &mut State,
    fresh_editor: bool,
) -> Task<DomainMessage> {
    if state.search_window_id.is_some() {
        state.domains.search.state.presentation =
            SearchPresentation::DetachedWindow;
        state.domains.search.state.tenfoot_keyboard.close();
        return super::windows::controller::focus_search(state).task;
    }
    state.domains.search.state.presentation = SearchPresentation::Overlay;
    state.domains.search.state.set_mode(SearchMode::FullScreen);
    if fresh_editor {
        state.domains.search.state.tenfoot_keyboard.open();
    }
    let window_focus = state
        .windows
        .get(WindowKind::Main)
        .map(window::gain_focus)
        .unwrap_or_else(Task::none);
    Task::batch([
        window_focus,
        super::windows::controller::focus_search_input(state).task,
    ])
}

pub fn pop_out(state: &mut State) -> DomainUpdateResult {
    let opened =
        crate::domains::ui::windows::controller::open_search(state, None);
    viewport::opened(state);
    opened
}

pub fn close(state: &mut State) -> DomainUpdateResult {
    state.domains.ui.state.search_sessions.detached_viewport = None;
    state.domains.ui.state.search_sessions.detail_request = None;
    if matches!(
        state.domains.ui.state.view,
        super::types::ViewState::Search(_)
    ) {
        if state.domains.search.state.presentation
            == SearchPresentation::DetachedWindow
        {
            let closed = super::windows::controller::close_search(state).task;
            state.domains.search.state.presentation = SearchPresentation::Page;
            return DomainUpdateResult::task(closed);
        }
        return super::search_sessions::back(state);
    }
    let retained = super::search_sessions::remember(state);
    state.domains.ui.state.search_detail_return = None;
    state.domains.search.state.presentation = SearchPresentation::Hidden;
    state.domains.search.state.escape_pending = false;
    state.domains.search.state.save_focused = false;
    state.domains.search.state.tenfoot_keyboard.close();

    if state.search_window_id.is_some() {
        let closed =
            crate::domains::ui::windows::controller::close_search(state);
        DomainUpdateResult::with_events(
            Task::batch([retained, closed.task]),
            closed.events,
        )
    } else {
        let mut tasks: Vec<Task<DomainMessage>> = vec![retained];
        if let Some(main_id) = state.windows.get(WindowKind::Main) {
            tasks.push(window::gain_focus(main_id));
        }
        let task = if tasks.is_empty() {
            Task::none()
        } else {
            Task::batch(tasks)
        };
        DomainUpdateResult::task(task)
    }
}

#[cfg(test)]
mod tests;
