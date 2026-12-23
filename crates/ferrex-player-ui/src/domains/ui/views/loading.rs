use super::components::primitives::{recovery_action, status_panel};
use crate::{
    domains::ui::{messages::UiMessage, shell_ui::UiShellMessage},
    state::State,
};
use iced::Element;

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_loading_video<'a>(
    state: &'a State,
    _url: &'a str,
) -> Element<'a, UiMessage> {
    // A stream URL can include credentials. Keep the playback endpoint
    // out of the visible surface, including long waits and retries.
    let sizes = &state.domains.ui.state.size_provider;
    let cancel = recovery_action(
        sizes,
        "Cancel playback",
        UiMessage::from(UiShellMessage::NavigateBack),
        "playback-cancel",
    );
    status_panel(
        sizes,
        "Opening video…",
        "Waiting for the player to start.",
        Some(cancel),
    )
}
