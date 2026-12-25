//! What fits what somebody typed into the search at the top.

use super::{Parts, settings, sign};
use crate::window::Window;
use ferrex_console::desk::Message;
use ferrex_player_kit::{
    Icon, Ink, Kit, above, bar, empty, entry, panel, scroll,
};
use iced::{
    Element,
    widget::{Column, column},
};

/// More would not be read.
const MOST: usize = 40;

pub(crate) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let pages: Vec<Element<'a, Message>> = desk
        .found_pages()
        .map(|page| {
            entry(kit, page.title())
                .icon(sign(page))
                .detail("Page", Ink::Dim)
                .on_press(Message::Open(page))
                .into()
        })
        .collect();
    let found = desk.console.settings.find(&desk.search);
    let count = found.len();
    let found = found.into_iter().take(MOST);
    let found: Vec<_> =
        found.map(|one| settings::row(desk, kit, one)).collect();
    if pages.is_empty() && found.is_empty() {
        let nothing = empty(
            kit,
            Icon::Search,
            "Nothing fits",
            "Try one word of what it does, or the name of a variable.",
        );
        return Parts::new(panel(nothing));
    }
    let note = match count {
        0 => String::new(),
        1 => "1 setting".into(),
        count => format!("{count} settings"),
    };
    let rows = Column::new().extend(pages).extend(found);
    let list = column![bar(kit, "Found").note(note), scroll(kit, rows)];
    let list = above(panel(list), settings::bar_of(desk, kit));
    let view = desk.console.settings.view();
    let all: Vec<_> = view.iter().flat_map(|view| &view.sections).collect();
    Parts::new(list)
        .inspector(settings::EXPLAINED, settings::details(desk, kit, &all))
}
