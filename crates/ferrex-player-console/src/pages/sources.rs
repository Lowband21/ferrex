//! Sources and shares: what somebody else has and lets play here, what is
//! taken from it, and what friends may play from this server.

mod brings;
mod catalogue;
mod form;
mod gives;
mod list;
mod rules;
mod sharing;
mod viewers;
mod wall;

use super::{LOW, Parts, ink};
use crate::window::Window;
use ferrex_console::{
    Mood,
    desk::{FIRST, Message, Middle, Tab},
    origins::{Kind, Origin},
    page::Page,
    question::Question,
    sources::{
        rules::Bar,
        shown::{AGREES, COMPARE, Reached, Step, digits},
    },
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Room, Seam, Type, above,
    action::{self, Action},
    artwork, bar, cell, decision, ends, failed,
    focus::{Walk, arrows},
    height, icon, joined, keyed, label,
    paint::{Edges, Mark, Paint, Side},
    panel, picture,
    press::{Press, Status, press},
    prose, reaching, ruled, scroll,
    setting::{Source, origin},
    space, statement, surface,
    surface::Surface,
    switch, tabs, tip, tone,
    workbench::{companion_seam, inspector_seam, list_seam},
};
use iced::{
    Alignment, Element, Length, Padding, Size,
    advanced::text::{IntoFragment, LineHeight},
    font::Weight,
    widget::{Column, Row, Space, column, responsive},
};
use std::rc::Rc;

/// The list of both.
const LIST: Seam = list_seam("sources.list");
/// What belongs to the open one, such as its connection.
const ALONG: Seam = companion_seam("sources.along");
/// A title that it has, or a rule.
const DETAILS: Seam = inspector_seam("sources.details");
/// From this width on, the middle has two columns. In units, as all of these.
const WIDE: f32 = 1100.0;
/// Below this width, controls take only the room that they need.
const NARROW: f32 = 560.0;
/// So high is something in a low window that fills the work otherwise.
const LEAST: f32 = 240.0;
/// The gap between the parts of a wide page.
const GAP: f32 = 6.0;
/// The widest that somebody reads more than a line in.
const TEXT: f32 = 560.0;
/// The box of something to choose.
const BOX: f32 = 18.0;

pub(super) fn view<'a>(
    desk: &'a Window,
    kit: &Kit,
    room: Room,
) -> Parts<'a, Message> {
    let narrow = room.sheet;
    let parts = match desk.middle() {
        Middle::Nothing(None) => return Parts::waiting(desk, kit),
        Middle::Nothing(Some(why)) => {
            let title = "The sources cannot be shown";
            let again = Message::Open(Page::Sources);
            return Parts::new(panel(lost(kit, title, why, again)));
        }
        Middle::First => return Parts::new(first(desk, kit)),
        Middle::Connects(draft) => form::view(desk, kit, draft, narrow),
        Middle::Source(one) => match desk.tab {
            _ if one.waits() => waits(desk, kit, one, narrow),
            Tab::Catalogue => catalogue::view(desk, kit, one),
            Tab::Taking => rules::view(desk, kit, one, narrow),
            Tab::Viewers => viewers::view(desk, kit, one, narrow),
            _ => brings::view(desk, kit, one, narrow),
        },
        Middle::Shares(draft) => gives::write(desk, kit, draft, narrow),
        Middle::Share(one) => sharing::view(desk, kit, one, narrow),
    };
    parts.list(LIST, list::view(desk, kit))
}

