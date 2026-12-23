//! A short, non-interactive wait. Recovery and sign-in have their own views.
use super::components::auth_container;
use crate::{
    common::{messages::DomainMessage, ui_utils::lucide_font},
    connection::ConnectingStep,
    domains::ui::theme::{self, MediaServerTheme},
    infra::design_tokens::surfaces::SurfaceTokens,
    state::State,
};
use iced::{
    Alignment, Border, Element, Font, Length,
    widget::{Space, column, container, row, text},
};

pub fn view_loading_users(state: &State) -> Element<'_, DomainMessage> {
    view_waiting(state, "Loading profiles…")
}

pub fn view_connecting(state: &State) -> Element<'_, DomainMessage> {
    let label = match state.connection.connecting_step {
        Some(ConnectingStep::StoredSession) => "Reading saved sign-in…",
        Some(ConnectingStep::Server) => "Contacting server…",
        Some(ConnectingStep::Account) => "Checking your account…",
        Some(ConnectingStep::Renew) => "Renewing sign-in…",
        Some(ConnectingStep::Access) => "Checking library access…",
        None => "Connecting…",
    };
    view_waiting(state, label)
}

fn view_waiting<'a>(
    state: &'a State,
    label: &'a str,
) -> Element<'a, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let tokens = SurfaceTokens::from_sizes(sizes);
    let accent = theme::design_accent();
    let ink = tokens.primary(MediaServerTheme::TEXT_PRIMARY);
    let secondary = tokens.secondary(MediaServerTheme::TEXT_SECONDARY);
    let panel = tokens.surface(MediaServerTheme::BACKGROUND_DARK);
    let compact = state.window_size.height < sizes.scale(280.)
        || state.window_size.width < sizes.scale(350.);
    let mark = container(
        text(lucide_icons::Icon::Play.unicode())
            .font(lucide_font())
            .size(sizes.font.title)
            .color(ink),
    )
    .center_x(sizes.scale(54.))
    .center_y(sizes.scale(44.))
    .style(move |_| container::Style {
        background: Some(panel.into()),
        border: Border {
            width: sizes.scale(3.),
            radius: sizes.scale(12.).into(),
            color: accent,
        },
        ..Default::default()
    });
    let brand = row![
        mark,
        text("Ferrex")
            .size(sizes.font.display)
            .font(Font {
                weight: iced::font::Weight::Bold,
                ..Font::DEFAULT
            })
            .color(ink)
    ]
    .spacing(sizes.scale(14.))
    .align_y(Alignment::Center);
    let mut body = column![].align_x(Alignment::Center).width(Length::Fill);
    if !compact {
        body = body.push(brand).push(Space::new().height(sizes.scale(20.)));
    }
    body = body.push(
        text(label)
            .size(sizes.font.body_lg)
            .color(secondary)
            .align_x(iced::alignment::Horizontal::Center),
    );
    auth_container(body, sizes).into()
}
