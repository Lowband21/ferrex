//! Is all well, who is watching, and what needs someone.

use super::{Parts, device, ink};
use crate::window::{self, Window};
use ferrex_api_types::api::types::playback::Watching;
use ferrex_console::{
    activity,
    clock::lasting,
    day::{Kind, Went},
    desk::{Message, Subject},
    first::{self, Step},
    health::{Need, Remedy},
    libraries::{Library, size},
    page::{Page, Tile},
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Seam, Shade, Type,
    action::{Action, action},
    attention, backdrop, bar, empty, icon,
    instrument::{Block, Outcome, Part, capacity, lane, legend, ribbon, trace},
    joined, label, loading,
    paint::{Paint, Side},
    panel, press, prose, ruled, scroll, space, split, surface, tone,
};
use iced::{
    Alignment, Element, Length, Padding, Size,
    widget::{Column, Row, Space, column, responsive, row},
};

const TOP: Seam = Seam::share("overview.top", 0.43).min(210.0).rest(330.0);
const WATCHING: Seam = Seam::share("overview.watching", 0.68)
    .min(320.0)
    .rest(260.0);
const MIDDLE: Seam =
    Seam::share("overview.middle", 0.54).min(160.0).rest(150.0);
const MACHINE: Seam =
    Seam::share("overview.machine", 0.38).min(260.0).rest(420.0);
const CONVERSION: Seam = Seam::share("overview.conversion", 0.5)
    .min(190.0)
    .rest(210.0);
const LIBRARIES: Seam = Seam::share("overview.libraries", 0.4)
    .min(300.0)
    .rest(320.0);
/// Below this size the panels follow each other.
const WALL: Size = Size::new(860.0, 580.0);
/// The least width of a stream, so that its title is readable.
const TILE: f32 = 210.0;

/// A part of the wall, if somebody may see it.
type Shown<'a> = Option<Element<'a, window::Message>>;

pub(super) fn view<'a>(
    desk: &'a Window,
    kit: &Kit,
) -> Parts<'a, window::Message> {
    let kit = *kit;
    let wall = responsive(move |size| {
        let kit = &kit;
        let part =
            |tile, draw: fn(&'a Window, &Kit) -> Element<'a, Message>| {
                let shown = desk.console.access.shows(tile);
                shown.then(|| draw(desk, kit).map(window::Message::Desk))
            };
        let watching = part(Tile::Watching, watching);
        let needed = part(Tile::Needed, needed);
        let machine = part(Tile::Machine, machine);
        let converter = part(Tile::Conversion, converter);
        let storage = part(Tile::Storage, storage);
        let libraries = part(Tile::Libraries, libraries);
        let day = part(Tile::Day, day);
        let room = size * (1.0 / kit.scale());
        if room.width < WALL.width || room.height < WALL.height {
            let part = |content: Shown<'a>, units: f32| -> Shown<'a> {
                let part = surface(Paint::none(), content?);
                let part = part.width(Length::Fill).height(kit.px(units));
                Some(part.into())
            };
            // Up to three needs are there with their buttons.
            let health = desk.console.health.as_ref();
            let needs = health.map_or(0, |health| health.needs.len());
            let needs = match needs {
                0 => 180.0,
                some => 46.0 + 152.0 * some.min(3) as f32,
            };
            let parts = [
                part(needed, needs),
                part(watching, 320.0),
                part(libraries, 230.0),
                part(storage, 210.0),
                part(machine, 250.0),
                part(converter, 210.0),
                part(day, 200.0),
            ];
            let parts = parts.into_iter().flatten();
            let parts = Column::with_children(parts).spacing(kit.px(7.0));
            return scroll(kit, parts).into();
        }
        let beside = |seam, first: Shown<'a>, second: Shown<'a>| {
            both(first, second, |first, second| {
                split(kit, seam, &desk.panes, first, second)
                    .on_change(window::Message::Moved)
                    .into()
            })
        };
        let below = |seam, first: Shown<'a>, second: Shown<'a>| {
            both(first, second, |first, second| {
                split(kit, seam, &desk.panes, first, second)
                    .down()
                    .on_change(window::Message::Moved)
                    .into()
            })
        };
        let top = beside(WATCHING, watching, needed);
        let middle = beside(CONVERSION, converter, storage);
        let middle = beside(MACHINE, machine, middle);
        let bottom = beside(LIBRARIES, libraries, day);
        below(TOP, top, below(MIDDLE, middle, bottom))
            .unwrap_or_else(|| Space::new().into())
    });
    Parts::new(wall)
}

