//! Root-level subscription composition

use crate::common::messages::DomainMessage;
use crate::state::State;
use iced::Subscription;

/// Composes all domain subscriptions into a single batch
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    #[cfg(any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ))]
    profiling::scope!("Application::Subscription::Total");

    let subscriptions = vec![
        crate::domains::settings::sections::theme::background::subscription(
            state,
        ),
        // Auth domain subscriptions
        crate::domains::auth::subscriptions::subscription(state),
        // Player domain subscriptions
        crate::domains::player::messages::subscriptions::subscription(state),
        // Library domain subscriptions
        crate::domains::library::messages::subscriptions::subscription(state),
        // Metadata domain subscriptions
        crate::domains::metadata::messages::subscriptions::subscription(state),
        // Search domain subscriptions
        crate::domains::search::messages::subscriptions::subscription(state),
        // UI domain subscriptions
        crate::domains::ui::messages::subscriptions::subscription(state),
        // Global focus traversal
        if (state.domains.ui.state.collection_save.visible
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
