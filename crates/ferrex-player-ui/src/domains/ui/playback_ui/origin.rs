//! A playback session returns to its caller, without consuming browse history.
use std::sync::Arc;

use ferrex_player_auth::AuthenticationFlow;
use iced::{
    Task,
    widget::{Id, operation::scroll_to, scrollable::AbsoluteOffset},
};
use uuid::Uuid;

use super::super::{
    shell_ui::Scope,
    tabs::{TabId, TabState},
    types::ViewState,
    views::{
        tenfoot::{detail::TenFootDetailState, home::TenFootHomeState},
        virtual_carousel::CarouselFocus,
    },
};
use crate::{
    common::messages::DomainMessage,
    infra::shader_widgets::background::state::BackgroundShaderState,
    state::State,
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Account {
    user: Uuid,
    server: String,
    api: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct PlaybackOrigin {
    account: Account,
    view: ViewState,
    history: Vec<ViewState>,
    scope: Scope,
    tab: TabId,
    background: BackgroundShaderState,
    carousel_focus: CarouselFocus,
    detail: TenFootDetailState,
    home: TenFootHomeState,
    scroll: Option<(Id, f32)>,
}

fn account(state: &State) -> Option<Account> {
    if !state.is_authenticated || !state.domains.auth.state.is_authenticated {
        return None;
    }
    let AuthenticationFlow::Authenticated { user, .. } =
        &state.domains.auth.state.auth_flow
    else {
        return None;
    };
    Some(Account {
        user: user.id,
        server: state.server_url.clone(),
        api: Arc::as_ptr(&state.api_service) as *const () as usize,
    })
}

pub(crate) fn capture(state: &mut State) {
    let Some(account) = account(state) else {
        return;
    };
    let ui = &state.domains.ui.state;
    if ui
        .playback_origin
        .as_ref()
        .is_some_and(|o| o.account == account)
    {
        return;
    }
    if matches!(
        ui.view,
        ViewState::Player
            | ViewState::LoadingVideo { .. }
            | ViewState::VideoError { .. }
    ) {
        return;
    }
    let scroll = match ui.view {
        ViewState::MovieDetail { .. }
        | ViewState::SeriesDetail { .. }
        | ViewState::SeasonDetail { .. }
        | ViewState::EpisodeDetail { .. } => {
            if super::super::views::tenfoot::detail::is_tenfoot_detail_route(
                state,
            ) {
                Some((
                    ui.tenfoot_detail.scrollable_id.clone(),
                    ui.tenfoot_detail.scroll_y,
                ))
            } else {
                Some((
                    super::super::views::detail::desktop_detail_scrollable_id(),
                    ui.background_shader_state.scroll_offset,
                ))
            }
        }
        ViewState::Library => {
            if state.interface_mode.is_tenfoot() {
                Some((
                    ui.tenfoot_home.scrollable_id.clone(),
                    ui.tenfoot_home.scroll_y,
                ))
            } else if let TabState::Home(home) = state.tab_manager.active_tab()
            {
                Some((home.focus.scrollable_id.clone(), home.focus.scroll_y))
            } else {
                state
                    .tab_manager
                    .active_tab()
                    .grid_state()
                    .map(|g| (g.scrollable_id.clone(), g.scroll_position))
            }
        }
        _ => None,
    };
    let origin = PlaybackOrigin {
        account,
        view: ui.view.clone(),
        history: ui.navigation_history.clone(),
        scope: ui.scope,
        tab: state.tab_manager.active_tab_id(),
        background: ui.background_shader_state.clone(),
        carousel_focus: ui.carousel_focus.clone(),
        detail: ui.tenfoot_detail.clone(),
        home: ui.tenfoot_home.clone(),
        scroll,
    };
    state.domains.ui.state.playback_origin = Some(origin);
}

pub(crate) fn restore(state: &mut State) -> Task<DomainMessage> {
    let Some(origin) = state.domains.ui.state.playback_origin.take() else {
        return Task::none();
    };
    // A late terminal message cannot restore a prior account's UI.
    if account(state).as_ref() != Some(&origin.account) {
        return Task::none();
    }
    state.tab_manager.set_active_tab(origin.tab);
    let ui = &mut state.domains.ui.state;
    ui.view = origin.view;
    ui.scope = origin.scope;
    ui.navigation_history = origin.history;
    ui.background_shader_state = origin.background;
    ui.carousel_focus = origin.carousel_focus;
    ui.carousel_focus.clear_hover();
    ui.hovered_media_id = None;
    let detail_height = ui.tenfoot_detail.viewport_height;
    let home_height = ui.tenfoot_home.viewport_height;
    ui.tenfoot_detail = origin.detail;
    ui.tenfoot_home = origin.home;
    ui.tenfoot_detail.viewport_height = detail_height;
    ui.tenfoot_home.viewport_height = home_height;
    ui.error_message = None;
    ui.background_shader_state.update_depth_lines(
        &ui.view,
        state.window_size.width,
        state.window_size.height,
        ui.scope.lib_id().map(|id| id.to_uuid()),
    );
    origin
        .scroll
        .map(|(id, y)| scroll_to(id, AbsoluteOffset { x: 0.0, y }))
        .unwrap_or_else(Task::none)
}

/// Explicit navigation abandons a pending launch. It must not leave a delayed
/// source or terminal navigation capable of replacing the newly chosen route.
pub(crate) fn abandon(state: &mut State) {
    if state.domains.ui.state.playback_origin.take().is_some() {
        state.domains.player.state.begin_playback_attempt();
        state.domains.media.state.pending_resume_position = None;
    }
}
