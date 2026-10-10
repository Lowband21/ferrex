use iced::{Task, window};

use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::{
        search::types::{SearchMode, SearchPresentation},
        ui::{
            update_handlers::search_updates,
            windows::{WindowKind, focus::focus_active_search_input},
        },
    },
    state::State,
};

#[derive(Debug)]
pub(crate) struct SearchDetailReturn {
    media: crate::infra::api_types::Media,
    generation: u64,
    authority: crate::common::messages::ContentTaskAuthority,
    origin: super::collection_save::OriginContext,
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

pub fn open_overlay(
    state: &mut State,
    seed: Option<String>,
) -> DomainUpdateResult {
    if !state.interface_mode.is_tenfoot() {
        return super::search_sessions::fresh(state, seed);
    }
    // Opening Search is an explicit editing gesture. Keep the query, results,
    // selection and scroll position, but leave result/Save keyboard mode.
    state.domains.search.state.escape_pending = false;
    state.domains.search.state.save_focused = false;
    if state.search_window_id.is_some() {
        state.domains.search.state.presentation =
            SearchPresentation::DetachedWindow;
        state.domains.search.state.tenfoot_keyboard.close();
        return crate::domains::ui::windows::controller::focus_search(state);
    }

    state.domains.search.state.presentation = SearchPresentation::Overlay;

    if state.interface_mode.is_tenfoot() {
        state.domains.search.state.set_mode(SearchMode::FullScreen);
        state.domains.search.state.tenfoot_keyboard.open();
        if state.domains.search.state.selected_index.is_none()
            && !state.domains.search.state.results.is_empty()
        {
            state.domains.search.state.selected_index = Some(0);
        }
    }

    let mut tasks: Vec<Task<DomainMessage>> = Vec::new();
    let mut events = Vec::new();

    if let Some(seed) = seed {
        let update = search_updates::update_search_query(state, seed);
        tasks.push(update.task);
        events.extend(update.events);
    }

    if let Some(main_id) = state.windows.get(WindowKind::Main) {
        tasks.push(window::gain_focus(main_id));
    }

    tasks.push(focus_active_search_input(state));

    DomainUpdateResult::with_events(Task::batch(tasks), events)
}

pub fn pop_out(state: &mut State) -> DomainUpdateResult {
    crate::domains::ui::windows::controller::open_search(state, None)
}

pub fn close(state: &mut State) -> DomainUpdateResult {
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