/// The work in the middle: what it is about, for a width, the work itself, for
/// the room that it gets, and what somebody can do with all of it. The work
/// starts at its top when it is something else.
fn middle<'a>(
    desk: &'a Window,
    kit: &Kit,
    top: impl Fn(&Kit, f32) -> Element<'a, Message> + 'a,
    work: impl Fn(&Kit, Size) -> Element<'a, Message> + 'a,
    below: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let of = match desk.middle() {
        Middle::Source(one) => Some(one.id),
        Middle::Share(one) => Some(one.id),
        _ => None,
    };
    let page = format!("{:?}:{of:?}", desk.tab);
    let titles = match desk.tab {
        Tab::Catalogue => catalogue::titles(desk),
        _ => String::new(),
    };
    let (kit, work) = (*kit, Rc::new(work));
    let all = responsive(move |size| {
        let top = top(&kit, size.width);
        if size.height < kit.px(LOW) {
            let room = Size::new(size.width, kit.px(LEAST));
            let all = column![top, work(&kit, room)];
            return keyed(page.clone(), scroll(&kit, all));
        }
        let work = Rc::clone(&work);
        let work =
            responsive(move |room| scroll(&kit, work(&kit, room)).into());
        column![top, keyed(format!("{page}:{titles}"), work)].into()
    });
    above(panel(all), below)
}

/// Something that stands for all of the work, such as that there is none.
fn instead<'a>(
    room: Size,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    surface(Paint::none(), content)
        .width(Length::Fill)
        .height(room.height)
        .into()
}

/// What belongs to it, beside the work: a name, what there is to know, and
/// what somebody can do about that.
fn pane<'a>(
    kit: &Kit,
    name: impl IntoFragment<'a>,
    content: impl Into<Element<'a, Message>>,
    below: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let all = column![bar(kit, name), scroll(kit, content)].push(below);
    raised(all)
}

fn raised<'a>(
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    surface(Paint::fill(tone::raised()), content).fill().into()
}

/// The same at the end of the work, where there is no room beside it.
fn inline<'a>(
    kit: &Kit,
    name: impl IntoFragment<'a>,
    content: impl Into<Element<'a, Message>>,
    below: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let all = column![bar(kit, name), content.into()].push(below);
    surface(Paint::none(), all)
        .width(Length::Fill)
        .edge(Side::Top, tone::seam_strong())
        .into()
}

/// Before there is anything: what there can be, and how to begin.
fn first<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let (title, words) = FIRST;
    let head = statement(kit, title).note(words, Ink::Dim).below();
    let kit = *kit;
    let starts = responsive(move |size| {
        let kit = &kit;
        let (edge, gap) = (kit.px(space::EDGE), kit.px(space::GAP));
        let room = (size.width - 2.0 * edge).min(kit.px(1_240.0));
        let many = in_a_line(room, kit.px(300.0), gap).min(3);
        let wide = (room - gap * (many - 1) as f32) / many as f32;
        let starts: Vec<_> = desk.starts();
        let lines = starts.chunks(many).map(|line| {
            let cards = line.iter().enumerate().flat_map(|(at, one)| {
                let apart = (at > 0).then(|| Space::new().width(gap).into());
                let begin = action::action(kit, one.does)
                    .id(format!("start:{}", one.sign))
                    .on_press(one.open.clone());
                let sign = icon(kit, sign(one.sign)).size(26.0).ink(Ink::Live);
                let words = surface(
                    Paint::none(),
                    prose(kit, one.words, Type::Body, Ink::Soft),
                );
                let all = column![
                    sign,
                    label(kit, one.name).size(Type::Heading).strong().fill(),
                    // The buttons stand on one line, however much there is to
                    // say.
                    words.height(Length::Fill).width(Length::Fill),
                    surface(Paint::none(), begin)
                        .padding(Padding::ZERO.top(kit.px(10.0))),
                ];
                let edges = Edges::all(tone::seam_strong());
                let paint = Paint::fill(tone::raised()).edges(edges);
                let all = all.spacing(kit.px(space::SMALL));
                let card = surface(paint, all)
                    .padding(kit.px(22.0))
                    .width(wide.floor())
                    .height(Length::Fill);
                apart.into_iter().chain([card.into()])
            });
            joined(cards).into()
        });
        let all = Column::with_children(lines).spacing(gap);
        let all = surface(Paint::none(), all)
            .width(Length::Fill)
            .padding(Padding::ZERO.left(edge).right(edge).bottom(edge));
        scroll(kit, all).into()
    });
    panel(column![head, starts]).into()
}

/// How many things of at least this width stand beside each other, with a gap
/// between them.
fn in_a_line(room: f32, least: f32, gap: f32) -> usize {
    ((room + gap) / (least + gap)).floor().max(1.0) as usize
}