/// Joins two parts, or takes the only one that there is.
fn both<T>(
    first: Option<T>,
    second: Option<T>,
    join: impl FnOnce(T, T) -> T,
) -> Option<T> {
    match (first, second) {
        (Some(first), Some(second)) => Some(join(first, second)),
        (one, other) => one.or(other),
    }
}

/// Everyone who is watching, each on an image of what is playing.
fn watching<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    // Nobody can watch anything yet.
    if let Some(steps) = first::steps(&desk.console) {
        return beginning(desk, kit, steps);
    }
    let head = bar(kit, "Watching now");
    let Some(now) = &desk.console.activity else {
        return waiting(kit, "Watching now");
    };
    let head = match activity::going_out(now) {
        Some(rate) => head.note(rate),
        None => head,
    };
    if now.watching.is_empty() {
        let nobody = empty(
            kit,
            Icon::Tv,
            "Nobody is watching",
            "Streams appear here as soon as someone presses play.",
        );
        return panel(column![head, nobody]).into();
    }
    let kit = *kit;
    let tiles = responsive(move |size| {
        let kit = &kit;
        let room = (size.width / kit.px(TILE)).floor().max(1.0) as usize;
        // The last place tells how many more there are.
        let all = now.watching.len();
        let shown = if all > room { room.max(2) - 1 } else { all };
        let tiles = now.watching.iter().take(shown);
        let tiles = tiles.map(|one| tile(desk, kit, one));
        let more = (all > shown).then(|| more(kit, all - shown));
        joined(tiles.chain(more))
            .line(tone::well())
            .even()
            .height(Length::Fill)
            .into()
    });
    panel(column![head, tiles]).into()
}

/// What leads to the first film. The next step stands out.
fn beginning<'a>(
    desk: &Window,
    kit: &Kit,
    steps: [Step; 3],
) -> Element<'a, Message> {
    let head = bar(kit, first::title(&steps));
    let next = steps.iter().position(|step| !step.done);
    let steps = steps.into_iter().enumerate().map(|(at, step)| {
        let leads = next == Some(at);
        let side = kit.px(32.0);
        let (paint, sign): (_, Element<'a, Message>) = if step.done {
            let sign = icon(kit, Icon::Check).ink(Ink::Good);
            (Paint::fill(tone::well()), sign.into())
        } else {
            let ink = if leads { Ink::OnLead } else { Ink::Dim };
            let sign = label(kit, (at + 1).to_string()).strong().ink(ink);
            let lead = Paint::fill(kit.ink(Ink::Lead));
            (if leads { lead } else { Paint::well() }, sign.into())
        };
        let sign = surface(paint, sign)
            .width(side)
            .height(side)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center);
        let words = column![
            label(kit, step.title).size(Type::Heading).strong().fill(),
            prose(kit, step.words, Type::Small, Ink::Soft),
        ]
        .width(Length::Fill);
        let remedy = step.remedy.and_then(|remedy| {
            let button = action(kit, remedy.word()?);
            let button = if leads { button.lead() } else { button };
            desk.offer(button, Message::Remedy(remedy))
        });
        let line = Row::new()
            .push(sign)
            .push(words)
            .push(remedy)
            .spacing(kit.px(space::EDGE))
            .align_y(Alignment::Center);
        surface(Paint::none(), line)
            .padding(kit.pad(space::EDGE, space::EDGE))
            .width(Length::Fill)
            .edge(Side::Bottom, tone::seam())
            .into()
    });
    panel(column![head, scroll(kit, Column::with_children(steps))]).into()
}

