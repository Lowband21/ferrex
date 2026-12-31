//! What fits what somebody typed into the search at the top.

use super::{Parts, settings, sign};
use crate::window::Window;
use ferrex_console::{desk::Message, find::Find, libraries::Kind};
use ferrex_player_kit::{
    Icon, Ink, Kit, above, bar, entry, panel, scroll, statement,
};
use iced::{
    Element,
    widget::{Column, column},
};

/// More would not be read.
const MOST: usize = 40;

pub(crate) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let others = desk.found();
    let found = desk.console.settings.find(&desk.search);
    let count = found.len();
    let found = found.into_iter().take(MOST);
    let footer = settings::bar_of(desk, kit, found.clone());
    let found: Vec<_> =
        found.map(|one| settings::row(desk, kit, one)).collect();
    let nothing = (others.is_empty() && found.is_empty()).then(|| {
        statement(kit, "Nothing here has that name")
            .note(desk.finds_nothing(), Ink::Dim)
    });
    let note = match count {
        0 => String::new(),
        1 => "1 setting".into(),
        count => format!("{count} settings"),
    };
    let leads = |one: &Find| -> Element<'a, Message> {
        entry(kit, one.name())
            .icon(match one {
                Find::Page(page) => sign(*page),
                Find::Library(_, _, Kind::Films) => Icon::Film,
                Find::Broadcast
                | Find::Library(_, _, Kind::Series | Kind::Anime) => Icon::Tv,
                Find::Library(_, _, Kind::Music) => Icon::Library,
                Find::Person(..) => Icon::User,
                Find::Connection(..) => Icon::Plug,
                Find::Source(..) => Icon::Cloud,
                Find::Watched(_) => Icon::History,
                Find::Lines(_) => Icon::AlignLeft,
            })
            .detail(one.what(), Ink::Dim)
            .on_press(one.message())
            .into()
    };
    let elsewhere = desk.elsewhere();
    let more = !elsewhere.is_empty();
    let rows = Column::new()
        .push(nothing)
        .extend(others.iter().map(leads))
        .extend(found)
        .push(more.then(|| statement(kit, "Look for it elsewhere")))
        .extend(elsewhere.iter().map(leads));
    let list = column![bar(kit, "Found").note(note), scroll(kit, rows)];
    let list = above(panel(list), footer);
    let view = desk.console.settings.view();
    let all: Vec<_> = view.iter().flat_map(|view| &view.sections).collect();
    Parts::new(list)
        .inspector(settings::EXPLAINED, settings::details(desk, kit, &all))
}
