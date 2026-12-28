//! The page of the settings for videos of one's own: adding them, looking for
//! new ones, and choosing who else may watch.

use super::*;
use crate::domains::ui::views::settings::scrolls;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, bar, chips, dialog,
    dialog::Dialog,
    empty, entry, failed, field, footer, label, loading, notice,
    paint::{Edges, Paint, Side},
    panel, prose, scroll, space, statement, surface, switch, tone,
};
use iced::{
    Alignment, Element, Length, Padding,
    widget::{Column, Row, row},
};

/// For those who have videos of their own, or may add some. While the page is
/// open it stays in the menu, whatever the server says about them.
pub(crate) fn has_page(state: &State) -> bool {
    on_page(state) || may_create(state) || own(state).next().is_some()
}

/// The libraries of one's own.
pub(crate) fn page<'a>(state: &'a State, kit: &Kit) -> Element<'a, UiMessage> {
    let Some(s) = active(state) else {
        return panel(unnamed(state, kit)).into();
    };
    let free = !s.occupied();
    let add = can_create(state).then(|| {
        action(kit, "Add videos")
            .icon(Icon::Plus)
            .id("personal-add")
            .on_press_maybe(free.then(|| s.click(Action::New)))
    });
    if own(state).next().is_none() {
        let words = "Add a folder of recordings that is on the server. Only \
                     you see them until you share them.";
        let page = empty(kit, Icon::Video, "No videos of your own yet", words);
        return panel(page.action(add.map(|add| add.lead()))).into();
    }
    let title = statement(kit, "Personal videos")
        .note("Only you see them until you share them", Ink::Dim);
    let title = match add {
        Some(add) => title.trail(add),
        None => title,
    };
    let chosen = s.selected().filter(|_| s.managing);
    let rows = own(state).enumerate().map(|(index, folder)| {
        let open = chosen.is_some_and(|chosen| chosen.id == folder.id);
        let press = if open {
            Action::Back
        } else {
            Action::People(folder.id.clone())
        };
        let row = entry(kit, folder.name.as_str())
            .icon(Icon::Video)
            .selected(open)
            .id(format!("personal-library:{}", folder.id));
        let row = if free {
            row.on_press(s.click(press))
        } else {
            row
        };
        let row = if index == 0 { row.first() } else { row };
        row.into()
    });
    let rows = Column::with_children(rows);
    scrolls(state, kit, Column::new().push(title).push(rows))
}

/// What stands here while the server has not named the libraries.
fn unnamed<'a>(state: &'a State, kit: &Kit) -> notice::State<'a, UiMessage> {
    let s = state.catalog.surface.as_ref().filter(|s| s.attached(state));
    if let Some((s, why)) = s.and_then(|s| Some((s, s.notice.as_deref()?))) {
        let again = action(kit, "Try again")
            .id("personal-again")
            .on_press(s.click(Action::Refresh));
        return failed(kit, "Your videos could not be read", why).action(again);
    }
    if state.connection.network_actions() {
        loading(kit, "Asking the server", "Your videos are on their way.")
    } else {
        let words = "Your videos come back as soon as it answers.";
        loading(kit, "Waiting for the server", words)
    }
}

/// Why the server did not name the libraries.
pub(super) fn unread(failure: HistoryFailure) -> &'static str {
    match failure {
        HistoryFailure::Unavailable => {
            "The server is busy or did not answer in time."
        }
        HistoryFailure::Unsupported | HistoryFailure::Protocol => {
            "This app does not understand the answer of the server. One of \
             them may need an update."
        }
        _ => "The server refused. What you may see could have changed.",
    }
}

