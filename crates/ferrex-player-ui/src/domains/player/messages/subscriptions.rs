use crate::{
    common::messages::DomainMessage, domains::ui::types::ViewState,
    state::State,
};
use ferrex_player_playback::messages::subscriptions::{
    PlaybackSubscriptionState, subscription as playback_subscription,
};
use iced::Subscription;

/// Creates all player-related subscriptions (keyboard + overlay timers).
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    let player = &state.domains.player.state;
    let playback = player.playback_snapshot();
    // A bounded replay can borrow the presenter even after the ordinary
    // clock has stopped at EOF. Only its host refresh follows the child.
    let presented = player
        .video_opt
        .as_ref()
        .map(|v| v.story_snapshot().unwrap_or_else(|| v.snapshot()))
        .or(playback);
    let snapshot = PlaybackSubscriptionState {
        seek_dragging: player.dragging,
        rewind_boundary: super::super::cut::can_cross(state),
        input_window: if state.windows.player_overlay_state()
            == crate::domains::ui::windows::PlayerOverlayWindowState::Active
        {
            state.windows.get(crate::domains::ui::windows::WindowKind::PlayerOverlay)
        } else {
            state.windows.get(crate::domains::ui::windows::WindowKind::Main)
        },
        is_player_view: matches!(
            &state.domains.ui.state.view,
            ViewState::Player
        ),
        has_internal_video: player.video_opt.is_some(),
        has_active_playback: presented
            .is_some_and(|snapshot| snapshot.has_active_session()),
        playback_target: presented.map(|snapshot| snapshot.target),
        controls_visible: player.controls,
        event_signal: player
            .video_opt
            .as_ref()
            .map(|session| session.event_signal()),
        is_playing: playback.is_some_and(|snapshot| snapshot.is_playing()),
        tenfoot_mode: state.interface_mode.is_tenfoot(),
        keyboard_owned_by_overlay: crate::domains::player::cut::modal(state) || state
            .domains
            .search
            .state
            .presentation
            .is_open()
            || crate::domains::ui::channels::player_recovery_visible(state)
            || (state.domains.ui.state.collection_save.visible
            || crate::domains::ui::collections::authoring::browse_save_visible(state)),
        seek_amounts: state.runtime_config.seek_amounts(),
        cue_shortcut: (!player.menu_is_open()).then(|| player.cues.shortcut()).flatten(),
    };

    let mut subscriptions =
        vec![playback_subscription(snapshot).map(DomainMessage::Player)];
    if let Some(binding) =
        crate::domains::ui::playback_ui::ordinary::cues::paused_viewing(state)
    {
        subscriptions.push(
            iced::time::every(std::time::Duration::from_secs(60))
                .with(binding)
                .map(|(id, _)| {
                    crate::domains::ui::playback_ui::ordinary::cues::renew(id)
                }),
        );
    }
    if state.interface_mode.is_tenfoot()
        && !crate::domains::player::cut::modal(state)
        && !crate::domains::ui::channels::player_recovery_visible(state)
        && !(state.domains.ui.state.collection_save.visible
            || crate::domains::ui::collections::authoring::browse_save_visible(
                state,
            ))
    {
        subscriptions.push(
            crate::domains::ui::views::tenfoot::player_overlay::keyboard_subscription(
                state,
            ),
        );
    }

    Subscription::batch(subscriptions)
}
