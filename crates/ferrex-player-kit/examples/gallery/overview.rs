//! The wall of large tiles that the console opens on.

use super::{Gallery, Message, Page, fixtures, who};
use ferrex_player_kit::instrument::{capacity, lane, legend, ribbon, trace};
use ferrex_player_kit::paint::{Paint, Side};
use ferrex_player_kit::seam::Seam;
use ferrex_player_kit::{
    Icon, Ink, Type, action, attention, backdrop, bar, label, panel, press,
    prose, ruled, scroll, space, split, surface, tone,
};
use iced::widget::{Column, Row, column, responsive, row};
use iced::{Element, Length, Padding};

const TOP: Seam = Seam::share("overview.top", 0.43).min(250.0).rest(360.0);
const BOTTOM: Seam =
    Seam::units("overview.bottom", 206.0).min(150.0).rest(160.0);
const WATCHING: Seam = Seam::share("overview.watching", 0.68)
    .min(420.0)
    .rest(260.0);
const MACHINE: Seam =
    Seam::share("overview.machine", 0.38).min(290.0).rest(440.0);
const CONVERTER: Seam = Seam::share("overview.converter", 0.5)
    .min(210.0)
    .rest(210.0);
const LIBRARIES: Seam = Seam::share("overview.libraries", 0.4)
    .min(360.0)
    .rest(320.0);

pub fn view(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    // A wall needs room. On a narrow page the same panels follow each other.
    let wall = responsive(move |size| {
        if size.width / kit.scale() < 760.0 {
            let part = |content, units: f32| {
                surface(Paint::none(), content)
                    .width(Length::Fill)
                    .height(kit.px(units))
                    .into()
            };
            let parts = [
                part(needed(app), 330.0),
                part(watching(app), 350.0),
                part(machine(app), 244.0),
                part(converter(app), 200.0),
                part(storage(app), 220.0),
                part(libraries(app), 206.0),
                part(day(app), 190.0),
            ];
            let parts = Column::with_children(parts).spacing(kit.px(7.0));
            return scroll(kit, parts).into();
        }
        let top = split(kit, WATCHING, &app.panes, watching(app), needed(app))
            .on_change(Message::Pane);
        let side =
            split(kit, CONVERTER, &app.panes, converter(app), storage(app))
                .on_change(Message::Pane);
        let middle = split(kit, MACHINE, &app.panes, machine(app), side)
            .on_change(Message::Pane);
        let bottom =
            split(kit, LIBRARIES, &app.panes, libraries(app), day(app))
                .on_change(Message::Pane);
        let lower = split(kit, BOTTOM, &app.panes, middle, bottom)
            .down()
            .second()
            .on_change(Message::Pane);
        split(kit, TOP, &app.panes, top, lower)
            .down()
            .on_change(Message::Pane)
            .into()
    });
    app.bench(wall).into()
}

/// Everyone who is watching, each on a still of the film.
fn watching(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let art = &app.art;
    let tiles = [
        (
            &art.arrival,
            "Arrival",
            Icon::Tv,
            "Anna · Living room",
            ("Original", Ink::Soft),
            "",
            "38 Mb/s",
            0.62,
        ),
        (
            &art.spirited,
            "Spirited Away",
            Icon::Smartphone,
            "Ben · Pixel 9",
            ("1080p, HDR kept", Ink::Live),
            "Connection carries 18 Mb/s",
            "12 Mb/s",
            0.38,
        ),
        (
            &art.truman,
            "The Truman Show",
            Icon::Monitor,
            "Clara · Study",
            ("Sound converted", Ink::Soft),
            "TrueHD cannot be played there",
            "24 Mb/s",
            0.05,
        ),
    ];
    let tiles = tiles.into_iter().enumerate().map(
        |(index, (art, name, sign, person, how, why, rate, share))| {
            let (how, ink) = how;
            let words = column![
                label(kit, name)
                    .size(Type::Title)
                    .strong()
                    .ink(Ink::Text)
                    .fill(),
                who(kit, sign, person),
                surface(
                    Paint::none(),
                    row![
                        label(kit, how).size(Type::Small).ink(ink).fill(),
                        label(kit, rate)
                            .size(Type::Small)
                            .strong()
                            .ink(Ink::Text),
                    ]
                )
                .width(Length::Fill)
                .padding(Padding::ZERO.top(kit.px(8.0))),
                label(kit, why).size(Type::Small).ink(Ink::Dim).fill(),
            ];
            let words = surface(Paint::none(), words)
                .width(Length::Fill)
                .padding(Padding {
                    top: 0.0,
                    right: kit.px(space::EDGE),
                    bottom: kit.px(20.0),
                    left: kit.px(space::EDGE),
                });
            let still =
                backdrop(kit, Some(art[1].clone()), words).progress(share);
            press(kit, still, |_| Paint::none())
                .width(Length::Fill)
                .height(Length::Fill)
                .id(format!("tile:{index}"))
                .on_press(Message::Go(Page::Activity))
                .into()
        },
    );
    let tiles = Row::with_children(tiles).spacing(1.0).height(Length::Fill);
    panel(column![
        bar(kit, "Watching now").note("74 Mb/s going out"),
        surface(Paint::fill(tone::well()), tiles).fill(),
    ])
    .into()
}

