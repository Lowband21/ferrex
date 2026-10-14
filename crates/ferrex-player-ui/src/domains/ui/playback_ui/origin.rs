//! A playback session returns to its caller, without consuming browse history.
use std::sync::Arc;

use ferrex_player_auth::AuthenticationFlow;
use iced::{
    Task,
    widget::{Id, operation::scroll_to, scrollable::AbsoluteOffset},
};
use uuid::Uuid;

use super::super::{
    shell_ui::return_point::NavigationReturnPoint,
    tabs::TabState,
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
    navigation: NavigationReturnPoint,
    background: BackgroundShaderState,
    carousel_focus: CarouselFocus,
    detail: TenFootDetailState,
    home: TenFootHomeState,
    scroll: Option<(Id, f32)>,
    library: super::super::shell_ui::return_point::LibraryPresentationReturn,
    personal: Option<
        super::super::channels::authoring::personal::model::GuardedReturn,
    >,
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
    let library = super::super::shell_ui::return_point::LibraryPresentationReturn::capture(state);
    let scroll = library.viewport().or_else(|| match ui.view {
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
            if state.interface_mode.is_tenfoot()
                && ui.scope == super::super::shell_ui::Scope::Home
            {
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
    });
    let origin = PlaybackOrigin {
        account,
        navigation: NavigationReturnPoint::capture(ui, &state.tab_manager),
        background: ui.background_shader_state.clone(),
        carousel_focus: ui.carousel_focus.clone(),
        detail: ui.tenfoot_detail.clone(),
        home: ui.tenfoot_home.clone(),
        scroll,
        library,
        personal: (matches!(ui.view, ViewState::Channels)
            && !ui.channels.personal_finite)
            .then(|| ui.channels.personal.presentation_return())
            .flatten(),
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
    let personal_restore = if let Some(saved) = &origin.personal {
        if !state
            .domains
            .ui
            .state
            .channels
            .personal
            .restore_presentation(saved)
        {
            return Task::none();
        }
        super::super::channels::personal_root::restore(&saved.token)
    } else {
        Task::none()
    };
    let ui = &mut state.domains.ui.state;
    origin.navigation.restore(ui, &mut state.tab_manager);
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
    let scroll = origin
        .scroll
        .map(|(id, y)| scroll_to(id, AbsoluteOffset { x: 0.0, y }))
        .unwrap_or_else(Task::none);
    let library = origin.library.restore(state);
    Task::batch([scroll, personal_restore, library])
}

/// Explicit navigation abandons a pending launch. It must not leave a delayed
/// source or terminal navigation capable of replacing the newly chosen route.
pub(crate) fn abandon(state: &mut State) {
    if state.domains.ui.state.playback_origin.take().is_some() {
        state.domains.player.state.begin_playback_attempt();
        state.domains.media.state.pending_resume_position = None;
    }
}
