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
    let snapshot = PlaybackSubscriptionState {
        seek_dragging: player.dragging,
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
        has_active_playback: playback
            .is_some_and(|snapshot| snapshot.has_active_session()),
        playback_target: playback.map(|snapshot| snapshot.target),
        controls_visible: player.controls,
        event_signal: player
            .video_opt
            .as_ref()
            .and_then(|session| session.event_signal()),
        is_playing: playback.is_some_and(|snapshot| snapshot.is_playing()),
        tenfoot_mode: state.interface_mode.is_tenfoot(),
        keyboard_owned_by_overlay: state
            .domains
            .search
            .state
            .presentation
            .is_open()
            || crate::domains::ui::channels::player_recovery_visible(state)
            || (state.domains.ui.state.collection_save.visible
            || crate::domains::ui::collections::authoring::browse_save_visible(state)),
        seek_amounts: state.runtime_config.seek_amounts(),
    };

    // The controls timer already drives legacy snapshots while visible.
    // A channel replacement or retry can open with hidden controls and a
    // paused preroll, before the ten-second playing heartbeat even exists.
    let poll_channel = snapshot.is_player_view
        && !snapshot.controls_visible
        && !player.channel_suspended
        && matches!(
            player.playback_context,
            ferrex_player_playback::channel_mode::PlaybackContext::Channel(_)
        )
        && player
            .video_opt
            .as_ref()
            .is_some_and(|video| video.needs_snapshot_tick());
    let mut subscriptions =
        vec![playback_subscription(snapshot).map(DomainMessage::Player)];
    if poll_channel {
        subscriptions.push(
            iced::time::every(std::time::Duration::from_millis(500)).map(
                |_| {
                    DomainMessage::Player(
                        super::PlayerMessage::PlaybackSnapshotTick,
                    )
                },
            ),
        );
    }

    if state.interface_mode.is_tenfoot()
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