/// What needs the owner.
fn needed(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let folder = attention(
        kit,
        "The Series 2 folder is not answering",
        "Since 19:42. Its 1,204 episodes stay in the library for 7 days.",
    )
    .action(
        action(kit, "Check again")
            .lead()
            .id("check")
            .on_press(Message::Nothing),
    )
    .tile();
    let backup =
        attention(kit, "The last backup is 9 days old", "/backup is full.")
            .action(action(kit, "Change folder").on_press(Message::Nothing))
            .tile();
    let backup = surface(Paint::none(), backup)
        .width(Length::Fill)
        .edge(Side::Top, tone::warm_seam());
    surface(
        Paint::fill(tone::warm()),
        column![
            bar(kit, "Two things need you").attention(),
            scroll(kit, column![folder, backup]),
        ],
    )
    .fill()
    .into()
}

/// The five lines of the machine.
pub fn machine(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let lines = [
        ("Processor", "22%"),
        ("Memory", "5.1 of 10 GB"),
        ("Graphics", "31%"),
        ("Disk", "84 MB/s"),
        ("Sending", "74 Mb/s"),
    ];
    let lines =
        lines
            .into_iter()
            .zip(&app.samples)
            .map(|((name, value), samples)| {
                let trace = trace(kit, samples).readout(move |index| {
                    let minutes = (samples.len() - 1 - index) * 15 / 89;
                    let share = (samples[index] * 100.0).round();
                    format!("{share}%, {minutes} min ago")
                });
                lane(kit, name, trace, value)
            });
    panel(
        Column::new()
            .push(bar(kit, "Machine").note("Last 15 minutes"))
            .extend(lines),
    )
    .into()
}

fn converter(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let slots = capacity(kit, fixtures::converter()).named();
    let words =
        prose(kit, "Room for about 3 more films", Type::Body, Ink::Soft);
    let body =
        surface(Paint::none(), column![slots, words].spacing(kit.px(10.0)))
            .fill()
            .padding(kit.pad(16.0, space::EDGE));
    panel(column![bar(kit, "Converter").note("Intel UHD 630"), body]).into()
}

fn storage(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let parts = fixtures::storage();
    let names = legend(kit, &parts);
    let blocks = capacity(kit, parts);
    let body =
        surface(Paint::none(), column![blocks, names].spacing(kit.px(12.0)))
            .fill()
            .padding(kit.pad(16.0, space::EDGE));
    panel(column![bar(kit, "Storage").note("9.8 of 14 TB"), body]).into()
}

pub fn libraries(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let rows = fixtures::LIBRARIES.iter().enumerate().map(|(index, one)| {
        let count = format!("{} {}", one.count, one.unit);
        let words = row![
            label(kit, one.name)
                .size(Type::Small)
                .strong()
                .width(kit.px(86.0)),
            label(kit, count)
                .size(Type::Small)
                .ink(Ink::Soft)
                .width(kit.px(76.0)),
            label(kit, one.state).size(Type::Small).ink(one.ink).fill(),
            label(kit, one.problem)
                .size(Type::Small)
                .ink(Ink::Attention),
        ]
        .spacing(kit.px(14.0));
        let row = ruled(kit, words)
            .height(36.0)
            .fill()
            .progress(one.progress)
            .id(format!("library:{index}"))
            .on_press(Message::Go(Page::Libraries));
        if index == 0 { row.first() } else { row }.into()
    });
    let head = bar(kit, "Libraries").action(
        action(kit, "Scan all")
            .id("scan")
            .on_press(Message::Nothing),
    );
    panel(Column::new().push(head).extend(rows)).into()
}

pub fn day(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let times = ["20:00", "02:00", "08:00", "14:00", "Now"];
    panel(column![
        bar(kit, "Last 24 hours").note("1 job failed"),
        ribbon(kit, fixtures::day(), &times),
    ])
    .into()
}