fn more<'a>(kit: &Kit, count: usize) -> Element<'a, Message> {
    let words = label(kit, format!("{count} more")).size(Type::Heading);
    press(kit, words, |status| {
        Paint::fill(if status.hovered {
            tone::hover()
        } else {
            tone::panel()
        })
    })
    .id("overview:more")
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Alignment::Center)
    .on_press(Message::Open(Page::Activity))
    .into()
}

fn tile<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Watching,
) -> Element<'a, Message> {
    let sign = device(one.device.as_deref(), one.platform.as_deref());
    let who = row![
        icon(kit, sign).ink(Ink::Soft),
        label(kit, activity::who(one))
            .size(Type::Small)
            .ink(Ink::Soft)
            .fill(),
    ]
    .spacing(kit.px(space::SMALL))
    .align_y(Alignment::Center);
    let ink = if one.converted { Ink::Live } else { Ink::Soft };
    let rate = activity::rate(one).unwrap_or_default();
    let how = row![
        label(kit, one.plays.as_str())
            .size(Type::Small)
            .ink(ink)
            .fill(),
        label(kit, rate).size(Type::Small).strong().ink(Ink::Text),
    ];
    let how = surface(Paint::none(), how)
        .width(Length::Fill)
        .padding(Padding::ZERO.top(kit.px(space::SMALL)));
    // The line stays when there is no reason, so that all titles stand on one
    // height.
    let why = one.why.as_deref().unwrap_or("");
    let words = column![
        label(kit, one.title.as_str())
            .size(Type::Title)
            .strong()
            .ink(Ink::Text)
            .fill(),
        who,
        how,
        label(kit, why).size(Type::Small).ink(Ink::Dim).fill(),
    ];
    let words =
        surface(Paint::none(), words)
            .width(Length::Fill)
            .padding(Padding {
                top: 0.0,
                right: kit.px(space::EDGE),
                bottom: kit.px(20.0),
                left: kit.px(space::EDGE),
            });
    let still = backdrop(kit, desk.still(one), words);
    let still = match activity::progress(one) {
        Some(done) => still.progress(done),
        None => still,
    };
    let Some(key) = one.key else {
        return still.into();
    };
    press(kit, still, |_| Paint::none())
        .width(Length::Fill)
        .height(Length::Fill)
        .id(format!("tile:{}:{}", key.user, key.file))
        .on_press(Message::Look(Subject::Stream(key)))
        .into()
}

/// What needs someone, or that all is well.
fn needed<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let Some(health) = &desk.console.health else {
        return waiting(kit, "The server");
    };
    if health.needs.is_empty() {
        return panel(calm(desk, kit)).into();
    }
    let entries = health.needs.iter().enumerate().map(|(i, need)| {
        let tile = surface(Paint::none(), tile_of(desk, kit, i == 0, need))
            .width(Length::Fill);
        if i == 0 {
            tile.into()
        } else {
            tile.edge(Side::Top, tone::warm_seam()).into()
        }
    });
    let entries = scroll(kit, Column::with_children(entries));
    let all = column![bar(kit, health.title()).attention(), entries];
    surface(Paint::fill(tone::warm()), all).fill().into()
}

fn tile_of<'a>(
    desk: &Window,
    kit: &Kit,
    first: bool,
    need: &'a Need,
) -> Element<'a, Message> {
    let said = need.said(desk.console.clock());
    let tile = attention(kit, need.title.as_str(), said);
    match remedy(desk, kit, need) {
        // The heaviest need comes first, and its remedy leads.
        Some(remedy) if first => tile.action(remedy.lead()).tile(),
        Some(remedy) => tile.action(remedy).tile(),
        None => tile.tile(),
    }
}

pub(super) fn remedy<'a>(
    desk: &Window,
    kit: &Kit,
    need: &Need,
) -> Option<Action<'a, Message>> {
    let (remedy, word) = desk.remedy(need)?;
    let looks = remedy == Remedy::LookAgain;
    let busy = looks && desk.console.is_busy("look again");
    Some(
        action(kit, word)
            .busy(busy)
            .on_press(Message::Remedy(remedy)),
    )
}