/// The chosen library: what a search for new videos found, and who may watch.
/// With it goes the message that closes it.
pub(crate) fn details<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<(Element<'a, UiMessage>, UiMessage)> {
    let s = active(state).filter(|s| on_page(state) && s.managing)?;
    let folder = s.selected()?;
    let shares = matches!(s.nav.visit().route, CatalogRoute::Sharing { .. });
    let notice = if s.busy && !shares {
        Some("Ferrex looks through the folders. This can take a while.")
    } else {
        s.notice.as_deref()
    };
    let notice = notice.map(|notice| {
        let words = prose(kit, notice, Type::Small, Ink::Soft);
        let below = Padding::ZERO.bottom(kit.px(space::GAP));
        surface(Paint::none(), words).padding(below)
    });

    let name = field::text(kit, &s.query)
        .placeholder("Exact user name")
        .icon(Icon::Search)
        .id("personal-find");
    let name = if shares {
        let token = s.token();
        name.on_input(move |name| {
            let name = Action::Username(name);
            UiMessage::Catalog(Message::Click(token, name))
        })
        .on_submit(s.click(Action::Find))
    } else {
        name
    };
    let find = action(kit, "Find")
        .busy(shares && s.busy && !s.changing)
        .on_press_maybe(
            (shares && !s.occupied()).then(|| s.click(Action::Find)),
        );
    let find = Row::new()
        .push(name)
        .push(find)
        .spacing(kit.px(space::SMALL));
    let nobody =
        nobody(s).map(|words| prose(kit, words, Type::Small, Ink::Dim));
    let people = s.people.iter().map(|person| one(kit, s, person));
    let words = "Whoever you choose may watch everything in it.";
    let content = Column::new()
        .push(label(kit, "Who may watch").strong())
        .push(prose(kit, words, Type::Small, Ink::Dim))
        .push(find)
        .push(nobody)
        .push(Column::with_children(people))
        .push(pages(kit, s))
        .spacing(kit.px(space::GAP));
    // The notice has its place when there is none too, so that the page
    // keeps the keyboard.
    let content = Column::new().push(Column::new().push(notice)).push(content);
    let content = surface(Paint::none(), content)
        .padding(kit.pad(16.0, space::EDGE))
        .width(Length::Fill);

    let look = (s.controls.scan
        && state.permission_checker().can_scan_libraries())
    .then(|| {
        action(kit, "Look for new videos")
            .icon(Icon::RefreshCw)
            .busy(s.busy && !shares)
            .id("personal-scan")
            .on_press_maybe(
                (!s.busy).then(|| s.click(Action::Scan(folder.id.clone()))),
            )
    });
    let all = Column::new()
        .push(bar(kit, folder.name.as_str()))
        .push(scroll(kit, content))
        .push(look.map(|look| footer(kit, [look])));
    let all = surface(Paint::fill(tone::raised()), all).fill();
    Some((all.into(), s.click(Action::Back)))
}

/// What stands in place of people when the server knows of none.
fn nobody(s: &Surface) -> Option<String> {
    let none = s.answered && !s.busy && s.people.is_empty();
    none.then(|| match s.asked.as_str() {
        "" => "Nobody else may watch yet. Enter the exact user name of \
               somebody."
            .to_owned(),
        name => {
            format!("Nobody else on this server has the user name “{name}”.")
        }
    })
}

/// Somebody else on this server, and whether they may watch.
fn one<'a>(
    kit: &Kit,
    s: &Surface,
    person: &'a CatalogRecipient,
) -> Element<'a, UiMessage> {
    let turn = s.click(Action::Share(person.clone()));
    let may = person.shared || person.eligible;
    let turn = switch(kit, person.shared, move |_| turn.clone())
        .disabled(s.busy || !may)
        .id(format!("personal-share:{}", person.account_id));
    let remark = (!person.eligible).then(|| {
        let words = "The rules for this account do not allow it";
        label(kit, words).size(Type::Fine).ink(Ink::Dim).fill()
    });
    let name = Column::new()
        .push(label(kit, person.username.as_str()).fill())
        .push(remark)
        .width(Length::Fill);
    let line = Row::new()
        .push(name)
        .push(turn)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    surface(Paint::none(), line)
        .padding(kit.pad(10.0, 0.0))
        .width(Length::Fill)
        .edge(Side::Bottom, tone::seam())
        .into()
}

/// The way through a list that is longer than one answer.
fn pages<'a>(kit: &Kit, s: &Surface) -> Option<Element<'a, UiMessage>> {
    let (back, on) = (s.previous.len() > 1, s.next.is_some());
    (back || on).then(|| {
        let step = |word, sign, there: bool, step: Action| {
            let press = (there && !s.busy).then(|| s.click(step));
            action(kit, word).bare().icon(sign).on_press_maybe(press)
        };
        row![
            step("Earlier", Icon::ArrowLeft, back, Action::Previous),
            step("More", Icon::ArrowRight, on, Action::Next),
        ]
        .into()
    })
}

