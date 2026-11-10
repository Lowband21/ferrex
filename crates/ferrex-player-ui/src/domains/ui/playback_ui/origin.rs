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
    tabs::{HomeFocusState, TabId, TabState},
    types::ViewState,
    views::{
        tenfoot::{detail::TenFootDetailState, home::TenFootHomeState},
        virtual_carousel::CarouselFocus,
    },
};
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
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
    home_focus: Option<HomeFocusState>,
    home_channel:
        Option<super::super::home_rows::runtime::channels::ChannelReturn>,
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
    let Some(current) = account(state) else {
        return;
    };
    if state
        .domains
        .ui
        .state
        .playback_origin
        .as_ref()
        .is_some_and(|o| o.account == current)
    {
        return;
    }
    if let Some(origin) = snapshot(state) {
        state.domains.ui.state.playback_origin = Some(origin);
    }
}
fn snapshot(state: &State) -> Option<PlaybackOrigin> {
    let account = account(state)?;
    let ui = &state.domains.ui.state;
    if matches!(
        ui.view,
        ViewState::Player
            | ViewState::LoadingVideo { .. }
            | ViewState::VideoError { .. }
    ) {
        return None;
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
        home_focus: if matches!(ui.view, ViewState::Library)
            && ui.scope == super::super::shell_ui::Scope::Home
        {
            match state.tab_manager.get_tab(TabId::Home) {
                Some(TabState::Home(home)) => Some(home.focus.clone()),
                _ => None,
            }
        } else {
            None
        },
        home_channel: None,
        personal: (matches!(ui.view, ViewState::Channels)
            && !ui.channels.personal_finite)
            .then(|| ui.channels.personal.presentation_return())
            .flatten(),
    };
    Some(origin)
}

/// Frozen presentation candidate from the initial Home press. It is not an
/// installed origin, playback permit, operation ID or command controller.
#[derive(Debug, Clone)]
pub(crate) struct HomeChannelCaller {
    origin: PlaybackOrigin,
    slot: super::super::home_rows::ChannelSlot,
    action: super::super::home_rows::ChannelAction,
    authority: ContentTaskAuthority,
    endpoint: Uuid,
    window: iced::window::Id,
    mode: crate::state::InterfaceMode,
    input: u64,
    attempt: u64,
    projection: Uuid,
}
impl HomeChannelCaller {
    pub(crate) fn key(&self) -> super::super::home_rows::ChannelKey {
        self.slot.key().expect("captured resolved slot")
    }
    pub(crate) fn action(&self) -> super::super::home_rows::ChannelAction {
        self.action
    }
    pub(crate) fn is_current(&self, state: &State) -> bool {
        use super::super::home_rows::runtime::channels;
        self.authority.is_current(state)
            && self.endpoint == state.endpoint.generation
            && state.windows.get(super::super::windows::WindowKind::Main)
                == Some(self.window)
            && state.windows.focused == Some(self.window)
            && state.interface_mode == self.mode
            && state.focus.input_generation() == self.input
            && state.domains.player.state.playback_attempt == self.attempt
            && channels::slot_current(state, &self.slot)
            && channels::projection_id(state) == Some(self.projection)
    }
    /// Root calls this after its new-intent admission checks, before any old-kind
    /// transition. It carries this exact value on the original operation. Retry
    /// must use that value; it must never recapture current Home presentation.
    /// Returning a candidate does not install ui.playback_origin.
    pub(crate) fn for_admission(
        &self,
        state: &State,
        expected: super::super::home_rows::ChannelKey,
    ) -> Option<PlaybackOrigin> {
        (self.action == super::super::home_rows::ChannelAction::PlayOrResume
            && expected == self.key()
            && self.is_current(state))
        .then(|| self.origin.clone())
    }
}
pub(crate) fn capture_home_channel_caller(
    state: &mut State,
    slot: &super::super::home_rows::ChannelSlot,
    action: super::super::home_rows::ChannelAction,
) -> Option<HomeChannelCaller> {
    use super::super::{home_rows::runtime::channels, windows::WindowKind};
    let authority =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))?;
    let window = state.windows.get(WindowKind::Main)?;
    if state.windows.focused != Some(window)
        || channels::slot_card(state, slot).is_none()
    {
        return None;
    }
    let projection = channels::projection_id(state)?;
    if !channels::remember_caller(state, slot, action) {
        return None;
    }
    let mut origin = snapshot(state)?;
    let saved = channels::capture_return(state)?;
    let observed_y = saved.observed_outer_y();
    if state.interface_mode.is_tenfoot() {
        origin.home.scroll_y = observed_y;
        origin.scroll = Some((origin.home.scrollable_id.clone(), observed_y));
    } else if let Some(home) = origin.home_focus.as_mut() {
        home.scroll_y = observed_y;
        origin.scroll = Some((home.scrollable_id.clone(), observed_y));
    }
    origin.home_channel = Some(saved);
    Some(HomeChannelCaller {
        origin,
        slot: slot.clone(),
        action,
        authority,
        endpoint: state.endpoint.generation,
        window,
        mode: state.interface_mode,
        input: state.focus.input_generation(),
        attempt: state.domains.player.state.playback_attempt,
        projection,
    })
}

pub(crate) fn restore(state: &mut State) -> Task<DomainMessage> {
    let Some(origin) = state.domains.ui.state.playback_origin.take() else {
        return Task::none();
    };
    // A late terminal message cannot restore a prior account's UI.
    if account(state).as_ref() != Some(&origin.account) {
        return Task::none();
    }
    if origin
        .home_channel
        .as_ref()
        .is_some_and(|saved| !saved.is_current(state))
    {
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
    let scroll = if origin.home_channel.is_some() {
        Task::none()
    } else {
        origin
            .scroll
            .map(|(id, y)| scroll_to(id, AbsoluteOffset { x: 0.0, y }))
            .unwrap_or_else(Task::none)
    };
    let library = origin.library.restore(state);
    if let Some(focus) = origin.home_focus {
        if let Some(TabState::Home(home)) =
            state.tab_manager.get_tab_mut(TabId::Home)
        {
            home.focus = focus;
        }
    }
    if let Some(channel) = origin.home_channel {
        super::super::home_rows::runtime::channels::restore_return(
            state, channel,
        );
    }
    Task::batch([scroll, personal_restore, library])
}

/// Explicit navigation abandons a pending launch. It must not leave a delayed
/// source or terminal navigation capable of replacing the newly chosen route.
pub(crate) fn abandon(state: &mut State) {
    if state.domains.ui.state.playback_origin.take().is_some() {
        state.domains.player.state.begin_playback_attempt();
        state.domains.media.state.pending_resume_position = None;
        // A pending play intent is abandoned with it; its late result is
        // dropped inside the controller (S6).
        super::intent::back(state);
    }
}
