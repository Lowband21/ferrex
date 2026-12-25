use crate::{
    domains::ui::{messages::UiMessage, shell_ui::UiShellMessage},
    state::State,
};
use ferrex_player_kit::{action, loading};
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
    let kit = &state.domains.ui.state.size_provider.kit();
    loading(kit, "Opening the video", "The player starts in a moment.")
        .action(
            action(kit, "Cancel")
                .id("playback-cancel")
                .on_press(UiShellMessage::NavigateBack.into()),
        )
        .into()
}
