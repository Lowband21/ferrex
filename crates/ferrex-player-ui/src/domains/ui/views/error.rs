use crate::{
    common::ui_utils::icon_text,
    domains::ui::{messages::UiMessage, shell_ui::UiShellMessage, theme},
};
use ferrex_player_kit::{action, failed, word};
use iced::{
    Element, Length,
    widget::{Space, button, column, container, row, text},
};
use lucide_icons::Icon;

pub fn view_video_error(error_message: &str) -> Element<'_, UiMessage> {
    let mut content = column![].spacing(20).align_x(iced::Alignment::Center);

    // Back button
    content = content.push(
        container(
            button(
                row![icon_text(Icon::ArrowLeft), text(" Back")]
                    .spacing(5)
                    .align_y(iced::Alignment::Center),
            )
            .on_press(UiShellMessage::NavigateBack.into())
            .style(theme::Button::Secondary.style()),
        )
        .padding(20),
    );

    content = content.push(Space::new().height(Length::Fill));

    // Error message
    content = content.push(
        column![
            text("Video Error").size(24).color(word::danger()),
            Space::new().height(20),
            container(text(error_message).size(16).color(word::danger()))
                .width(Length::Fixed(600.0))
                .align_x(iced::alignment::Horizontal::Center),
            Space::new().height(40),
            button("Back")
                .on_press(UiShellMessage::NavigateBack.into())
                .style(theme::Button::Primary.style()),
        ]
        .align_x(iced::Alignment::Center),
    );

    content = content.push(Space::new().height(Length::Fill));

    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(iced::alignment::Horizontal::Center)
        .align_y(iced::alignment::Vertical::Center)
        .style(theme::Container::Default.style())
        .into()
}

pub(crate) fn desktop_video_error(
    sizes: &crate::infra::design_tokens::SizeProvider,
    message: &str,
) -> Element<'static, UiMessage> {
    let why = if message.trim().is_empty() || message.contains("://") {
        "Go back to the title to try again."
    } else {
        message
    };
    let kit = &sizes.kit();
    failed(kit, "This title did not play", why.to_owned())
        .action(
            action(kit, "Back")
                .id("playback-error-back")
                .on_press(UiShellMessage::NavigateBack.into()),
        )
        .into()
}
