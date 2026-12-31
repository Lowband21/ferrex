//! Root-level subscription composition

use crate::common::messages::DomainMessage;
use crate::state::State;
use iced::Subscription;

/// Composes all domain subscriptions into a single batch
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    subscription_with_controller(state, true)
}

/// Keep text events active while a platform menu temporarily owns controllers.
pub fn subscription_with_controller(
    state: &State,
    controller_active: bool,
) -> Subscription<DomainMessage> {
    #[cfg(any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ))]
    profiling::scope!("Application::Subscription::Total");

    let finding =
        crate::domains::ui::playback_ui::ordinary::finder::active(state);
    let subscriptions = vec![
        #[cfg(all(feature = "desktop-integration", target_os = "linux"))]
        crate::media_keys::subscription(state),
        crate::domains::ui::playback_ui::ordinary::finder::subscription(state),
        crate::domains::ui::catalog::subscription(state),
        crate::domains::player::cut::subscription(state),
        crate::domains::player::story::subscription(state),
        crate::remote::subscription(state),
        crate::domains::ui::windows::focus_subscription(&state.windows),
        if state.playback_runtime.operations.is_some() {
            iced::time::every(std::time::Duration::from_millis(250)).map(|_| DomainMessage::CompanionReceiverTick)
        } else { Subscription::none() },
        crate::infra::wallpaper::subscription(state),
        crate::domains::settings::shared_look::subscription(state),
        // The connection lifecycle's ticker and signals (D6)
        crate::connection::subscription(state),
        // Player domain subscriptions
        crate::domains::player::messages::subscriptions::subscription(state),
        // Library domain subscriptions
        crate::domains::library::subscriptions::subscription(state),
        // Metadata domain subscriptions
        crate::domains::metadata::messages::subscriptions::subscription(state),
        crate::domains::console::subscription(state),
        // Search domain subscriptions
        crate::domains::search::messages::subscriptions::subscription(state),
        // UI domain subscriptions
        crate::domains::ui::messages::subscriptions::subscription_with_keyboard(state,!finding),
        controller_active.then(|| crate::domains::ui::shell_ui::tenfoot::controller_binding(state)).flatten()
            .map(|binding| {
                crate::common::gamepad_transport::subscription()
                    .with(binding)
                    .map(|(binding, packet)| DomainMessage::Ui(
                        crate::domains::ui::shell_ui::UiShellMessage::TenFoot(
                            crate::domains::ui::shell_ui::tenfoot::Message::GamepadInput {
                                window: binding.window,
                                generation: binding.generation,
                                epoch: binding.epoch,
                                action: packet.action,
                                repeat: packet.repeat,
                            },
                        ).into(),
                    ))
            })
            .unwrap_or_else(Subscription::none),
        // Global focus traversal
        if finding || (state.domains.ui.state.collection_save.visible
            || crate::domains::ui::collections::authoring::browse_save_visible(
                state,
            ))
            || matches!(
                state.domains.ui.state.view,
                crate::domains::ui::types::ViewState::Search(_)
            )
            || (state.domains.search.state.presentation.is_overlay()
                && !state.interface_mode.is_tenfoot()
                && !state.domains.search.state.results.is_empty())
        {
            Subscription::none()
        } else {
            crate::common::focus::subscription().map(DomainMessage::Focus)
        },
    ];

    Subscription::batch(subscriptions)
}
