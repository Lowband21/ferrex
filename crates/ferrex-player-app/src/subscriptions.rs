//! Root-level subscription composition for the Ferrex player app shell.

use iced::Subscription;

use crate::{common::messages::DomainMessage, state::State};

/// Compose all app/domain subscriptions into a single root subscription.
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    if state.design_preview.is_some() {
        return crate::design_preview::subscription(state);
    }
    #[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
    if crate::app::smoke_harness::SmokeHarness::requested() {
        return Subscription::batch([
            // Keep fixture playback and window events, but never start the
            // normal metadata/library server subscriptions in local smoke runs.
            crate::domains::player::messages::subscriptions::subscription(
                state,
            ),
            crate::domains::ui::messages::subscriptions::subscription(state),
            iced::time::every(crate::app::smoke_harness::TICK_INTERVAL)
                .map(|_| DomainMessage::Tick),
        ]);
    }
    #[cfg(all(target_os = "linux", feature = "discovery-diagnostics"))]
    return Subscription::batch([
        ferrex_player_ui::subscriptions::subscription(state),
        crate::evaluation_transport::subscription(state),
    ]);
    #[cfg(not(all(target_os = "linux", feature = "discovery-diagnostics")))]
    ferrex_player_ui::subscriptions::subscription(state)
}
