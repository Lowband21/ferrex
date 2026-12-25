//! Who is watching, with the reason for every conversion.

use super::{Gallery, Message, note, overview, who};
use ferrex_player_kit::instrument::{amount, taper, trace};
use ferrex_player_kit::paint::{Paint, Side};
use ferrex_player_kit::seam::Seam;
use ferrex_player_kit::workbench::inspector_seam;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, artwork, attention, backdrop, bar, ends,
    facts, footer, label, ruled, scroll, space, split, statement, surface,
    tone,
};
use iced::widget::{Column, column, responsive, row};
use iced::{Element, Length, Padding, Size};

const INSPECTOR: Seam = inspector_seam("activity.inspector");
const TOP: Seam = Seam::units("activity.top", 412.0).min(230.0).rest(280.0);
const DAY: Seam = Seam::units("activity.day", 176.0).min(120.0).rest(150.0);
const MACHINE: Seam =
    Seam::share("activity.machine", 0.52).min(290.0).rest(340.0);

pub fn view(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let main = responsive(move |size| {
        let head = column![
            statement(kit, "Running. Two things need you.")
                .note("Up 12 days · Films is being scanned", Ink::Dim),
            warnings(kit),
        ];
        let wide = size.width / kit.scale() >= 700.0;
        if !wide || size.height / kit.scale() < 640.0 {
            let part = |content, units: f32| {
                surface(Paint::none(), content)
                    .width(Length::Fill)
                    .height(kit.px(units))
            };
            let parts = column![
                head,
                watching(app, wide),
                part(overview::machine(app), 214.0),
                part(overview::libraries(app), 206.0),
                part(overview::day(app), 180.0),
            ]
            .spacing(kit.px(7.0));
            return scroll(kit, parts).into();
        }
        let middle = split(
            kit,
            MACHINE,
            &app.panes,
            overview::machine(app),
            overview::libraries(app),
        )
        .on_change(Message::Pane);
        let lower = split(kit, DAY, &app.panes, middle, overview::day(app))
            .down()
            .second()
            .on_change(Message::Pane);
        let top = column![
            head,
            surface(Paint::none(), watching(app, true))
                .fill()
                .padding(Padding::ZERO.top(kit.px(12.0))),
        ];
        let top = surface(Paint::fill(tone::CANVAS), top).fill();
        split(kit, TOP, &app.panes, top, lower)
            .down()
            .on_change(Message::Pane)
            .into()
    });
    let bench = app.bench(main);
    match app.stream {
        Some(_) => bench
            .inspector(INSPECTOR, stream(app), Message::Stream(None))
            .into(),
        None => bench.into(),
    }
}

fn warnings(kit: &Kit) -> Element<'_, Message> {
    let nothing = Message::Nothing;
    let folder = attention(
        kit,
        "The Series 2 folder is not answering",
        "Since 19:42. Its 1,204 episodes stay in the library for 7 days.",
    )
    .action(
        action(kit, "Check again")
            .lead()
            .id("check")
            .on_press(nothing.clone()),
    )
    .action(
        action(kit, "Open Series")
            .id("open")
            .on_press(nothing.clone()),
    );
    let backup = attention(
        kit,
        "The last backup is 9 days old",
        "/backup is full, so last night's could not be written.",
    )
    .action(
        action(kit, "Back up now")
            .id("backup")
            .on_press(nothing.clone()),
    )
    .action(action(kit, "Change folder").id("change").on_press(nothing));
    column![folder, backup].into()
}