/// A friend's server whose owner still has to agree. There is nothing to
/// switch or to look through yet, only digits to compare.
fn waits<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
    narrow: bool,
) -> Parts<'a, Message> {
    let [call, differ] = one.compares();
    let next = "What happens next";
    let give_up = leaves(desk, kit, one, "Give it up");
    let look = looks(desk, kit, one, false);
    let actions = std::iter::once(give_up).chain(look);
    let below = decision(kit, AGREES, actions).whole().into();
    let work = move |kit: &Kit, room: Size| {
        let words = match &one.code {
            Some(code) => column![
                label(kit, COMPARE).strong().fill(),
                compared(kit, code, room.width),
                read(kit, call.clone()),
                read(kit, differ.clone()),
            ],
            None => column![read(kit, AGREES)],
        };
        let words = apart(kit, words.spacing(kit.px(space::SMALL)));
        let steps =
            narrow.then(|| inline(kit, next, steps(kit, &one.steps()), None));
        column![words].push(steps).into()
    };
    let top = move |kit: &Kit, wide| top(desk, kit, one, wide);
    let main = middle(desk, kit, top, work, Some(below));
    let along =
        (!narrow).then(|| pane(kit, next, steps(kit, &one.steps()), None));
    Parts::new(main).inspector(ALONG, along)
}

/// A sentence, no wider than somebody reads it with ease.
fn read<'a>(kit: &Kit, words: impl IntoFragment<'a>) -> Element<'a, Message> {
    let words = prose(kit, words, Type::Body, Ink::Soft);
    column![words.width(Length::Fill)]
        .max_width(kit.px(TEXT))
        .into()
}

/// What stands on its own in the middle, with air around it.
fn apart<'a>(
    kit: &Kit,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    surface(Paint::none(), content)
        .width(Length::Fill)
        .padding(kit.pad(26.0, space::EDGE))
        .into()
}

/// The name of what is open, how it is, and what somebody can do about that.
fn head<'a>(
    kit: &Kit,
    title: impl IntoFragment<'a>,
    (note, mood): (impl IntoFragment<'a>, Mood),
    trail: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let head = statement(kit, title).note(note, ink(mood)).below().wide();
    match trail {
        Some(trail) => head.trail(trail).into(),
        None => head.into(),
    }
}

/// The same for a source, with its parts below.
fn top<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
    wide: f32,
) -> Element<'a, Message> {
    let (note, mood) = one.note(desk.console.clock());
    // There, a whole panel says what is wrong.
    let mood = match desk.tab {
        Tab::Sources => Mood::Quiet,
        _ => mood,
    };
    let id = one.id;
    let has_parts = !one.waits();
    let trail = has_parts.then(|| {
        let turn =
            turn(kit, one.enabled, move |on| Message::SwitchSource(id, on));
        Row::new()
            .push(looks(desk, kit, one, wide < kit.px(460.0)))
            .push(turn)
            .spacing(kit.px(space::EDGE))
            .align_y(Alignment::Center)
            .into()
    });
    let parts = has_parts.then(|| parts(desk, kit, wide)).flatten();
    column![head(kit, one.name.as_str(), (note, mood), trail)]
        .push(parts)
        .into()
}

/// The switch of the open one, with what it says in a word.
fn turn<'a>(
    kit: &Kit,
    on: bool,
    turn: impl Fn(bool) -> Message + 'a,
) -> Element<'a, Message> {
    let word = if on { "On" } else { "Off" };
    switch(kit, on, turn).id("sources:on").named(word).into()
}

/// Its parts, each with how much is in it.
fn parts<'a>(
    desk: &'a Window,
    kit: &Kit,
    wide: f32,
) -> Option<Element<'a, Message>> {
    let parts = desk.parts();
    let cells = parts.iter().map(|(tab, some)| {
        let cell = cell(kit, tab.title())
            .selected(desk.tab == *tab)
            .on_press(Message::Tab(*tab));
        match some {
            Some(some) => cell.note(some.to_string(), Ink::Dim),
            None => cell,
        }
    });
    (parts.len() > 1).then(|| tabs(kit, cells).within(wide).into())
}

