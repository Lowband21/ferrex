//! What works in the background: what runs and waits, what failed and why,
//! and what happens every day.

use super::{Parts, ink, known, offered};
use crate::window::Window;
use ferrex_console::{
    clock::count,
    desk::{Message, Subject},
    jobs::{Failure, Regular, Work},
};
use ferrex_player_kit::{
    Elide, Icon, Ink, Kit, Seam, Type, action, bar, entry, footer, label,
    paint::{Paint, Side},
    panel, prose, ruled, scroll, space, statement, surface, tone,
    workbench::inspector_seam,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, column},
};

const FAILURE: Seam = inspector_seam("jobs.failure");

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let Some(jobs) = &desk.console.jobs else {
        return Parts::waiting(desk, kit);
    };
    let mut all = Column::new().push(statement(kit, jobs.summary()));
    if jobs.busy().next().is_none() {
        let words = "Scans, artwork and details appear here while they are \
                     being worked on.";
        all = all.push(
            surface(Paint::none(), prose(kit, words, Type::Small, Ink::Dim))
                .padding(kit.pad(0.0, space::EDGE)),
        );
    }
    all = all.extend(jobs.busy().map(|one| work(kit, one)));
    if let Some(words) = jobs.failures() {
        all = all
            .push(statement(kit, words))
            .extend(jobs.failed.iter().map(|one| failure(desk, kit, one)));
    }
    all = all
        .push(statement(kit, "Every day"))
        .extend(jobs.regular.iter().map(|one| regular(desk, kit, one)));
    let chosen = jobs
        .failed
        .iter()
        .find(|one| desk.is_subject(&Subject::Failure(one.which.clone())));
    Parts::new(panel(scroll(kit, all)))
        .inspector(FAILURE, chosen.map(|one| explained(desk, kit, one)))
}

fn work<'a>(kit: &Kit, one: &'a Work) -> Element<'a, Message> {
    let number = |name: &'static str, number: u64| {
        let shown = label(kit, count(number)).size(Type::Small).strong();
        let ink = match (number, name) {
            (0, _) => Ink::Dim,
            (_, "running") => Ink::Live,
            _ => Ink::Text,
        };
        column![
            shown.ink(ink).right(),
            label(kit, name).size(Type::Fine).ink(Ink::Dim).right(),
        ]
        .width(kit.px(64.0))
        .align_x(Alignment::End)
        .into()
    };
    let now = one.now.first().map(|path| {
        // The end of a path says which film it is.
        label(kit, path.as_str())
            .size(Type::Small)
            .ink(Ink::Dim)
            .elide(Elide::Middle)
            .fill()
    });
    let words = Column::new()
        .push(label(kit, one.title.as_str()).strong().fill())
        .push(now)
        .width(Length::Fill);
    let line = Row::new()
        .push(words)
        .extend(one.numbers().map(|(name, count)| number(name, count)))
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    ruled(kit, line).measured().height(56.0).into()
}

fn failure<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Failure,
) -> Element<'a, Message> {
    let clock = desk.console.clock();
    let subject = Subject::Failure(one.which.clone());
    entry(kit, one.words())
        .icon(Icon::TriangleAlert)
        .detail(format!("{} in {}", one.title, one.library), Ink::Dim)
        .aside(count(one.count), clock.say(&one.at))
        .selected(desk.is_subject(&subject))
        .on_press(Message::Look(subject))
        .into()
}

fn regular<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Regular,
) -> Element<'a, Message> {
    let clock = desk.console.clock();
    let (last, mood) = one.said(clock);
    let next = one.due(clock);
    let words = Column::new()
        .push(label(kit, one.title.as_str()).strong().fill())
        .push(label(kit, last).size(Type::Small).ink(ink(mood)).fill())
        .width(Length::Fill);
    let busy =
        one.running || desk.console.is_busy(&format!("run {}", one.task));
    let line = Row::new()
        .push(words)
        .push(next.map(|next| label(kit, next).size(Type::Small).ink(Ink::Dim)))
        .push(desk.offer(
            action(kit, "Run now").busy(busy),
            Message::Run(one.task.clone()),
        ))
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    ruled(kit, line).measured().height(62.0).into()
}

fn explained<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Failure,
) -> Element<'a, Message> {
    let clock = desk.console.clock();
    let about = one.about.iter().map(|path| {
        let path = prose(kit, path.as_str(), Type::Small, Ink::Soft);
        surface(Paint::none(), path)
            .width(Length::Fill)
            .padding(kit.pad(space::SMALL, 0.0))
            .edge(Side::Top, tone::seam())
            .into()
    });
    let more = (one.more() > 0).then(|| {
        label(kit, format!("and {} more", count(one.more())))
            .size(Type::Small)
            .ink(Ink::Dim)
    });
    let content = Column::new()
        .push(prose(
            kit,
            format!("{}.", one.words()),
            Type::Body,
            Ink::Text,
        ))
        .push(known(kit, one.facts(clock)))
        .push(Column::with_children(about))
        .push(more)
        .spacing(kit.px(space::EDGE));
    let content = surface(Paint::none(), content)
        .padding(kit.px(space::EDGE))
        .width(Length::Fill);
    let busy = desk.console.is_busy("jobs");
    let actions = offered([
        desk.offer(
            action(kit, "Forget").disabled(busy),
            Message::Forget(one.which.clone()),
        ),
        desk.offer(
            action(kit, "Try again").busy(busy),
            Message::TryAgain(one.which.clone()),
        ),
    ]);
    let all = Column::new()
        .push(bar(kit, one.title.as_str()))
        .push(scroll(kit, content))
        .push(actions.map(|all| footer(kit, all)));
    surface(Paint::fill(tone::raised()), all).fill().into()
}
