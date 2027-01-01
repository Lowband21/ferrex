//! Everybody whose titles come from elsewhere, and everybody who gets some of
//! the ones here.

use super::{help, ink, sign};
use crate::window::Window;
use ferrex_console::{
    desk::{Message, Middle, Tab},
    sources::shown::Row,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, action, bar, entry,
    paint::{Paint, Side},
    panel, scroll, surface, tone,
};
use iced::{Element, Length, Padding, widget::Column};
use uuid::Uuid;

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let (sources, sharing) = (&desk.console.sources, &desk.console.sharing);
    let clock = desk.console.clock();
    // What the page is about. A new one has no number yet.
    let (source, share) = match desk.middle() {
        Middle::Connects(draft) => (Some(draft.id), None),
        Middle::Source(one) => (Some(Some(one.id)), None),
        Middle::Shares(draft) => (None, Some(draft.id)),
        Middle::Share(one) => (None, Some(Some(one.id))),
        Middle::Nothing(_) | Middle::First => (None, None),
    };
    let from = sources.all.iter().flatten().map(|one| Line {
        sign: sign(one.kind.sign()),
        id: one.id,
        name: one.name.as_str(),
        row: one.row(clock),
        on: source == Some(Some(one.id)),
        open: Message::OpenSource(one.id, Tab::Sources),
    });
    let to = sharing.all.iter().flatten().map(|one| Line {
        sign: Icon::Users,
        id: one.id,
        name: one.name.as_str(),
        row: one.row(clock),
        on: share == Some(Some(one.id)),
        open: Message::OpenShare(one.id, Tab::Shared),
    });
    let reads = |tab: Tab| desk.console.access.reads(tab.reads());
    let new_source = (source == Some(None)).then_some((
        Icon::Cloud,
        "New source",
        "Not connected yet",
    ));
    let new_share = (share == Some(None)).then_some((
        Icon::Users,
        "New share",
        "Not sent yet",
    ));
    let add = |word, id: &'static str, write| {
        action(kit, word).icon(Icon::Plus).id(id).on_press(write)
    };
    let sources = reads(Tab::Sources).then(|| {
        let add = add("Add", "sources:add", Message::WriteSource(None));
        Column::new()
            .push(bar(kit, "Sources").action(add))
            .extend(lines(kit, from, new_source, sources.trouble()))
    });
    let shares = reads(Tab::Shared).then(|| {
        let give = add("Share", "sources:share", Message::WriteShare(None));
        let all = Column::new()
            .push(bar(kit, "Shared with").action(give))
            .extend(lines(kit, to, new_share, sharing.trouble()));
        let all = surface(Paint::none(), all).width(Length::Fill);
        match sources.is_some() {
            true => all
                .padding(Padding::ZERO.top(1.0))
                .edge(Side::Top, tone::seam_strong()),
            false => all,
        }
    });
    panel(scroll(kit, Column::new().push(sources).push(shares))).into()
}

/// One of them.
struct Line<'a> {
    sign: Icon,
    id: Uuid,
    name: &'a str,
    row: Row,
    on: bool,
    open: Message,
}

/// All of a kind, and one that somebody writes at the moment.
fn lines<'a>(
    kit: &Kit,
    all: impl Iterator<Item = Line<'a>>,
    new: Option<(Icon, &'static str, &'static str)>,
    trouble: Option<&'a str>,
) -> Vec<Element<'a, Message>> {
    let mut lines: Vec<Element<'a, Message>> = Vec::new();
    for one in all {
        let Row {
            words,
            mood,
            aside,
            done,
        } = one.row;
        let line = entry(kit, one.name)
            .icon(one.sign)
            .detail(words, ink(mood))
            .whole()
            .progress(done.map(|done| done as f32))
            .selected(one.on)
            .id(format!("with:{}", one.id))
            .on_press(one.open);
        let line = match aside {
            Some((some, what)) => line.counted(some, what),
            None => line,
        };
        let is_first = lines.is_empty();
        lines.push(if is_first { line.first() } else { line }.into());
    }
    if let Some((sign, name, words)) = new {
        let line = entry(kit, name)
            .icon(sign)
            .detail(words, Ink::Dim)
            .selected(true);
        let is_first = lines.is_empty();
        lines.push(if is_first { line.first() } else { line }.into());
    }
    match trouble {
        Some(why) => lines.push(help(kit, why, Ink::Attention)),
        None if lines.is_empty() => {
            lines.push(help(kit, "None yet", Ink::Dim));
        }
        None => {}
    }
    lines
}
