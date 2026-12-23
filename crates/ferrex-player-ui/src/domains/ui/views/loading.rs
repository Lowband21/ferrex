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
    #[cfg(not(feature = "unimplemented"))]
    let status = "Waiting for the player to start.";
    #[cfg(feature = "unimplemented")]
    let (status, cancel) = {
        use ferrex_core::player_prelude::TranscodingStatus;
        use iced::widget::{column, progress_bar};
        let progress = &state.domains.streaming.state.transcoding_status;
        let status = match progress {
            Some(TranscodingStatus::Pending) => "Preparing the video.",
            Some(TranscodingStatus::Queued) => {
                "Waiting for the server to process this video."
            }
            Some(TranscodingStatus::Processing { .. }) => {
                "The server is processing this video."
            }
            Some(TranscodingStatus::Completed) => "Starting playback.",
            Some(TranscodingStatus::Failed { .. }) => {
                "The server couldn’t prepare this video. Go back and try again."
            }
            Some(TranscodingStatus::Cancelled) => {
                "The server cancelled video preparation."
            }
            None if state.domains.streaming.state.using_hls => {
                "Preparing the stream. Quality will adjust to your connection."
            }
            None => "Connecting to the server.",
        };
        let cancel = if let Some(TranscodingStatus::Processing { progress }) =
            progress
        {
            column![
                progress_bar(0.0..=1.0, *progress).width(sizes.scale(240.)),
                cancel
            ]
            .spacing(sizes.spacing.md)
            .align_x(iced::Alignment::Center)
            .into()
        } else {
            cancel
        };
        (status, cancel)
    };
    status_panel(sizes, "Opening video…", status, Some(cancel))
}