/// The button that has the server go through its catalogue, or stops that.
/// One that would do nothing is not there. Where there is little room, it has
/// only its sign.
fn looks<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &Origin,
    is_small: bool,
) -> Option<Action<'a, Message>> {
    let (word, begins) = one.looks()?;
    let sign = match begins {
        true => Icon::RefreshCw,
        false => Icon::Square,
    };
    let look = action::action(kit, word);
    let look = match is_small {
        true => look.only_icon(sign),
        false => look.icon(sign),
    };
    let busy = desk.console.is_busy(&format!("look {}", one.id));
    let look = look.id("source:look").busy(busy);
    Some(look.on_press(Message::LookThrough(one.id, begins)))
}

/// The button that disconnects it.
fn leaves<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &Origin,
    word: &'static str,
) -> Action<'a, Message> {
    let end = Question::LeaveSource {
        id: one.id,
        name: one.name.clone(),
        friend: one.kind == Kind::Peer,
    };
    action::action(kit, word)
        .danger()
        .id("source:leave")
        .busy(desk.console.is_busy(&end.about()))
        .on_press(Message::Ask(end))
}

/// Saves or drops what somebody has changed, along the bottom of the page.
fn unsaved<'a>(
    kit: &Kit,
    bar: Bar,
    actions: impl IntoIterator<Item = Action<'a, Message>>,
) -> Element<'a, Message> {
    let ink = match bar.mood {
        Mood::Quiet => Ink::Soft,
        other => ink(other),
    };
    decision(kit, bar.note, actions)
        .summary(bar.title)
        .ink(ink)
        .unsaved()
        .whole()
        .into()
}

/// Digits that two people read to each other. All of them stand on one line,
/// whose room this is with the air at its sides.
fn compared<'a>(kit: &Kit, code: &str, room: f32) -> Element<'a, Message> {
    let all = digits(code);
    let (half, gap) = (all.len() / 2, kit.px(space::SMALL));
    // One more gap is in the middle, and another around that.
    let gaps = gap * (all.len() + 1) as f32;
    let room = room - 2.0 * kit.px(space::EDGE) - gaps;
    let wide = (room / all.len().max(1) as f32).floor();
    let wide = wide.clamp(kit.px(20.0), kit.px(58.0));
    let size = (wide * 38.0 / 58.0).round();
    let all = all.into_iter().enumerate().flat_map(|(at, one)| {
        let apart = (at == half).then(|| Space::new().width(gap).into());
        let one = iced::widget::text(one.to_string())
            .size(size)
            .line_height(LineHeight::Absolute(size.into()))
            .font(Kit::font(Weight::Semibold))
            .color(kit.ink(Ink::Text));
        let edges = Edges::all(tone::seam_strong());
        let one = surface(Paint::well().edges(edges), one)
            .width(wide)
            .height((wide * 74.0 / 58.0).round())
            .center();
        apart.into_iter().chain([one.into()])
    });
    let all = Row::with_children(all).spacing(gap);
    surface(Paint::none(), all)
        .padding(kit.pad(10.0, 0.0))
        .into()
}

/// What two people do one after the other.
fn steps<'a>(kit: &Kit, all: &[Step]) -> Element<'a, Message> {
    let all = all.iter().zip(1..).map(|(one, at)| {
        let (paint, sign): (_, Element<'a, Message>) = match one.reached {
            Reached::Done => {
                let sign = icon(kit, Icon::Check).ink(Ink::Good);
                (Paint::well(), sign.into())
            }
            Reached::Next => {
                let sign = label(kit, at.to_string()).strong();
                let lead = Paint::fill(kit.ink(Ink::Lead));
                (lead, sign.ink(Ink::OnLead).into())
            }
            Reached::Later => {
                let sign = label(kit, at.to_string()).strong();
                (Paint::well(), sign.ink(Ink::Dim).into())
            }
        };
        let side = kit.px(32.0);
        let sign = surface(paint, sign).width(side).height(side).center();
        let note = (!one.note.is_empty())
            .then(|| prose(kit, one.note, Type::Small, Ink::Soft));
        let title = label(kit, one.title.clone()).strong().ink(Ink::Text);
        let words = Column::new()
            .push(title.lines(3).fill())
            .push(note)
            .width(Length::Fill);
        let line = Row::new()
            .push(sign)
            .push(words)
            .spacing(kit.px(space::EDGE))
            .align_y(Alignment::Center);
        surface(Paint::none(), line)
            .width(Length::Fill)
            .padding(kit.pad(14.0, space::EDGE))
            .edge(Side::Bottom, tone::seam())
            .into()
    });
    Column::with_children(all).into()
}

