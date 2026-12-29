//! What stays while the pages change: the header, the sections, and the strip
//! with the log.

use crate::pages::{self, Parts};
use crate::window::{Message, Window};
use ferrex_console::{
    desk::{Message as Do, Subject},
    log,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Room, action, cell, dialog, field, foot, header,
    notice::News,
    over, rail, section, toast, with_toasts,
    workbench::{STRIP, workbench},
};
use iced::{
    Element,
    widget::{Column, responsive},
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
    let head = top(desk, kit, room).map(Message::Desk);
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
    let ask = question.or_else(|| {
        let notice = desk.console.alert()?;
        let close = Message::Desk(Do::Dismiss(notice.id));
        Some(
            dialog(kit, "Action failed", close.clone())
                .centered()
                .warning(notice.text.as_str())
                .action(
                    action(kit, "Dismiss").id("notice:dismiss").on_press(close),
                )
                .starts_on("notice:dismiss"),
        )
    });
    let ask = ask.or_else(|| {
        if !desk.reviewing_issues {
            return None;
        }
        let close = Message::Desk(Do::Issues(false));
        let mut panel = dialog(kit, "Server issues", close.clone())
            .centered()
            .width(560.0)
            .action(action(kit, "Close").id("issues:close").on_press(close))
            .starts_on("issues:close");
        let issues = desk.issues();
        if issues.is_empty() {
            panel = panel.say("All issues have been resolved.");
        }
        for issue in issues {
            let mut tile =
                ferrex_player_kit::attention(kit, issue.title, issue.detail);
            if let Some((label, go, busy)) = issue.remedy {
                tile = tile.action(
                    action(kit, label).busy(busy).on_press(Message::Desk(go)),
                );
            }
            panel = panel.push(tile.tile());
        }
        Some(panel)
    });
    let news = desk.console.toasts().map(|notice| {
        let close = Message::Desk(Do::Dismiss(notice.id));
        toast(kit, News::Good, notice.text.as_str())
            .close_id(format!("console-toast-close:{}", notice.id))
            .on_close(close)
            .into()
    });
    let page = with_toasts(kit, bench, Column::with_children(news));
    over(page, ask)
}

fn top<'a>(desk: &'a Window, kit: &Kit, room: Room) -> Element<'a, Do> {
    let needs = desk.alarms();
    let version = desk.console.health.as_ref().map(|one| one.version.as_str());
    let server = cell(kit, desk.place.server.as_str())
        .width(kit.px((room.units.width * 0.25).clamp(94.0, 260.0)))
        .strong()
        .selected(true);
    let server = if desk.console.lost_since().is_some() {
        server.ink(Ink::Attention).note("Offline", Ink::Attention)
    } else if let Some(version) = version.filter(|_| !room.signs) {
        server.note(version, Ink::Dim)
    } else {
        server
    };
    let search = field::search(kit, &desk.search, desk.finds())
        .id("console:search")
        .shortcut("Ctrl K")
        .on_input(Do::Search);
    let alarm = cell(kit, needs.to_string())
        .width(kit.px(96.0))
        .icon(Icon::TriangleAlert)
        .ink(if needs > 0 { Ink::Attention } else { Ink::Dim })
        .strong()
        .id("console:issues")
        .on_press(Do::Issues(true));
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
        std::iter::once(alarm).chain(person),
    )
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
