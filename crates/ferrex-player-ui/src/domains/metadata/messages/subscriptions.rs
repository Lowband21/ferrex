use crate::common::messages::DomainMessage;
use crate::state::State;
use iced::Subscription;
use std::sync::Arc;

/// Creates all metadata-related subscriptions
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    let mut subs =
        vec![crate::domains::ui::home_rows::runtime::image_subscription(
            state,
        )];

    // Runs while network actions are allowed, until it ends (D6).
    if state.is_authenticated
        && let Some(token) = state
            .connection
            .stream(crate::connection::Stream::ImageEvents)
        && let Some(scope) =
            crate::domains::library::startup::SessionScope::capture(state)
        && let Ok(fence) = state.companion_api.admin_session()
    {
        subs.push(super::image_events_subscription::image_events(
            state.api_service.base_url().to_owned(),
            Arc::clone(&state.api_service),
            scope,
            fence,
            token,
        ));
    }

    subs.push(
        super::image_loading_subscription::image_loading(
            state.image_service.authority_epoch(),
            Arc::clone(&state.api_service),
            state.server_url.clone(),
            Arc::clone(&state.image_receiver),
            state.disk_image_cache.clone(),
        )
        .map(DomainMessage::Metadata),
    );
    subs.push(
        super::image_cache_cleanup_subscription::image_cache_cleanup(
            Arc::clone(&state.image_service),
            state.disk_image_cache.clone(),
        )
        .map(DomainMessage::Metadata),
    );

    Subscription::batch(subs)
}
