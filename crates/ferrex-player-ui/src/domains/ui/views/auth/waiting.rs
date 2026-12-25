//! A short wait in which nobody can do anything.

use super::parts::{kit, mark};
use crate::{
    common::messages::DomainMessage, connection::ConnectingStep, state::State,
};
use ferrex_player_kit::{
    Ink, Type, label, notice::working, paint::Paint, space, surface,
};
use iced::{
    Alignment, Element,
    widget::{Column, Row},
};

pub(crate) fn people(state: &State) -> Element<'_, DomainMessage> {
    waiting(state, "Loading profiles…")
}

pub(crate) fn connecting(state: &State) -> Element<'_, DomainMessage> {
    let words = match state.connection.connecting_step {
        Some(ConnectingStep::StoredSession) => "Reading saved sign-in…",
        Some(ConnectingStep::Server) => "Contacting server…",
        Some(ConnectingStep::Account) => "Checking your account…",
        Some(ConnectingStep::Renew) => "Renewing sign-in…",
        Some(ConnectingStep::Access) => "Checking library access…",
        None => "Connecting…",
    };
    waiting(state, words)
}

fn waiting<'a>(state: &'a State, words: &'a str) -> Element<'a, DomainMessage> {
    let kit = kit(state);
    let brand = Row::new()
        .push(mark(&kit, 44.0))
        .push(label(&kit, "Ferrex").size(Type::Statement).strong())
        .spacing(kit.px(14.0))
        .align_y(Alignment::Center);
    let words = Row::new()
        .push(working(&kit))
        .push(label(&kit, words).ink(Ink::Soft))
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    let content = Column::new()
        .push(brand)
        .push(words)
        .spacing(kit.px(space::WIDE))
        .align_x(Alignment::Center);
    surface(Paint::none(), content)
        .fill()
        .center()
        .padding(kit.px(space::GAP))
        .into()
}
