//! Preview controller; production navigation and Save remain their own authorities.
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        collection_save::{CollectionSaveMessage, CollectionSaveOutcome},
        messages::UiMessage,
        shell_ui::{Scope, UiShellMessage},
        tabs::TabState,
        types::ViewState,
    },
    infra::design_preview::{
        DesignPreviewMessage,
        pair::{Action, BrowseContext, Membership, Route, Session},
    },
    state::State,
};
use ferrex_model::MediaID;
use iced::{
    Task,
    widget::{operation::scroll_to, scrollable::AbsoluteOffset},
};

pub(crate) fn message(action: Action) -> DomainMessage {
    DomainMessage::DesignPreview(DesignPreviewMessage::Pair(action))
}
fn session(state: &State) -> Option<&Session> {
    state.design_preview.as_ref()?.pair.as_ref()
}
fn session_mut(state: &mut State) -> Option<&mut Session> {
    state.design_preview.as_mut()?.pair.as_mut()
}
fn account(state: &State) -> String {
    use crate::domains::auth::types::AuthenticationFlow;
    let user = match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::Authenticated { user, .. } => Some(user.id),
        _ => None,
    };
    format!(
        "{user:?}:{}:{:p}:{}",
        state.server_url,
        std::sync::Arc::as_ptr(&state.api_service),
        state.is_authenticated
    )
}
fn scope(state: &State) -> String {
    let ui = &state.domains.ui.state;
    format!(
        "{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{}",
        ui.scope,
        state.tab_manager.active_tab_id(),
        ui.sort_by,
        ui.sort_order,
        ui.selected_genres,
        ui.selected_decade,
        state.domains.search.state.query
    )
}
fn capture(state: &State) -> BrowseContext {
    let ui = &state.domains.ui.state;
    let (scroll, home_carousel) = match state.tab_manager.active_tab() {
        TabState::Home(home) => (
            Some((home.focus.scrollable_id.clone(), home.focus.scroll_y)),
            home.focus.active_carousel.clone(),
        ),
        tab => (
            tab.grid_state()
                .map(|g| (g.scrollable_id.clone(), g.scroll_position)),
            None,
        ),
    };
    BrowseContext {
        view: ui.view.clone(),
        history: ui.navigation_history.clone(),
        scope: ui.scope,
        tab: state.tab_manager.active_tab_id(),
        library: ui.current_library_id,
        background: ui.background_shader_state.clone(),
        focus: ui.carousel_focus.clone(),
        home_carousel,
        scroll,
        fingerprint: scope(state),
        sort_by: ui.sort_by,
        sort_order: ui.sort_order,
        genres: ui.selected_genres.clone(),
        decade: ui.selected_decade,
        query: state.domains.search.state.query.clone(),
    }
}
fn restore(state: &mut State) -> Task<DomainMessage> {
    let Some(origin) = session(state).and_then(|s| s.origin.clone()) else {
        return Task::none();
    };
    state.tab_manager.set_active_tab(origin.tab);
    let ui = &mut state.domains.ui.state;
    ui.view = origin.view;
    ui.navigation_history = origin.history;
    ui.scope = origin.scope;
    ui.current_library_id = origin.library;
    ui.background_shader_state = origin.background;
    ui.carousel_focus = origin.focus;
    ui.sort_by = origin.sort_by;
    ui.sort_order = origin.sort_order;
    ui.selected_genres = origin.genres;
    ui.selected_decade = origin.decade;
    state.domains.search.state.query = origin.query;
    ui.hovered_media_id = None;
    ui.poster_menu_open = None;
    match state.tab_manager.get_tab_mut(origin.tab) {
        Some(TabState::Home(home)) => {
            home.focus.active_carousel = origin.home_carousel;
            if let Some((_, y)) = &origin.scroll {
                home.focus.scroll_y = *y;
            }
        }
        Some(TabState::Library(lib)) => {
            if let Some((_, y)) = &origin.scroll {
                lib.grid_state.scroll_position = *y;
                lib.grid_state.calculate_visible_range();
            }
        }
        _ => {}
    }
    origin
        .scroll
        .map(|(id, y)| scroll_to(id, AbsoluteOffset { x: 0.0, y }))
        .unwrap_or_else(Task::none)
}
fn sync_account(state: &mut State) -> bool {
    let key = account(state);
    let authenticated = state.is_authenticated;
    let Some(s) = session_mut(state) else {
        return false;
    };
    if s.account.is_empty() {
        s.account = key;
        return authenticated;
    }
    if s.account != key || !authenticated {
        s.invalidate();
        s.route = Route::Away;
        s.origin = None;
        s.membership.clear();
        s.notice = Some(
            "Preview account changed. Reset this preview to continue.".into(),
        );
        return false;
    }
    true
}
fn modal_open(state: &State) -> bool {
    state.domains.ui.state.collection_save.visible
        || state.domains.search.state.presentation.is_open()
        || state
            .domains
            .ui
            .state
            .library_maintenance_confirmation
            .is_some()
}
pub(crate) fn update(state: &mut State, action: Action) -> Task<DomainMessage> {
    if !sync_account(state) {
        return Task::none();
    }
    // Underlying comparison never consumes a production modal's input.
    if modal_open(state)
        && !matches!(action, Action::Received { .. } | Action::SetOutcome(_))
    {
        return Task::none();
    }
    let action = match action {
        Action::Activate => {
            let s = session(state).unwrap();
            let controls = s.controls();
            let Some((_, a)) = controls.get(s.focus % controls.len()) else {
                return Task::none();
            };
            a.clone()
        }
        a => a,
    };
    match action {
        Action::Begin => {
            if !matches!(state.domains.ui.state.view, ViewState::Library)
                || state.domains.ui.state.scope != Scope::Home
            {
                return Task::none();
            }
            let origin = capture(state);
            session_mut(state).unwrap().origin = Some(origin);
            return update(
                state,
                Action::Request(
                    crate::infra::design_preview::pair::Operation::Initial,
                ),
            );
        }
        Action::Request(operation) => {
            let current_scope = scope(state);
            let generation = state.design_preview.as_ref().unwrap().generation;
            let s = session_mut(state).unwrap();
            if !matches!(s.route, Route::Browse | Route::Comparison)
                || s.origin
                    .as_ref()
                    .is_none_or(|o| o.fingerprint != current_scope)
            {
                return Task::none();
            }
            let Some((ticket, result)) = s.begin(operation, current_scope)
            else {
                return Task::none();
            };
            return crate::design_preview::fence(
                Task::perform(
                    async move {
                        tokio::time::sleep(std::time::Duration::from_millis(
                            220,
                        ))
                        .await;
                        (ticket, result)
                    },
                    |(ticket, result)| {
                        message(Action::Received { ticket, result })
                    },
                ),
                generation,
            );
        }
        Action::Retry => {
            let op = session(state).unwrap().last_operation;
            return update(state, Action::Request(op));
        }
        Action::Received { ticket, result } => {
            let scope = scope(state);
            session_mut(state).unwrap().receive(ticket, result, &scope);
        }
        Action::Cancel => session_mut(state).unwrap().invalidate(),
        Action::Reject => session_mut(state).unwrap().reject(),
        Action::SetOutcome(outcome) => {
            session_mut(state).unwrap().next_outcome = outcome
        }
        Action::Traverse(backward) => {
            let s = session_mut(state).unwrap();
            let count = s.controls().len();
            s.focus = if backward {
                (s.focus + count - 1) % count
            } else {
                (s.focus + 1) % count
            };
        }
        Action::Browse => {
            let s = session_mut(state).unwrap();
            s.invalidate();
            s.route = Route::Browse;
            return restore(state);
        }
        Action::Resume | Action::Return => {
            let s = session_mut(state).unwrap();
            s.invalidate();
            if s.current.is_some() {
                s.route = Route::Comparison;
            }
            return restore(state);
        }
        Action::Inspect(id) => {
            if session(state).unwrap().work(id).is_none() {
                return Task::none();
            }
            let s = session_mut(state).unwrap();
            s.invalidate();
            s.route = Route::Inspect;
            let action = match id {
                MediaID::Movie(id) => UiShellMessage::ViewMovieDetails(id),
                MediaID::Series(id) => UiShellMessage::ViewTvShow(id),
                _ => return Task::none(),
            };
            return crate::update::update(
                state,
                DomainMessage::Ui(action.into()),
            );
        }
        Action::Save(id) => {
            if session(state).unwrap().work(id).is_none() {
                return Task::none();
            }
            return crate::update::update(
                state,
                DomainMessage::Ui(CollectionSaveMessage::Open(id).into()),
            );
        }
        Action::Activate => unreachable!(),
    }
    Task::none()
}
/// The production detail stack, including season/episode descent, gets Back first.
pub(crate) fn before_navigation(
    state: &mut State,
    message: &DomainMessage,
) -> Option<Task<DomainMessage>> {
    if session(state).is_none() {
        return None;
    }
    if !sync_account(state) {
        return None;
    }
    if modal_open(state)
        && matches!(
            message,
            DomainMessage::Ui(UiMessage::Shell(UiShellMessage::NavigateBack))
        )
    {
        return None;
    }
    let route = session(state)?.route;
    match message {
        DomainMessage::Ui(UiMessage::Shell(
            UiShellMessage::OpenSearchOverlay
            | UiShellMessage::OpenSearchOverlayWithSeed(_),
        )) => {
            // A new search owns intent and keyboard; a delayed pair request may
            // not replace the comparison behind that new browsing intention.
            session_mut(state)?.invalidate();
            None
        }
        DomainMessage::Ui(UiMessage::Shell(UiShellMessage::NavigateBack))
            if route == Route::Comparison =>
        {
            Some(update(state, Action::Browse))
        }
        DomainMessage::Ui(UiMessage::Shell(
            UiShellMessage::ViewMovieDetails(_) | UiShellMessage::ViewTvShow(_),
        )) if route == Route::Comparison => {
            let s = session_mut(state)?;
            s.invalidate();
            s.route = Route::Inspect;
            None
        }
        DomainMessage::Ui(UiMessage::Shell(
            UiShellMessage::NavigateHome
            | UiShellMessage::SelectScope(_)
            | UiShellMessage::SelectLibraryAndMode(_),
        )) => {
            let s = session_mut(state)?;
            s.invalidate();
            s.route = Route::Away;
            None
        }
        _ => None,
    }
}
#[derive(Debug, Clone)]
pub(crate) struct ReturnTicket {
    id: uuid::Uuid,
    back: bool,
    modal: bool,
    was_collection: bool,
}
pub(crate) fn return_ticket(
    state: &State,
    message: &DomainMessage,
) -> Option<ReturnTicket> {
    let s = session(state)?;
    Some(ReturnTicket {
        id: s.id,
        back: matches!(
            message,
            DomainMessage::Ui(UiMessage::Shell(UiShellMessage::NavigateBack))
        ),
        modal: modal_open(state),
        was_collection: matches!(
            state.domains.ui.state.view,
            ViewState::CollectionDetail { .. }
        ),
    })
}
pub(crate) fn after_navigation(
    state: &mut State,
    ticket: Option<ReturnTicket>,
) -> Task<DomainMessage> {
    if session(state).is_none() || !sync_account(state) {
        return Task::none();
    }
    let save = &state.domains.ui.state.collection_save;
    let projection =
        save.media_id
            .zip(save.selected)
            .and_then(|(media, destination)| {
                let status = if save.can_check_membership() {
                    Some("Save unconfirmed")
                } else {
                    match save.outcome {
                        Some(
                            CollectionSaveOutcome::Added
                            | CollectionSaveOutcome::AlreadyPresent
                            | CollectionSaveOutcome::PresentAfterUncertain,
                        ) => Some("In collection"),
                        Some(
                            CollectionSaveOutcome::Removed
                            | CollectionSaveOutcome::AbsentAfterUncertain,
                        ) => Some("Not in collection"),
                        _ => None,
                    }
                };
                status.map(|status| Membership {
                    media,
                    destination,
                    destination_title: save
                        .selected_title()
                        .unwrap_or("Collection")
                        .into(),
                    status: status.into(),
                })
            });
    if let Some(m) = projection {
        let s = session_mut(state).unwrap();
        if let Some(old) = s
            .membership
            .iter_mut()
            .find(|p| p.media == m.media && p.destination == m.destination)
        {
            *old = m;
        } else {
            s.membership.push(m);
        }
    }
    let route = session(state).unwrap().route;
    if route == Route::Comparison
        && matches!(
            state.domains.ui.state.view,
            ViewState::CollectionDetail { .. }
        )
    {
        session_mut(state).unwrap().route = Route::Away;
    }
    let should_return = ticket.is_some_and(|t| {
        !t.modal
            && t.back
            && t.id == session(state).unwrap().id
            && (route == Route::Inspect
                || (route == Route::Away && t.was_collection))
            && session(state).unwrap().origin.as_ref().is_some_and(|o| {
                format!("{:?}", o.view)
                    == format!("{:?}", state.domains.ui.state.view)
                    && o.history.len()
                        == state.domains.ui.state.navigation_history.len()
            })
    });
    if should_return {
        session_mut(state).unwrap().route = Route::Comparison;
        return restore(state);
    }
    let current_scope = scope(state);
    if session(state)
        .unwrap()
        .pending
        .as_ref()
        .is_some_and(|p| p.scope != current_scope)
    {
        let s = session_mut(state).unwrap();
        s.invalidate();
        s.route = Route::Away;
    }
    Task::none()
}
pub(crate) fn owns_keyboard(state: &State) -> bool {
    session(state).is_some_and(|s| s.route == Route::Comparison)
        && !modal_open(state)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::infra::testing::stubs::TestApiService;
    use crate::{
        app::{AppConfig, presets::PlayerScenario},
        design_preview::{DesignPreviewConfig, boot},
    };
    use std::{path::PathBuf, sync::Arc};

    pub(crate) fn fixture() -> (State, Arc<TestApiService>) {
        let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
        let preview = DesignPreviewConfig {
            bundle: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../design/tokens.json"),
            scenario: PlayerScenario::DesktopPairDiscovery,
            viewport: iced::Size::new(1280.0, 900.0),
            capture_dir: std::env::temp_dir().join("ferrex-pair-preview"),
            auto_capture: false,
            session_checkpoint: None,
        };
        let (mut state, _) = boot(&config, &preview);
        let (_, api) = crate::app::presets::pair::fixture(&config);
        state.api_service = api.clone();
        (state, api)
    }
    pub(crate) fn receive_initial(state: &mut State) {
        let _ = update(state, Action::Begin);
        let scope = scope(state);
        let s = session_mut(state).unwrap();
        let ticket = s.pending.clone().unwrap();
        let result = s.connections[0].clone();
        s.receive(ticket, Ok(Some(result)), &scope);
    }
    #[test]
    fn pair_resume_restores_original_query_context_before_correction() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _context = runtime.enter();
        let (mut state, _) = fixture();
        state.domains.search.state.query = "original browse".into();
        receive_initial(&mut state);
        let _ = update(&mut state, Action::Browse);
        state.domains.search.state.query = "different browse".into();
        let _ = update(&mut state, Action::Resume);
        assert_eq!(state.domains.search.state.query, "original browse");
        let _ = update(
            &mut state,
            Action::Request(
                crate::infra::design_preview::pair::Operation::Left,
            ),
        );
        assert!(session(&state).unwrap().pending.is_some());
        let _ = crate::update::update(
            &mut state,
            DomainMessage::Ui(UiShellMessage::OpenSearchOverlay.into()),
        );
        assert!(session(&state).unwrap().pending.is_none());
    }
    #[test]
    fn pair_account_change_cancels_pending_and_forbids_resume() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _context = runtime.enter();
        let (mut state, _) = fixture();
        receive_initial(&mut state);
        let _ = update(
            &mut state,
            Action::Request(
                crate::infra::design_preview::pair::Operation::Left,
            ),
        );
        let old = session(&state).unwrap().pending.clone().unwrap();
        let candidate = session(&state).unwrap().connections[1].clone();
        state.api_service = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let _ = update(
            &mut state,
            Action::Received {
                ticket: old,
                result: Ok(Some(candidate)),
            },
        );
        assert_eq!(session(&state).unwrap().route, Route::Away);
        assert!(session(&state).unwrap().pending.is_none());
        assert!(session(&state).unwrap().origin.is_none());
        let _ = update(&mut state, Action::Resume);
        assert_eq!(session(&state).unwrap().route, Route::Away);
    }
    #[test]
    fn pair_modal_first_back_and_scope_change_fence_requests() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _context = runtime.enter();
        let (mut state, _) = fixture();
        receive_initial(&mut state);
        state.domains.ui.state.collection_save.visible = true;
        let back = DomainMessage::Ui(UiShellMessage::NavigateBack.into());
        assert!(before_navigation(&mut state, &back).is_none());
        let _ = update(&mut state, Action::Browse);
        assert_eq!(session(&state).unwrap().route, Route::Comparison);
        state.domains.ui.state.collection_save.visible = false;
        let _ = crate::update::update(
            &mut state,
            DomainMessage::Ui(UiShellMessage::OpenSearchOverlay.into()),
        );
        assert!(state.domains.search.state.presentation.is_open());
        assert!(!owns_keyboard(&state));
        assert!(before_navigation(&mut state, &back).is_none());
        let _ = update(&mut state, Action::Browse);
        assert_eq!(session(&state).unwrap().route, Route::Comparison);
        let _ = crate::update::update(
            &mut state,
            DomainMessage::Ui(UiShellMessage::CloseSearch.into()),
        );
        let _ = update(
            &mut state,
            Action::Request(
                crate::infra::design_preview::pair::Operation::Left,
            ),
        );
        let old = session(&state).unwrap().pending.clone().unwrap();
        let candidate = session(&state).unwrap().connections[1].clone();
        state.domains.search.state.query = "different scope".into();
        let _ = after_navigation(&mut state, None);
        assert!(session(&state).unwrap().pending.is_none());
        assert_eq!(session(&state).unwrap().route, Route::Away);
        let previous = session(&state).unwrap().current.clone();
        let _ = update(
            &mut state,
            Action::Received {
                ticket: old,
                result: Ok(Some(candidate)),
            },
        );
        assert_eq!(session(&state).unwrap().current, previous);
    }
}
