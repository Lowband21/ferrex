//! Who may watch from a source.

use super::{ALONG, Give, Parts, give, help, inline, middle, pane, top, why};
use crate::window::Window;
use ferrex_console::{
    desk::Message,
    origins::Origin,
    sources::viewers::{CHOICES, NOBODY, Who},
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, icon, paint::Paint, prose, segments, space, surface,
};
use iced::{
    Element, Length, Padding, Size,
    widget::{Column, column},
};

/// The words above the consequences.
const TITLE: &str = "What that means";

pub(super) fn view<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
    narrow: bool,
) -> Parts<'a, Message> {
    let sources = &desk.console.sources;
    let id = one.id;
    let top = move |kit: &Kit, wide| {
        let everybody = sources.is_for_everybody(one);
        let choices = segments(kit, CHOICES, &everybody, move |all| {
            Message::LetWatch(id, Who::Everybody(all))
        });
        let choices = surface(Paint::none(), choices.id("source:viewers"))
            .width(Length::Fill)
            .padding(Padding {
                top: kit.px(16.0),
                right: kit.px(space::EDGE),
                bottom: kit.px(16.0),
                left: kit.px(space::EDGE),
            });
        column![top(desk, kit, one, wide), choices].into()
    };
    let work = move |kit: &Kit, _: Size| {
        let people = desk.console.people.as_ref();
        let all = sources.viewers(one, people, desk.console.clock());
        let rows = all.into_iter().map(|one| {
            let person = icon(kit, Icon::User).ink(Ink::Dim);
            let who = Who::Account(one.id, !one.may);
            give(
                kit,
                Give {
                    id: format!("viewer:{}", one.id),
                    name: one.name,
                    note: one.note,
                    aside: String::new(),
                    picture: Some(person.into()),
                    on: one.may,
                    turn: Some(Message::LetWatch(id, who)),
                },
            )
        });
        let nobody = sources
            .is_for_nobody(one)
            .then(|| help(kit, NOBODY, Ink::Attention));
        let more =
            narrow.then(|| inline(kit, TITLE, meaning(desk, kit, one), None));
        Column::new().push(nobody).extend(rows).push(more).into()
    };
    let main = middle(desk, kit, top, work, None);
    let along =
        (!narrow).then(|| pane(kit, TITLE, meaning(desk, kit, one), None));
    Parts::new(main).inspector(ALONG, along)
}

fn meaning<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &Origin,
) -> Element<'a, Message> {
    let parts = desk.console.sources.meaning(one).into_iter();
    let parts = parts.map(|(title, text)| {
        why(kit, title, prose(kit, text, Type::Small, Ink::Soft))
    });
    Column::with_children(parts).into()
}