/// Nothing is wrong. Says so, and what one may want to know then.
fn calm<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let clock = desk.console.clock();
    let health = desk.console.health.as_ref();
    let running = health.and_then(|one| one.running(clock));
    let version = health.map(|one| format!("Version {}", one.version));
    let words = Column::new()
        .push(icon(kit, Icon::Check).size(26.0).ink(Ink::Good))
        .push(
            label(kit, "Everything is well")
                .size(Type::Heading)
                .strong(),
        )
        .push(running.map(|text| label(kit, text).ink(Ink::Soft)))
        .push(version.map(|text| label(kit, text).ink(Ink::Dim)))
        .spacing(kit.px(space::TINY))
        .align_x(Alignment::Center);
    surface(Paint::none(), words)
        .fill()
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
}

fn machine<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let Some(first) = desk.lanes.first() else {
        return waiting(kit, "Machine");
    };
    let clock = *desk.console.clock();
    let longest = desk.lanes.iter().map(|one| one.samples.len()).max();
    let seconds = longest.unwrap_or(0) as i64 * first.every_ms / 1_000;
    let lanes = desk.lanes.iter().map(|one| {
        let line = trace(kit, &one.samples)
            .height(Length::Fill)
            .readout(move |at| one.say(at, &clock));
        lane(kit, one.lane.title.as_str(), line, one.lane.say(one.now))
    });
    let note = lasting(seconds.max(60).unsigned_abs());
    let head = bar(kit, "Machine").note(format!("Last {note}"));
    panel(column![head, Column::with_children(lanes)]).into()
}

fn converter<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let Some(now) = &desk.console.activity else {
        return waiting(kit, "Conversion");
    };
    let head = bar(kit, "Conversion");
    let head = match activity::converter(now) {
        Some(name) => head.note(name),
        None => head,
    };
    let films = now.watching.iter().filter(|one| one.converted);
    let films = films.map(|one| {
        let words = column![
            label(kit, one.user.as_str())
                .size(Type::Small)
                .strong()
                .ink(Ink::Text)
                .fill(),
            label(kit, one.plays.as_str())
                .size(Type::Small)
                .ink(Ink::Soft)
                .fill(),
        ];
        surface(Paint::fill(kit.shade(Shade::Deep)), words)
            .padding(kit.pad(10.0, space::GAP))
            .fill()
            .into()
    });
    let free = now.room.saturating_sub(now.conversions).min(12);
    let free =
        (0..free).map(|_| surface(Paint::well(), Space::new()).fill().into());
    let slots: Vec<Element<'a, Message>> = films.chain(free).collect();
    let slots = (!slots.is_empty()).then(|| {
        Row::with_children(slots)
            .spacing(kit.px(space::TINY))
            .height(Length::Fill)
    });
    let words = prose(kit, activity::room(now), Type::Small, Ink::Soft);
    let content = Column::new()
        .push(slots)
        .push(words)
        .spacing(kit.px(space::GAP))
        .height(Length::Fill);
    let content = surface(Paint::none(), content)
        .padding(kit.px(space::EDGE))
        .fill();
    panel(column![head, content]).into()
}

/// How full the disks are, and with what.
fn storage<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let Some(all) = &desk.console.libraries else {
        return waiting(kit, "Storage");
    };
    let (whole, parts) = all.together();
    if whole.size == 0 {
        let words = "It appears as soon as a library has a folder.";
        let nothing =
            empty(kit, Icon::HardDrive, "No disk is known yet", words);
        return panel(column![bar(kit, "Storage"), nothing]).into();
    }
    let head = bar(kit, "Storage").note(whole.room());
    let mut parts: Vec<_> = parts
        .into_iter()
        .map(|part| {
            let name = part.name.unwrap_or_else(|| "Other files".into());
            Part::used(name, size(part.bytes), part.bytes as f32)
        })
        .collect();
    parts.push(Part::free("Free", size(whole.free), whole.free as f32));
    let names = legend(kit, &parts);
    let crowded = all.crowded().map(|words| {
        row![
            icon(kit, Icon::TriangleAlert)
                .size(15.0)
                .ink(Ink::Attention),
            label(kit, words)
                .size(Type::Small)
                .ink(Ink::Attention)
                .fill(),
        ]
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center)
    });
    let content = Column::new()
        .push(capacity(kit, parts).height(Length::Fill))
        .push(names)
        .push(crowded)
        .spacing(kit.px(space::GAP))
        .height(Length::Fill);
    let content = surface(Paint::none(), content)
        .padding(kit.px(space::EDGE))
        .fill();
    panel(column![head, content]).into()
}

