//! Is all well, who is watching, and what needs someone.

use super::{Parts, device};
use crate::window::{self, Window};
use ferrex_api_types::api::types::playback::Watching;
use ferrex_console::{
    activity,
    clock::lasting,
    desk::{Message, Subject},
    health::{Need, Remedy},
    page::Page,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Seam, Shade, Type,
    action::{Action, action},
    attention, backdrop, bar, empty, icon,
    instrument::{lane, trace},
    joined, label, loading,
    paint::{Paint, Side},
    panel, press, prose, scroll, space, split, surface, tone,
};
use iced::{
    Alignment, Element, Length, Padding,
    widget::{Column, Row, Space, column, responsive, row},
};

const TOP: Seam = Seam::share("overview.top", 0.45).min(230.0).rest(230.0);
const WATCHING: Seam = Seam::share("overview.watching", 0.68)
    .min(320.0)
    .rest(260.0);
const MACHINE: Seam =
    Seam::share("overview.machine", 0.55).min(280.0).rest(260.0);
/// Below this width the panels follow each other.
const WALL: f32 = 760.0;
/// The least width of a stream, so that its title is readable.
const TILE: f32 = 210.0;

pub(super) fn view<'a>(
    desk: &'a Window,
    kit: &Kit,
) -> Parts<'a, window::Message> {
    let kit = *kit;
    let wall = responsive(move |size| {
        let kit = &kit;
        let [watching, needed, machine, converter] = [
            watching(desk, kit),
            needed(desk, kit),
            machine(desk, kit),
            converter(desk, kit),
        ]
        .map(|part| part.map(window::Message::Desk));
        if size.width / kit.scale() < WALL {
            let part = |content: Element<'a, window::Message>, units: f32| {
                surface(Paint::none(), content)
                    .width(Length::Fill)
                    .height(kit.px(units))
                    .into()
            };
            let parts = [
                part(needed, 300.0),
                part(watching, 320.0),
                part(machine, 250.0),
                part(converter, 210.0),
            ];
            let parts = Column::with_children(parts).spacing(kit.px(7.0));
            return scroll(kit, parts).into();
        }
        let panes = &desk.panes;
        let moved = window::Message::Moved;
        let top =
            split(kit, WATCHING, panes, watching, needed).on_change(moved);
        let below =
            split(kit, MACHINE, panes, machine, converter).on_change(moved);
        split(kit, TOP, panes, top, below)
            .down()
            .on_change(moved)
            .into()
    });
    Parts::new(wall)
}

/// Everyone who is watching, each on an image of what is playing.
fn watching<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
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
            .line(tone::WELL)
            .even()
            .height(Length::Fill)
            .into()
    });
    panel(column![head, tiles]).into()
}

fn more<'a>(kit: &Kit, count: usize) -> Element<'a, Message> {
    let words = label(kit, format!("{count} more")).size(Type::Heading);
    press(kit, words, |status| {
        Paint::fill(if status.hovered {
            tone::HOVER
        } else {
            tone::PANEL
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
    let still = backdrop(kit, desk.picture(one.backdrop), words);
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
            tile.edge(Side::Top, tone::WARM_SEAM).into()
        }
    });
    let entries = scroll(kit, Column::with_children(entries));
    let all = column![bar(kit, health.title()).attention(), entries];
    surface(Paint::fill(tone::WARM), all).fill().into()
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

fn remedy<'a>(
    desk: &Window,
    kit: &Kit,
    need: &Need,
) -> Option<Action<'a, Message>> {
    let remedy = need.remedy.clone()?;
    let word = remedy.word()?;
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

/// A panel whose content is on its way.
fn waiting<'a>(kit: &Kit, title: &'a str) -> Element<'a, Message> {
    let state = loading(kit, "Asking the server", "");
    panel(column![bar(kit, title), state]).into()
}