/// A word that does something small in a line of other words, and that stands
/// out if it leads on.
fn word<'a>(
    kit: &Kit,
    name: impl Into<String>,
    sign: Option<Icon>,
    leads: bool,
) -> Press<'a, Message> {
    let (name, copy) = (name.into(), *kit);
    let word = label(kit, name.clone()).size(Type::Small);
    let word = if leads { word.strong() } else { word };
    let words = Row::new()
        .push(sign.map(|sign| icon(kit, sign).size(14.0)))
        .push(word)
        .spacing(kit.px(6.0))
        .align_y(Alignment::Center);
    press(kit, words, move |status| coloured(&copy, status, leads)).named(name)
}

/// The same as a sign alone, where there is no room for the word.
fn brief<'a>(kit: &Kit, name: &'static str, sign: Icon) -> Press<'a, Message> {
    let copy = *kit;
    let sign = tip(kit, icon(kit, sign).size(14.0), name);
    press(kit, sign, move |status| coloured(&copy, status, false)).named(name)
}

fn coloured(kit: &Kit, status: Status, leads: bool) -> Paint {
    let ink = match (status.hovered, leads) {
        (true, _) => Ink::Text,
        (_, true) => Ink::Live,
        (_, false) => Ink::Soft,
    };
    Paint::none().text(kit.ink(ink))
}

/// One of several states that titles can be in, of which somebody sees one at
/// a time.
struct State {
    id: String,
    name: &'static str,
    /// How many there are, if somebody knows.
    some: Option<String>,
    on: bool,
    /// Whether that number needs somebody.
    warns: bool,
    sign: Option<Icon>,
    press: Message,
}

/// All of them in a line, and what stands at its end. Where there is too
/// little room for all, they go on below.
fn states<'a>(
    kit: &Kit,
    all: impl IntoIterator<Item = State>,
    trail: Option<Element<'a, Message>>,
    wide: f32,
) -> Element<'a, Message> {
    let tall = kit.px(height::BAR) - 1.0;
    let gap = if wide < kit.px(NARROW) { 16.0 } else { 22.0 };
    let all = all.into_iter().map(|one| {
        let on = one.on;
        let name = label(kit, one.name).size(Type::Small);
        let name = if on { name.strong() } else { name };
        let some = one.some.map(|some| {
            let some = label(kit, some).size(Type::Small);
            match one.warns {
                true => some.strong().ink(Ink::Attention),
                false => some.ink(Ink::Dim),
            }
        });
        let words = Row::new()
            .push(name)
            .push(some)
            .push(one.sign.map(|sign| icon(kit, sign).size(14.0)))
            .spacing(kit.px(6.0))
            .align_y(Alignment::Center);
        let copy = *kit;
        let one = press(kit, words, move |status| {
            let ink = match on || status.hovered {
                true => Ink::Text,
                false => Ink::Soft,
            };
            let mark = Mark::new(Side::Bottom, copy.px(2.0), copy.mark());
            Paint::none().text(copy.ink(ink)).mark(on.then_some(mark))
        })
        .height(tall)
        .named(one.name)
        .id(one.id)
        .on_press(one.press);
        surface(Paint::none(), one)
            .padding(Padding::ZERO.right(kit.px(gap)))
            .into()
    });
    let all = arrows(Walk::Across, Row::with_children(all).wrap());
    let trail = trail.unwrap_or_else(|| Space::new().into());
    surface(Paint::none(), ends(all, trail))
        .width(Length::Fill)
        .padding(Padding {
            top: 0.0,
            right: kit.px(space::EDGE),
            bottom: 1.0,
            left: kit.px(space::EDGE),
        })
        .edge(Side::Bottom, tone::seam_strong())
        .into()
}