/// The question for a new library: its name and its folders on the server.
pub(crate) fn new_library<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Dialog<'a, UiMessage>> {
    let s = active(state).filter(|s| can_create(state) && s.creating())?;
    let token = s.token();
    let send = move |action| UiMessage::Catalog(Message::Click(token, action));
    let name = field::text(kit, &s.name)
        .placeholder("Family videos")
        .id("personal-name")
        .on_input(move |name| send(Action::Name(name)));
    let chosen = (!s.roots.is_empty()).then(|| {
        let chosen = chips(kit, &s.roots).on_remove(move |index| {
            let root = s.roots.get(index).cloned().unwrap_or_default();
            send(Action::Choose(root))
        });
        field::named(kit, "Chosen folders", chosen)
    });

    let up = s.parent.rsplit_once('/').map_or("", |(above, _)| above);
    let up = action(kit, "Up").icon(Icon::CornerLeftUp).on_press_maybe(
        (!s.parent.is_empty() && !s.busy)
            .then(|| s.click(Action::Parent(up.into()))),
    );
    let here = if s.parent.is_empty() {
        "Videos on the server"
    } else {
        s.parent.as_str()
    };
    let nothing = (s.sources.is_empty() && !s.busy).then(|| {
        let words =
            prose(kit, "There are no folders in here.", Type::Small, Ink::Dim);
        surface(Paint::none(), words).padding(kit.px(space::EDGE))
    });
    let sources = s.sources.iter().map(|source| folder(kit, s, source));
    let list = Column::new()
        .push(bar(kit, here).action(up))
        .push(nothing)
        .push(Column::with_children(sources));
    let frame =
        Paint::fill(tone::panel()).edges(Edges::all(tone::seam_strong()));
    let list = surface(frame, list).padding(1.0).width(Length::Fill);
    let list = Column::new()
        .push(list)
        .push(pages(kit, s))
        .spacing(kit.px(space::SMALL));

    let cancel = s.click(Action::Back);
    let form = dialog(kit, "Add personal videos", cancel.clone())
        .say(
            "Choose the folders with your recordings. Ferrex reads them where \
             they are and changes nothing in them.",
        )
        .push(field::named(kit, "Name", name))
        .push(field::named(kit, "Folders", list));
    let form = match chosen {
        Some(chosen) => form.push(chosen),
        None => form,
    };
    let add = action(kit, "Add videos")
        .lead()
        .busy(s.registering)
        .id("personal-add-chosen")
        .on_press_maybe(can_submit(state).then(|| s.click(Action::Register)));
    Some(
        form.problem(s.notice.as_deref())
            .action(action(kit, "Cancel").on_press(cancel))
            .action(add)
            .starts_on("personal-name")
            .width(540.0),
    )
}

/// A folder on the server that can be opened, and chosen if no other library
/// has it.
fn folder<'a>(
    kit: &Kit,
    s: &Surface,
    source: &'a CatalogSource,
) -> Element<'a, UiMessage> {
    let path = s.path(&source.name);
    let picked = s.roots.contains(&path);
    let word = match (picked, source.selectable) {
        (true, _) => "Chosen",
        (false, true) => "Choose",
        (false, false) => "In use",
    };
    let free = !s.busy && !picked && source.selectable;
    let choose = action(kit, word)
        .id(format!("personal-choose:{path}"))
        .on_press_maybe(free.then(|| s.click(Action::Choose(path.clone()))));
    let row = entry(kit, source.name.as_str())
        .icon(Icon::Folder)
        .id(format!("personal-open:{path}"))
        .on_press(s.click(Action::Parent(path)));
    Row::new()
        .push(row)
        .push(surface(Paint::none(), choose).padding(kit.pad(0.0, 10.0)))
        .align_y(Alignment::Center)
        .into()
}

/// What a search for new videos found, in words.
pub(super) fn said(report: &ScanReport) -> String {
    let count = |count: u64, one: &str, more: &str| match count {
        0 => String::new(),
        1 => format!(" One {one}."),
        count => format!(" {count} {more}."),
    };
    let new = match report.published {
        0 => "Nothing is new.".to_owned(),
        1 => "One video is new or changed.".to_owned(),
        count => format!("{count} videos are new or changed."),
    };
    let gone = count(report.unavailable, "is gone", "are gone");
    let unread = report.quarantined + report.warnings;
    let unread = count(unread, "could not be read", "could not be read");
    format!("{new}{gone}{unread}")
}

#[cfg(test)]
mod tests;
