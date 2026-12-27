//! Root-level subscription composition for the Ferrex player app shell.

use iced::Subscription;

use ferrex_player_ui::{common::messages::DomainMessage, state::State};

/// Compose all app/domain subscriptions into a single root subscription.
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    subscription_with_controller(state, true)
}

/// Preserve endpoint fencing while the desktop host gates controller input.
/// Every subscription is keyed by the connection epoch it reports under, so
/// a new epoch restarts them and a stale stream's outputs are dropped.
pub fn subscription_with_controller(
    state: &State,
    controller_active: bool,
) -> Subscription<DomainMessage> {
    let quit = crate::app::quit::subscription(state);
    if state.app_quit.is_some() {
        return quit;
    }
    #[cfg(all(
        feature = "mpv-vulkan-composited",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    ))]
    if crate::app::smoke_harness::SmokeHarness::quiet_requested() {
        return quit;
    }
    let normal = subscription_inner(state, controller_active)
        .with(state.connection.epoch())
        .map(|(epoch, message)| DomainMessage::EndpointScoped {
            epoch,
            message: Box::new(message),
        });
    Subscription::batch([quit, normal])
}

fn subscription_inner(
    state: &State,
    controller_active: bool,
) -> Subscription<DomainMessage> {
    if state.endpoint.draining() {
        let drain = if state.playback_runtime.has_receiver() {
            iced::time::every(std::time::Duration::from_millis(250))
                .map(|_| DomainMessage::CompanionReceiverTick)
        } else {
            Subscription::none()
        };
        // Keep actual native focus facts while ordinary account/content input
        // remains fenced. A retained window need not emit another Focused event.
        return Subscription::batch([
            ferrex_player_ui::domains::ui::windows::focus_subscription(
                &state.windows,
            ),
            drain,
        ]);
    }
    if state.design_preview.is_some() {
        return crate::design_preview::subscription(state);
    }
    #[cfg(all(
        feature = "mpv-vulkan-composited",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    ))]
    if crate::app::smoke_harness::SmokeHarness::requested() {
        return Subscription::batch([
            // Keep fixture playback and window events, but never start the
            // normal metadata/library server subscriptions in local smoke runs.
            ferrex_player_ui::domains::player::messages::subscriptions::subscription(
                state,
            ),
            ferrex_player_ui::domains::ui::messages::subscriptions::subscription(state),
            iced::time::every(crate::app::smoke_harness::TICK_INTERVAL)
                .map(|_| DomainMessage::Tick),
        ]);
    }
    #[cfg(all(target_os = "linux", feature = "discovery-diagnostics"))]
    return Subscription::batch([
        ferrex_player_ui::subscriptions::subscription_with_controller(
            state,
            controller_active,
        ),
        crate::evaluation_transport::subscription(state),
    ]);
    #[cfg(not(all(target_os = "linux", feature = "discovery-diagnostics")))]
    ferrex_player_ui::subscriptions::subscription_with_controller(
        state,
        controller_active,
    )
}
