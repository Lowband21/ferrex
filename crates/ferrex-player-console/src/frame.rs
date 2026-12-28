//! What stays while the pages change: the header, the sections, and the strip
//! with the log.

use crate::pages::{self, Parts};
use crate::window::{Message, Window};
use ferrex_console::{
    clock::Clock,
    console::Notice,
    desk::{Message as Do, Subject},
    log,
    page::Page,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Room, action, cell, dialog, field, foot, header, height,
    icon, label, over,
    paint::{Paint, Side},
    rail, section, space, surface, tone,
    workbench::{STRIP, workbench},
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, responsive},
};

pub(crate) fn view<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let kit = *kit;
    responsive(move |size| bench(desk, &kit, Room::new(&kit, size))).into()
}

fn bench<'a>(desk: &'a Window, kit: &Kit, room: Room) -> Element<'a, Message> {
    let (
        name,
        Parts {
            main,
            list,
            inspector,
        },
    ) = pages::view(desk, kit, room);
    let notices = desk.console.notices().iter().map(|one| notice(kit, one));
    let head = Column::new()
        .push(top(desk, kit, room))
        .push(lost(desk, kit))
        .extend(notices);
    let head = Element::from(head).map(Message::Desk);
    let mut bench =
        workbench(kit, room, &desk.panes, Message::Moved, name, main)
            .header(head)
            .rail(sections(desk, kit));
    if desk.console.access.reads(log::LOG) {
        let log = pages::log::strip(desk, kit).map(Message::Desk);
        bench = bench.strip(bottom(desk, kit), log);
    }
    if let Some((seam, list)) = list {
        bench = bench.list(seam, list);
    }
    // What nobody asked for must not lie over the work.
    let covers = room.sheet && desk.explains_unasked();
    if let Some((seam, details)) = inspector.filter(|_| !covers) {
        // The button drops what somebody typed there, but a key does not.
        bench = bench
            .inspector(seam, details, Message::Desk(Do::Close))
            .on_escape(Message::Desk(Do::Shut));
    }
    let question = desk.question.as_ref().map(|question| {
        dialog(kit, question.title(), Message::Desk(Do::No))
            .say(question.consequence())
            .action(
                action(kit, "Cancel")
                    .id("question:no")
                    .on_press(Message::Desk(Do::No)),
            )
            .action(
                action(kit, question.yes())
                    .danger()
                    .on_press(Message::Desk(Do::Yes)),
            )
            // Whoever presses Enter twice has not said yes.
            .starts_on("question:no")
    });
    over(bench, question)
}

fn top<'a>(desk: &'a Window, kit: &Kit, room: Room) -> Element<'a, Do> {
    let needs = desk.alarms();
    let version = desk.console.health.as_ref().map(|one| one.version.as_str());
    let server = cell(kit, desk.place.server.as_str())
        .strong()
        .selected(true);
    let server = match version {
        Some(version) if !room.signs => server.note(version, Ink::Dim),
        _ => server,
    };
    let search = field::search(kit, &desk.search, desk.finds())
        .id("console:search")
        .shortcut("Ctrl K")
        .on_input(Do::Search);
    let alarm = (needs > 0).then(|| {
        cell(kit, needs.to_string())
            .icon(Icon::TriangleAlert)
            .ink(Ink::Attention)
            .strong()
            .on_press(Do::Open(Page::Overview))
    });
    let person = (!room.stacked && !desk.place.person.is_empty())
        .then(|| cell(kit, desk.place.person.as_str()));
    header(
        kit,
        [
            cell(kit, "Ferrex")
                .icon(Icon::ChevronLeft)
                .on_press(Do::Leave),
            server,
        ],
        search,
        alarm.into_iter().chain(person),
    )
}

/// What was known stays on the page, so it has to say how old that is.
fn lost<'a>(desk: &Window, kit: &Kit) -> Option<Element<'a, Do>> {
    let since = Clock::new(desk.console.lost_since()?, 0);
    let since = desk.console.clock().since(&since.written());
    let words =
        format!("The server does not answer {since}. This is how it was then.");
    Some(strip(kit, words, None))
}

fn notice<'a>(kit: &Kit, notice: &'a Notice) -> Element<'a, Do> {
    if notice.wrong {
        let close = action(kit, "Close")
            .only_icon(Icon::X)
            .quiet()
            .on_press(Do::Dismiss(notice.id));
        return strip(kit, notice.text.clone(), Some(close.into()));
    }
    let line = Row::new()
        .push(icon(kit, Icon::Check).ink(Ink::Good))
        .push(label(kit, notice.text.as_str()).ink(Ink::Soft))
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    surface(Paint::fill(tone::raised()), line)
        .padding(kit.pad(0.0, space::EDGE))
        .width(Length::Fill)
        .height(kit.px(height::CONTROL))
        .align_y(Alignment::Center)
        .edge(Side::Bottom, tone::seam())
        .into()
}

fn strip<'a>(
    kit: &Kit,
    words: String,
    close: Option<Element<'a, Do>>,
) -> Element<'a, Do> {
    let line = Row::new()
        .push(icon(kit, Icon::TriangleAlert).ink(Ink::Attention))
        .push(label(kit, words).ink(Ink::Text).fill())
        .push(close)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    surface(Paint::fill(tone::warm()), line)
        .padding(kit.pad(0.0, space::EDGE))
        .width(Length::Fill)
        .at_least(kit.px(height::BAR))
        .align_y(Alignment::Center)
        .edge(Side::Bottom, tone::warm_seam())
        .into()
}

fn sections<'a>(
    desk: &'a Window,
    kit: &Kit,
) -> ferrex_player_kit::workbench::Rail<'a, Message> {
    let searching = !desk.search.trim().is_empty();
    let menu = desk.console.access.menu();
    menu.fold(rail(kit), |rail, (title, pages)| {
        rail.group(
            title,
            pages.into_iter().map(|page| {
                let news = desk.news(page);
                let open = Message::Desk(Do::Open(page));
                let entry = section(pages::sign(page), page.title(), open);
                let entry = match news.count {
                    0 => entry,
                    count => entry.count(count),
                };
                entry
                    .attention(news.warns)
                    .selected(!searching && desk.page() == page)
            }),
        )
    })
}

fn bottom<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let latest = desk.console.log.latest();
    let time = latest
        .map_or_else(String::new, |line| desk.console.clock().exact(&line.at));
    let words = latest.map_or("", |line| line.text.as_str());
    let open = !desk.panes.is_collapsed(&STRIP);
    let sign = if open {
        Icon::ChevronDown
    } else {
        Icon::ChevronUp
    };
    let log = action(kit, "Log").icon(sign).on_press(Message::Strip);
    let scans = desk.console.scanned().filter_map(|library| {
        let percent = library.scan.as_ref()?.percent();
        let open = Do::Look(Subject::Library(library.id));
        let words = format!("{} {percent}%", library.name);
        Some(action(kit, words).on_press(Message::Desk(open)))
    });
    foot(kit, time, words, scans.take(2).chain([log]))
}
