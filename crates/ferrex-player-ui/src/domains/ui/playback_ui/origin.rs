//! A playback layer returns to the frame where Play was pressed (D15). The
//! navigation controller owns that return; this is its visual half (I6).

use ferrex_presentation::navigation::CallerToken;
use iced::{
    Task,
    widget::{Id, operation::scroll_to, scrollable::AbsoluteOffset},
};
use uuid::Uuid;

use super::super::{
    tabs::{HomeFocusState, TabId, TabState},
    types::ViewState,
    views::{
        tenfoot::{detail::TenFootDetailState, home::TenFootHomeState},
        virtual_carousel::CarouselFocus,
    },
};
use crate::{
    common::messages::DomainMessage, domains::ui::shell_ui::navigation,
    infra::shader_widgets::background::state::BackgroundShaderState,
    state::State,
};

/// The presentation of the frame Play was pressed on, restored when the
/// navigation controller returns the layer to that frame.
#[derive(Debug, Clone)]
pub(crate) struct PlaybackOrigin {
    /// The frame Play was pressed on.
    pub(crate) caller: CallerToken,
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

/// Open the playback layer over the frame on top, unless one is open.
pub(crate) fn capture(state: &mut State) {
    if state.domains.ui.state.navigation.playing() || !state.is_authenticated {
        return;
    }
    if let Some(origin) = snapshot(state) {
        start(state, origin);
    }
}

/// Report the admitted start to the navigation controller (D15).
pub(crate) fn start(state: &mut State, origin: PlaybackOrigin) {
    let anchor = origin
        .scroll
        .as_ref()
        .map(|(_, y)| navigation::anchor_at(*y));
    navigation::play_started(state, origin.caller, origin, anchor);
}

fn snapshot(state: &State) -> Option<PlaybackOrigin> {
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
    let origin = PlaybackOrigin {
        caller: ui.navigation.caller(),
        background: ui.background_shader_state.clone(),
        carousel_focus: ui.carousel_focus.clone(),
        detail: ui.tenfoot_detail.clone(),
        home: ui.tenfoot_home.clone(),
        scroll: navigation::primary_scroll(state),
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
        self.origin.caller.epoch == navigation::epoch(state)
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
    /// Returning a candidate does not open the playback layer.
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
    if !state.is_authenticated {
        return None;
    }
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
        window,
        mode: state.interface_mode,
        input: state.focus.input_generation(),
        attempt: state.domains.player.state.playback_attempt,
        projection,
    })
}

/// Map the caller's presentation back after the navigation controller
/// returned the layer to its frame and put that frame's route on screen.
pub(crate) fn apply(
    state: &mut State,
    origin: PlaybackOrigin,
    y: Option<f32>,
) -> Task<DomainMessage> {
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
    ui.background_shader_state = origin.background;
    ui.background_shader_state.take_palette();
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
        // The anchor the navigation controller returned decides the offset.
        origin
            .scroll
            .map(|(id, kept)| {
                scroll_to(
                    id,
                    AbsoluteOffset {
                        x: 0.0,
                        y: y.unwrap_or(kept),
                    },
                )
            })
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
