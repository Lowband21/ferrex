//! The keyboard is an editor child. It never shares state with global Search.
use super::controls;
use crate::{
    common::messages::DomainMessage,
    domains::{
        search::keyboard::TenFootKeyboardKey as K,
        ui::channels::{
            authoring::personal::PresentationContext,
            keypad::{Input, Key, Kind},
        },
    },
};
use iced::{
    Element, Length,
    widget::{Id, column, container, row, scrollable},
};
use uuid::Uuid;

pub(in crate::domains::ui) fn view<'a>(
    c: PresentationContext<'a>,
    input: &'a Input,
    submit: impl Fn(Uuid, Key) -> DomainMessage + Copy + 'a,
) -> Element<'a, DomainMessage> {
    let send = move |key| submit(input.id, key);
    let accept = match input.kind {
        Kind::Search => "Search",
        Kind::Name => "Use name",
        Kind::Text => "Use text",
        _ => "Use value",
    };
    let button = |id: String, label: String, key: Key, selected: bool| {
        controls::domain_action(
            c,
            Id::from(format!("channel-entry:{id}")),
            label,
            Some(send(key)),
            selected,
        )
    };
    let mut body = column![
        c.muted(input.title, 23.),
        container(c.label(format!("{}│", input.text), 32.))
            .padding(c.scale(14.))
            .width(Length::Fill)
            .style(move |_| c.palette.panel(c.palette.raised)),
    ]
    .spacing(c.scale(14.));
    if input.numeric() {
        for (r, keys) in ["12345", "67890"].into_iter().enumerate() {
            let mut line = row![].spacing(c.scale(10.));
            for (col, ch) in keys.chars().enumerate() {
                line = line.push(button(
                    format!("{r}:{col}"),
                    ch.to_string(),
                    Key::Press(K::Character(ch)),
                    false,
                ));
            }
            body = body.push(line);
        }
        let mut actions = row![].spacing(c.scale(10.));
        if input.kind == Kind::Minutes {
            actions = actions.push(button(
                "decimal".into(),
                ".".into(),
                Key::Press(K::Character('.')),
                false,
            ));
        }
        body = body.push(
            actions
                .push(button(
                    "backspace".into(),
                    "⌫ Back".into(),
                    Key::Press(K::Backspace),
                    false,
                ))
                .push(button(
                    "clear".into(),
                    "Clear".into(),
                    Key::Press(K::Clear),
                    false,
                ))
                .push(button(
                    "apply".into(),
                    accept.into(),
                    Key::Press(K::Search),
                    true,
                ))
                .push(button(
                    "cancel".into(),
                    "Cancel".into(),
                    Key::Press(K::Done),
                    false,
                ))
                .wrap(),
        );
    } else {
        let keyboard =
            crate::domains::ui::views::tenfoot::search::keyboard::render(
                c.root,
                |row, col| Id::from(format!("channel-entry:{row}:{col}")),
                move |key| {
                    let label = match key {
                        K::Character(ch) => input.letter(ch).to_string(),
                        K::Done => "Cancel".into(),
                        K::Search => accept.into(),
                        _ => key.label(),
                    };
                    (label, send(Key::Press(key)), key == K::Search)
                },
            );
        let mut symbols = row![button(
            "case".into(),
            if input.upper { "abc" } else { "ABC" }.into(),
            Key::Shift,
            false
        )]
        .spacing(c.scale(10.));
        for ch in ['&', '-', '\'', '.', ':', '!', '?'] {
            symbols = symbols.push(button(
                format!("symbol-{ch}"),
                ch.to_string(),
                Key::Press(K::Character(ch)),
                false,
            ));
        }
        body = body.push(keyboard).push(symbols.wrap());
    }
    container(scrollable(body).id("channel-entry-scroll"))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(c.scale(24.))
        .style(move |_| c.palette.panel(c.palette.background))
        .into()
}
