//! What the server wrote down, the latest first.

use super::Parts;
use crate::window::Window;
use ferrex_console::{
    desk::{Download, Message, Subject},
    log::{Level, Line, REPORT},
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Seam, Type, action, bar, choice, code, empty, facts, field,
    footer, label, loading,
    paint::{Paint, Side},
    panel, prose, scroll, segments, space, surface,
    table::{column as wide, table},
    tone,
    workbench::inspector_seam,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, column},
};

const LINE: Seam = inspector_seam("log.line");

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let log = &desk.console.log;
    let lines = log.lines();
    let head = bar(kit, "Log")
        .note(match (log.is_followed(), log.is_waiting()) {
            (_, true) => "Looking",
            (true, _) => "Live",
            (false, _) => "Paused",
        })
        .action(
            action(kit, if log.is_followed() { "Pause" } else { "Go on" })
                .icon(if log.is_followed() {
                    Icon::Pause
                } else {
                    Icon::Play
                })
                .on_press(Message::Follow(!log.is_followed())),
        )
        .action(action(kit, "Report").icon(Icon::Download).on_press(
            Message::Save(Download {
                path: REPORT.into(),
                name: "ferrex-report.txt".into(),
            }),
        ));
    let list: Element<'a, Message> = if !lines.is_empty() {
        rows(desk, kit, "log:lines")
    } else if log.is_waiting() {
        loading(kit, "Looking through the log", "").into()
    } else {
        empty(
            kit,
            Icon::AlignLeft,
            "No line fits",
            "Choose less important lines, or search for something else.",
        )
        .into()
    };
    let older = log.has_more().then(|| {
        let older = action(kit, "Show older lines")
            .busy(log.is_waiting())
            .on_press(Message::LogBack);
        footer(kit, [older])
    });
    let all = Column::new()
        .push(head)
        .push(filters(desk, kit))
        .push(list)
        .push(older);
    let chosen = lines.iter().find(|line| is_chosen(desk, line));
    Parts::new(panel(all))
        .inspector(LINE, chosen.map(|line| whole(desk, kit, line)))
}

/// The same lines below any other page. One that is chosen opens there.
pub(crate) fn strip<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    if desk.console.log.lines().is_empty() {
        return loading(kit, "Nothing was written yet", "").into();
    }
    rows(desk, kit, "strip:lines")
}

fn is_chosen(desk: &Window, line: &Line) -> bool {
    desk.is_subject(&Subject::Line(line.id))
}

fn filters<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let log = &desk.console.log;
    let question = log.question();
    let levels = [
        (Level::Trace, "All"),
        (Level::Info, "Normal"),
        (Level::Warn, "Warnings"),
        (Level::Error, "Errors"),
    ];
    let level = if question.level < Level::Info {
        Level::Trace
    } else {
        question.level
    };
    let levels = segments(kit, levels, &level, Message::LogLevel);
    let parts = std::iter::once((None, "Everything"));
    let parts = parts
        .chain(log.parts().iter().map(|part| (Some(part.clone()), &**part)));
    let parts: Vec<_> = parts.collect();
    let parts = choice(kit, parts, Some(&question.part), Message::LogPart)
        .width(kit.px(170.0));
    let find = field::text(kit, &desk.find)
        .icon(Icon::Search)
        .placeholder("Words in a line")
        .id("log:find")
        .on_input(Message::LogFind);
    let line = Row::new()
        .push(levels)
        .push(parts)
        .push(find)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    surface(Paint::none(), line)
        .measured(kit)
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Bottom, tone::seam())
        .into()
}

fn ink(level: Level) -> Ink {
    match level {
        Level::Error => Ink::Danger,
        Level::Warn => Ink::Attention,
        Level::Info => Ink::Soft,
        Level::Debug | Level::Trace => Ink::Dim,
    }
}

fn rows<'a>(
    desk: &'a Window,
    kit: &Kit,
    id: &'static str,
) -> Element<'a, Message> {
    let lines = desk.console.log.lines();
    let clock = *desk.console.clock();
    let count = lines.len();
    let columns = [
        wide("time", "Time", 74.0),
        wide("level", "", 70.0).leaves(2),
        wide("part", "Part", 110.0).leaves(1),
        wide("text", "What happened", 240.0).grows(1),
    ];
    let cells = move |i: usize, kit: &Kit| {
        let line = &lines[count - 1 - i];
        let small = |text, ink| label(kit, text).size(Type::Small).ink(ink);
        let words = if line.level >= Level::Warn {
            Ink::Text
        } else {
            Ink::Soft
        };
        vec![
            label(kit, clock.exact(&line.at))
                .size(Type::Small)
                .ink(Ink::Dim)
                .into(),
            small(line.level.title(), ink(line.level)).into(),
            small(line.part.as_str(), Ink::Dim).into(),
            small(line.text.as_str(), words).fill().into(),
        ]
    };
    let chosen = lines.iter().position(|line| is_chosen(desk, line));
    let look =
        move |i: usize| Message::Look(Subject::Line(lines[count - 1 - i].id));
    table(kit, id, columns, count, cells)
        .row_height(30.0)
        .selected(chosen.map(|at| count - 1 - at))
        .on_select(look)
        .into()
}

/// All of a line, since the list has only room for its beginning.
fn whole<'a>(
    desk: &'a Window,
    kit: &Kit,
    line: &'a Line,
) -> Element<'a, Message> {
    let clock = desk.console.clock();
    let head = bar(kit, line.level.title()).note(line.part.as_str());
    let when = format!("{} ({})", clock.exact(&line.at), clock.ago(&line.at));
    let about = line.about.iter();
    let about =
        about.map(|(name, value)| (name.as_str(), value.as_str().into()));
    let words = column![
        label(kit, when).size(Type::Small).ink(Ink::Dim),
        prose(kit, line.text.as_str(), Type::Body, Ink::Text),
        facts(kit, about),
        code(
            kit,
            "The whole line",
            line.plain(),
            Message::Copy(line.plain())
        ),
    ]
    .spacing(kit.px(space::EDGE));
    let words = surface(Paint::none(), words)
        .padding(kit.px(space::EDGE))
        .width(Length::Fill);
    let all = column![head, scroll(kit, words)];
    surface(Paint::fill(tone::raised()), all).fill().into()
}