/// Every library in one line each.
fn libraries<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let Some(all) = &desk.console.libraries else {
        return waiting(kit, "Libraries");
    };
    if all.all.is_empty() {
        let words = desk.without_library("Add one with your films or series.");
        let add = Remedy::OpenLibrary { id: String::new() };
        let add =
            desk.offer(action(kit, "Add a library"), Message::Remedy(add));
        let nothing =
            empty(kit, Icon::Library, "There is no library yet", words);
        let nothing = nothing.action(add);
        return panel(column![bar(kit, "Libraries"), nothing]).into();
    }
    let idle = all.idle().next().is_some();
    let every = action(kit, "Scan all").disabled(!idle);
    let every = desk.offer(every, Message::ScanAll);
    let lines = all.all.iter().map(|one| line(desk, kit, one));
    let lines = scroll(kit, Column::with_children(lines));
    panel(column![bar(kit, "Libraries").action(every), lines]).into()
}

fn line<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Library,
) -> Element<'a, Message> {
    let (status, mood) = one.brief(desk.console.clock());
    let small =
        |words: String, ink| label(kit, words).size(Type::Small).ink(ink);
    let problems = match one.problems {
        0 => String::new(),
        1 => "1 problem".into(),
        some => format!("{some} problems"),
    };
    let gap = kit.px(space::GAP);
    // Together they have one column, so that a long status only gives way to
    // problems that there are.
    let status = Row::new()
        .push(small(status, ink(mood)).fill())
        .push(small(problems, Ink::Attention))
        .spacing(gap)
        .width(Length::FillPortion(7));
    let words = Row::new()
        .push(
            label(kit, one.name.as_str())
                .size(Type::Small)
                .strong()
                .width(Length::FillPortion(3)),
        )
        .push(small(one.titles(), Ink::Soft).width(Length::FillPortion(3)))
        .push(status)
        .spacing(gap);
    let share = one.scan.as_ref().and_then(|scan| scan.share());
    ruled(kit, words)
        .progress(share)
        .id(format!("overview:{}", one.id))
        .on_press(Message::Look(Subject::Library(one.id)))
        .into()
}

/// What the server did since yesterday.
fn day<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let Some(day) = &desk.console.day else {
        return waiting(kit, "Last 24 hours");
    };
    let jobs = desk.offer(action(kit, "Jobs"), Message::Open(Page::Jobs));
    let head = bar(kit, "Last 24 hours").action(jobs);
    let head = match day.failures() {
        Some(failures) => head.note(failures),
        None => head,
    };
    let clock = desk.console.clock();
    let lanes = Kind::ALL.map(|kind| {
        let marks = day.marks(kind, clock).into_iter().map(|mark| Block {
            start: mark.start,
            length: mark.length,
            outcome: match mark.went {
                Went::Well => Outcome::Done,
                Went::Failed => Outcome::Failed,
                Went::GoesOn => Outcome::Running,
            },
            words: mark.words.into(),
        });
        (kind.title(), marks.collect())
    });
    let times = desk.times.each_ref().map(String::as_str);
    let lanes = ribbon(kit, lanes, &times);
    panel(column![head, scroll(kit, lanes)]).into()
}

/// A panel whose content is on its way.
fn waiting<'a>(kit: &Kit, title: &'a str) -> Element<'a, Message> {
    let state = loading(kit, "Asking the server", "");
    panel(column![bar(kit, title), state]).into()
}