fn watching(app: &Gallery, wide: bool) -> Element<'_, Message> {
    let kit = &app.kit;
    let art = &app.art;
    let streams = [
        (
            &art.arrival[0],
            "Arrival",
            "1:12 of 1:56",
            Icon::Tv,
            "Anna · Living room",
            ("Original", Ink::Soft),
            "",
            "38 Mb/s",
            0.62,
        ),
        (
            &art.spirited[0],
            "Spirited Away",
            "0:48 of 2:05",
            Icon::Smartphone,
            "Ben · Pixel 9",
            ("1080p, HDR kept", Ink::Live),
            "Connection carries 18 Mb/s",
            "12 Mb/s",
            0.38,
        ),
        (
            &art.truman[0],
            "The Truman Show",
            "0:05 of 1:43",
            Icon::Monitor,
            "Clara · Study",
            ("Sound converted", Ink::Soft),
            "TrueHD cannot be played there",
            "24 Mb/s",
            0.05,
        ),
    ];
    let rows = streams.into_iter().enumerate().map(|(index, one)| {
        let (poster, name, place, sign, person, how, why, rate, share) = one;
        let selected = app.stream == Some(index);
        let kit = &kit.lit(selected);
        let (how, ink) = how;
        let size = Size::new(kit.px(32.0).into(), kit.px(48.0).into());
        let poster = artwork(kit, Some(poster.clone()), "", size);
        let film = column![
            label(kit, name).strong().ink(Ink::Text).fill(),
            label(kit, place).size(Type::Small).ink(Ink::Dim).fill(),
        ];
        // Without a reason the only line stands in the middle of the row.
        let why = (!why.is_empty())
            .then(|| label(kit, why).size(Type::Small).ink(Ink::Dim).fill());
        let reason = Column::new()
            .push(label(kit, how).size(Type::Small).ink(ink).fill())
            .push(why);
        let rate = label(kit, rate).size(Type::Small).strong().ink(Ink::Text);
        let words = if wide {
            row![
                poster,
                film.width(Length::FillPortion(6)),
                surface(Paint::none(), who(kit, sign, person))
                    .width(Length::FillPortion(5)),
                reason.width(Length::FillPortion(9)),
                rate,
            ]
        } else {
            let film = film.push(who(kit, sign, person)).width(Length::Fill);
            row![poster, film, rate]
        };
        ruled(kit, words.spacing(kit.px(14.0)).align_y(iced::Center))
            .height(if wide { 58.0 } else { 76.0 })
            .selected(selected)
            .progress(Some(share))
            .track()
            .id(format!("stream:{index}"))
            .on_press(Message::Stream(Some(index)))
            .into()
    });
    let head = bar(kit, "Watching now")
        .note("74 Mb/s going out · 1 of about 4 conversions in use")
        .action(action(kit, "History").on_press(Message::Nothing));
    surface(
        Paint::fill(tone::PANEL).edge(Side::Top, tone::SEAM),
        Column::new().push(head).extend(rows),
    )
    .width(Length::Fill)
    .into()
}

fn stream(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let title = column![
        label(kit, "Spirited Away")
            .size(Type::Title)
            .strong()
            .ink(Ink::Text)
            .fill(),
        label(kit, "Ben on Pixel 9 · 0:48 of 2:05")
            .size(Type::Small)
            .ink(Ink::Soft)
            .fill(),
    ];
    let title = surface(Paint::none(), title)
        .width(Length::Fill)
        .padding(kit.pad(12.0, space::EDGE));
    let head = backdrop(kit, Some(app.art.spirited[1].clone()), title)
        .onto(tone::RAISED)
        .height(kit.px(162.0));
    let step = |name, rate, about, shape: Element<'static, Message>| {
        let names = ends(
            label(kit, name)
                .size(Type::Small)
                .strong()
                .ink(Ink::Text)
                .fill(),
            label(kit, rate).size(Type::Small).strong().ink(Ink::Text),
        );
        let about = label(kit, about).size(Type::Small).ink(Ink::Soft).fill();
        let words = column![names, about];
        surface(Paint::none(), column![words, shape].spacing(kit.px(7.0)))
            .width(Length::Fill)
            .padding(kit.pad(9.0, space::EDGE))
    };
    let path = column![
        step("File", "61 Mb/s", "4K HEVC, HDR10", amount(kit, 1.0, false)),
        step(
            "Intel UHD 630",
            "",
            "1080p HEVC, HDR kept. 4.1 times film speed",
            taper(kit, 1.0, 0.2).into(),
        ),
        step(
            "Pixel 9",
            "12 Mb/s",
            "Receives 1080p HDR",
            amount(kit, 0.2, true)
        ),
    ];
    let part = |content: Element<'static, Message>| {
        surface(Paint::none(), content)
            .width(Length::Fill)
            .padding(kit.pad(12.0, space::EDGE))
            .edge(Side::Top, tone::SEAM)
    };
    let why = part(note(
        kit,
        "Why it is converted",
        "The phone's connection carries 18 Mb/s. The original needs 61.",
    ));
    let line = trace(kit, &app.samples[5]).height(kit.px(64.0));
    let connection = column![
        ends(
            label(kit, "Connection")
                .size(Type::Small)
                .strong()
                .ink(Ink::Text),
            label(kit, "Last 10 minutes")
                .size(Type::Small)
                .ink(Ink::Dim),
        ),
        line,
        facts(
            kit,
            [
                ("Sound", "Original, 5.1".into()),
                ("Subtitles", "English, sent separately".into()),
                ("Started", "19:10, on mobile data".into()),
            ]
        ),
    ]
    .spacing(kit.px(10.0));
    let connection = surface(Paint::none(), connection)
        .width(Length::Fill)
        .padding(kit.pad(12.0, space::EDGE))
        .edge(Side::Top, tone::SEAM);
    let body = scroll(
        kit,
        column![
            head,
            surface(Paint::none(), path)
                .width(Length::Fill)
                .edge(Side::Top, tone::SEAM),
            why,
            connection
        ],
    );
    let actions = footer(
        kit,
        [
            action(kit, "Message").on_press(Message::Nothing),
            action(kit, "Pause").on_press(Message::Nothing),
            action(kit, "Stop")
                .danger()
                .id("stop")
                .on_press(Message::Ask(true)),
        ],
    );
    column![body, actions].into()
}