/// Something to choose: a box, its name, and what there is to know about it.
struct Give<'a> {
    id: String,
    name: String,
    note: String,
    aside: String,
    /// A sign or a poster before the name.
    picture: Option<Element<'a, Message>>,
    on: bool,
    /// What happens when somebody presses it, if they can.
    turn: Option<Message>,
}

fn give<'a>(kit: &Kit, one: Give<'a>) -> Element<'a, Message> {
    let note = (!one.note.is_empty()).then(|| {
        let note = label(kit, one.note).size(Type::Small).ink(Ink::Dim);
        note.lines(4).fill()
    });
    let words = Column::new()
        .push(label(kit, one.name).medium().fill())
        .push(note)
        .width(Length::Fill);
    let aside = (!one.aside.is_empty())
        .then(|| label(kit, one.aside).size(Type::Small).ink(Ink::Dim));
    let line = Row::new()
        .push(boxed(kit, BOX, one.on, false))
        .push(one.picture)
        .push(words)
        .push(aside)
        .spacing(kit.px(14.0))
        .align_y(Alignment::Center);
    ruled(kit, line)
        .height(54.0)
        .padding(kit.pad(space::SMALL, space::EDGE))
        .id(one.id)
        .on_press_maybe(one.turn)
        .into()
}

/// A part of a form below its name, with what is not applied yet about it.
fn group<'a>(
    kit: &Kit,
    name: &'static str,
    note: Option<&String>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let note = note.cloned();
    let name = Row::new()
        .push(
            label(kit, name)
                .size(Type::Small)
                .strong()
                .ink(Ink::Text)
                .fill(),
        )
        .push(note.map(|note| origin(kit, &Source::Pending, note)))
        .spacing(kit.px(space::SMALL));
    column![name, control.into()].spacing(kit.px(6.0)).into()
}

/// The box of something to choose, ticked or not. The line says whether that
/// is not applied yet.
fn boxed<'a>(
    kit: &Kit,
    side: f32,
    on: bool,
    is_new: bool,
) -> Element<'a, Message> {
    let (line, ink) = match (is_new, on) {
        (true, _) => (kit.ink(Ink::Lead), Ink::Lead),
        (_, true) => (kit.mark(), Ink::Live),
        (_, false) => (tone::seam_strong(), Ink::Dim),
    };
    let sign = on.then(|| icon(kit, Icon::Check).size(side - 5.0).ink(ink));
    surface(Paint::well().edges(Edges::all(line)), Row::new().push(sign))
        .width(kit.px(side))
        .height(kit.px(side))
        .center()
        .into()
}

/// Parts of a page below each other, as long as there is one column.
fn stacked<'a>(
    parts: impl IntoIterator<Item = Element<'a, Message>>,
) -> Element<'a, Message> {
    let parts = parts.into_iter().enumerate().map(|(at, one)| {
        let one = surface(Paint::none(), one).width(Length::Fill);
        match at {
            0 => one.into(),
            _ => one
                .padding(Padding::ZERO.top(1.0))
                .edge(Side::Top, tone::seam_strong())
                .into(),
        }
    });
    Column::with_children(parts).into()
}

/// A part of a wide page, which has several of them.
fn tile<'a>(
    content: impl Into<Element<'a, Message>>,
    wide: f32,
) -> Surface<'a, Message> {
    let edges = Edges::all(tone::seam());
    let paint = Paint::fill(tone::panel()).edges(edges);
    surface(paint, content).width(wide).padding(1.0)
}

/// Such parts beside each other, all of them as high as the highest one.
fn beside<'a>(
    kit: &Kit,
    parts: impl IntoIterator<Item = Surface<'a, Message>>,
) -> Element<'a, Message> {
    let parts = parts.into_iter().enumerate();
    joined(parts.flat_map(|(at, one)| {
        let gap = (at > 0).then(|| {
            Space::new().width(kit.px(GAP)).height(Length::Fill).into()
        });
        gap.into_iter().chain([one.height(Length::Fill).into()])
    }))
    .into()
}

