use crate::{
    common::{messages::DomainMessage, ui_utils::icon_text},
    domains::{
        player::messages::PlayerMessage,
        ui::{shell_ui::UiShellMessage, theme},
    },
};
use ferrex_player_kit::{action, failed, word};
use ferrex_player_playback::{state::Offer, theme::accent};
use iced::{
    Border, Element, Length,
    widget::{Space, button, column, container, row, text},
};
use lucide_icons::Icon;

fn back() -> DomainMessage {
    DomainMessage::Ui(UiShellMessage::NavigateBack.into())
}

/// The television layout. OK on the remote control takes the offer, and Back
/// leaves as always.
pub fn view_video_error<'a>(
    error_message: &'a str,
    offer: Option<&Offer>,
) -> Element<'a, DomainMessage> {
    let mut content = column![].spacing(20).align_x(iced::Alignment::Center);
    let leave = match offer {
        Some(_) => theme::Button::Secondary,
        None => theme::Button::Primary,
    };
    let offer = offer.map(|offer| {
        button(text(offer.label()))
            .on_press(DomainMessage::Player(PlayerMessage::PlayOffer))
            .style(|look, status| button::Style {
                border: Border {
                    color: accent(),
                    width: 3.0,
                    ..Border::default()
                },
                ..theme::Button::Primary.style()(look, status)
            })
    });

    // Back button
    content = content.push(
        container(
            button(
                row![icon_text(Icon::ArrowLeft), text(" Back")]
                    .spacing(5)
                    .align_y(iced::Alignment::Center),
            )
            .on_press(back())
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
            column![]
                .push(offer)
                .push(button("Back").on_press(back()).style(leave.style()))
                .spacing(16)
                .align_x(iced::Alignment::Center),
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
    offer: Option<&Offer>,
) -> Element<'static, DomainMessage> {
    let why = if message.trim().is_empty() || message.contains("://") {
        "Go back to the title to try again."
    } else {
        message
    };
    let kit = &sizes.kit();
    let offer = offer.map(|offer| {
        action(kit, offer.label())
            .lead()
            .id("playback-error-offer")
            .on_press(DomainMessage::Player(PlayerMessage::PlayOffer))
    });
    failed(kit, "This title did not play", why.to_owned())
        .action(offer)
        .action(
            action(kit, "Back")
                .id("playback-error-back")
                .on_press(back()),
        )
        .into()
}
