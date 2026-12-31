//! Live TV configuration in the native administrator console.
use super::Parts;
use crate::window::Window;
use ferrex_console::{
    broadcast::{Action, Line},
    desk::Message,
};
use ferrex_player_kit::{
    Ink, Kit, Type, action::action, field, prose, scroll, space, switch,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, Space},
};

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let gap = kit.px(space::GAP);
    let rows = desk.broadcast.lines().into_iter().enumerate().map(
        |(i, row)| -> Element<'a, Message> {
            match row {
                Line::Heading(words) => {
                    prose(kit, words, Type::Title, Ink::Text).into()
                }
                Line::Summary(values) => {
                    let lines = values.into_iter().map(|(key, value)| {
                        Row::new()
                            .push(
                                prose(kit, key, Type::Body, Ink::Soft)
                                    .width(Length::FillPortion(1)),
                            )
                            .push(
                                prose(kit, value, Type::Body, Ink::Text)
                                    .width(Length::FillPortion(3)),
                            )
                            .spacing(gap)
                            .width(Length::Fill)
                            .into()
                    });
                    Column::with_children(lines)
                        .spacing(kit.px(space::SMALL))
                        .into()
                }
                Line::Note(words) => {
                    prose(kit, words, Type::Body, Ink::Soft).into()
                }
                Line::Problem(words) => {
                    prose(kit, words, Type::Body, Ink::Attention).into()
                }
                Line::Buttons(list) => {
                    let mut actions = Row::new().spacing(gap);
                    for button in list {
                        let control =
                            action(kit, button.title).disabled(button.disabled);
                        let control = if button.danger {
                            control.danger()
                        } else if button.lead {
                            control.lead()
                        } else {
                            control
                        };
                        actions = actions.push(
                            control.on_press(Message::Broadcast(button.action)),
                        );
                    }
                    actions.wrap().into()
                }
                Line::Switch(words, on, edit) => {
                    let control = switch(kit, on, move |_| {
                        Message::Broadcast(edit.clone())
                    })
                    .id(format!("live-option-{i}"));
                    Row::new()
                        .push(prose(kit, words, Type::Body, Ink::Text))
                        .push(Space::new().width(Length::Fill))
                        .push(control)
                        .spacing(gap)
                        .align_y(Alignment::Center)
                        .into()
                }
                Line::Input(form, key) => {
                    let id = format!("live-{key:?}");
                    let input = if key.secret() {
                        field::secret(
                            kit,
                            form.get(key),
                            desk.revealed.as_deref() == Some(id.as_str()),
                            Message::Reveal(id.clone()),
                        )
                    } else {
                        field::text(kit, form.get(key))
                    };
                    let input = match form.field_problem(key) {
                        Some(problem) => input.problem(Some(problem)),
                        None => input,
                    };
                    let field = input
                        .id(id)
                        .placeholder(form.hint(key))
                        .on_input(move |text| {
                            Message::Broadcast(Action::Input(key, text))
                        });
                    field::named(kit, key.label(), field)
                }
            }
        },
    );
    let content = Column::with_children(rows)
        .width(Length::Fill)
        .max_width(kit.px(760.))
        .padding(kit.px(space::EDGE))
        .spacing(gap);
    Parts::new(scroll(kit, content))
}