/// Two such parts below each other, on one side of the page. The lower one
/// goes on to its end.
fn piled<'a>(
    kit: &Kit,
    upper: Surface<'a, Message>,
    lower: Surface<'a, Message>,
    wide: f32,
) -> Surface<'a, Message> {
    let gap = Space::new().height(kit.px(GAP));
    let both = column![upper, gap, lower.height(Length::Fill)];
    surface(Paint::none(), both).width(wide)
}

/// Lines of such parts, the last of which reaches down to the end of the page.
fn lines<'a>(
    kit: &Kit,
    height: f32,
    upper: Option<Element<'a, Message>>,
    last: Element<'a, Message>,
) -> Element<'a, Message> {
    let gap = upper.is_some().then(|| Space::new().height(kit.px(GAP)));
    let upper = Column::new().push(upper).push(gap);
    let all = reaching(height, upper, last);
    surface(Paint::fill(tone::well()), all)
        .width(Length::Fill)
        .into()
}

/// The widths of the two columns of a wide page, or nothing where there is no
/// room for both.
fn columns(kit: &Kit, room: f32) -> Option<[f32; 2]> {
    let both = room - kit.px(GAP);
    (room >= kit.px(WIDE)).then(|| {
        let left = (both * 5.0 / 14.0).round().max(kit.px(440.0));
        [left, both - left]
    })
}

/// A line or two that help.
fn help<'a>(
    kit: &Kit,
    words: impl IntoFragment<'a>,
    ink: Ink,
) -> Element<'a, Message> {
    surface(Paint::none(), prose(kit, words, Type::Small, ink))
        .width(Length::Fill)
        .padding(Padding {
            top: kit.px(space::GAP),
            right: kit.px(space::EDGE),
            bottom: kit.px(14.0),
            left: kit.px(space::EDGE),
        })
        .into()
}

/// A heading with a text below it, as one of several.
fn why<'a>(
    kit: &Kit,
    title: impl IntoFragment<'a>,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let title = label(kit, title).size(Type::Small).strong().ink(Ink::Text);
    let all = column![title.fill(), content.into()];
    surface(Paint::none(), all.spacing(kit.px(space::TINY)))
        .width(Length::Fill)
        .padding(kit.pad(14.0, space::EDGE))
        .edge(Side::Top, tone::seam())
        .into()
}

/// Something could not be read, with a way to ask once more.
fn lost<'a>(
    kit: &Kit,
    title: &'static str,
    why: &str,
    again: Message,
) -> Element<'a, Message> {
    let why = format!("{}.", why.trim_end_matches('.'));
    let again = action::action(kit, "Try again").on_press(again);
    failed(kit, title, why).action(again).into()
}

/// A sign by its name in the Lucide set, which the shared core gives.
fn sign(name: &str) -> Icon {
    match name {
        "users" => Icon::Users,
        "arrow-up" => Icon::ArrowUp,
        _ => Icon::Cloud,
    }
}

/// The poster of a title, or the sign of its kind where there is none.
fn poster<'a>(
    desk: &'a Window,
    kit: &Kit,
    address: Option<&str>,
    is_series: bool,
    size: Size,
) -> Element<'a, Message> {
    if let Some(poster) = desk.picture(address) {
        return artwork(kit, Some(poster), "", size);
    }
    let sign = icon(kit, film(is_series)).ink(Ink::Dim);
    let sign = match size.width < kit.px(60.0) {
        true => sign.size(14.0),
        false => sign,
    };
    let paint = Paint::well().edges(Edges::all(tone::seam()));
    surface(paint.round(picture::corner(size)), sign)
        .width(size.width)
        .height(size.height)
        .center()
        .into()
}

/// The sign of a film, or of a series.
fn film(is_series: bool) -> Icon {
    match is_series {
        true => Icon::Tv,
        false => Icon::Film,
    }
}
