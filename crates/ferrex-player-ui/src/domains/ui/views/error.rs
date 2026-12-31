use crate::{
    common::messages::DomainMessage,
    domains::{
        player::messages::PlayerMessage,
        ui::{shell_ui::UiShellMessage, views::tenfoot},
    },
    state::State,
};
use ferrex_player_kit::{
    Ink, Kit, Type, action, color::mix, failed, height, icon, label, prose,
    space, tone, word,
};
use ferrex_player_playback::state::Offer;
use iced::{
    Alignment, Border, Element, Length,
    widget::{button, column, container, row},
};
use lucide_icons::Icon;

const HEADING: &str = "This title did not play";

fn back() -> DomainMessage {
    DomainMessage::Ui(UiShellMessage::NavigateBack.into())
}

/// What a viewer can use of what went wrong.
fn why(message: &str) -> &str {
    if message.trim().is_empty() || message.contains("://") {
        "Go back to the title to try again."
    } else {
        message
    }
}

/// The page for television: that of the desktop at the size of a title's page.
/// The remote control begins on what plays the title, and `leaves` says that
/// it went on to Back.
pub(crate) fn couch_video_error<'a>(
    state: &'a State,
    message: &'a str,
    leaves: bool,
) -> Element<'a, DomainMessage> {
    let kit = Kit::new(tenfoot::unit(state));
    let command = move |name: String, lead: bool, focused: bool, message| {
        let (fill, ink) = if lead {
            (word::lead(), Ink::OnLead)
        } else {
            (tone::selected(), Ink::Text)
        };
        button(
            container(label(&kit, name).medium().ink(ink))
                .center_y(Length::Fill),
        )
        .height(kit.px(height::CONTROL))
        .padding([0.0, kit.px(16.0)])
        .on_press(message)
        .style(move |_, status| button::Style {
            background: Some(
                match status {
                    button::Status::Hovered => mix(fill, word::text(), 0.12),
                    _ => fill,
                }
                .into(),
            ),
            border: Border {
                color: word::text(),
                width: if focused { kit.px(1.5) } else { 0.0 },
                ..Default::default()
            },
            ..Default::default()
        })
    };
    let offer = state.domains.player.state.offer();
    let stays = offer.is_some() && !leaves;
    let offer = offer.map(|offer| {
        let play = DomainMessage::Player(PlayerMessage::PlayOffer);
        command(offer.label(), true, stays, play)
    });
    let words = column![
        icon(&kit, Icon::TriangleAlert)
            .size(26.0)
            .ink(Ink::Attention),
        label(&kit, HEADING).size(Type::Heading).strong(),
        prose(&kit, why(message), Type::Body, Ink::Soft).center(),
    ]
    .spacing(kit.px(space::SMALL))
    .align_x(Alignment::Center);
    let commands = row![]
        .push(offer)
        .push(command("Back".into(), false, !stays, back()))
        .spacing(kit.px(space::SMALL))
        .wrap();
    let page = column![words, commands]
        .spacing(kit.px(space::WIDE))
        .align_x(Alignment::Center)
        .max_width(kit.px(420.0));
    container(page)
        .center(Length::Fill)
        .padding(kit.px(space::WIDE))
        .style(|_| tone::canvas().into())
        .into()
}

pub(crate) fn desktop_video_error(
    sizes: &crate::infra::design_tokens::SizeProvider,
    message: &str,
    offer: Option<&Offer>,
) -> Element<'static, DomainMessage> {
    let kit = &sizes.kit();
    let offer = offer.map(|offer| {
        action(kit, offer.label())
            .lead()
            .id("playback-error-offer")
            .on_press(DomainMessage::Player(PlayerMessage::PlayOffer))
    });
    failed(kit, HEADING, why(message).to_owned())
        .action(offer)
        .action(
            action(kit, "Back")
                .id("playback-error-back")
                .on_press(back()),
        )
        .into()
}
