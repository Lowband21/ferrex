//! Every part by itself, in the states it can have.

use super::{Gallery, Message, Page, fixtures};
use ferrex_player_kit::field;
use ferrex_player_kit::instrument::meter;
use ferrex_player_kit::notice::News;
use ferrex_player_kit::paint::Paint;
use ferrex_player_kit::{
    Icon, Ink, Kit, Shade, Source, Type, action, actions, attention, bar, cell,
    changes, chips, choice, decision, dialog, done, empty, entry, failed, icon,
    item, label, loading, menu, panel, pin, prose, ruled, sample, scroll,
    segments, setting, slider, space, statement, surface, switch, tabs, tip,
    toast, toggle, tone, wheel,
};
use iced::widget::{Column, Row, Space, column, responsive, row};
use iced::{Alignment, Element, Length};

pub fn view(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let sheet = responsive(move |size| {
        let columns = if size.width / kit.scale() < 700.0 {
            1
        } else {
            2
        };
        let parts = [
            tones(kit),
            words(kit),
            buttons(kit),
            choices(app),
            fields(app),
            rows(kit),
            places(kit),
            menus(kit),
            states(kit),
        ];
        let mut sides: Vec<Column<'_, Message>> = (0..columns)
            .map(|_| Column::new().spacing(kit.px(7.0)).width(Length::Fill))
            .collect();
        for part in parts {
            // The first side takes the next part and goes to the end.
            let side = sides.remove(0).push(part);
            sides.push(side);
        }
        let sides = Row::with_children(sides.into_iter().map(Element::from))
            .spacing(kit.px(7.0));
        scroll(kit, sides).id("parts").into()
    });
    let head = statement(kit, "Parts")
        .note("Every component in its states", Ink::Dim)
        .trail(actions(
            kit,
            [
                action(kit, "Review").on_press(Message::Go(Page::Review)),
                action(kit, "Table").on_press(Message::Go(Page::Catalog)),
            ],
        ));
    app.bench(column![head, sheet]).into()
}

/// What has to give way when a page is narrow.
pub fn bars(kit: &Kit) -> Element<'_, Message> {
    let one = |word| action(kit, word).on_press(Message::Nothing);
    let choose = |words| {
        let last = one("Use The Fall (2006)").lead();
        decision(kit, words, [one("Keep as new"), one("Ignore"), last])
    };
    let title = "14 files or folders could not be used";
    let detail = "They are missing until that is solved.";
    let bars: [Element<'_, Message>; 8] = [
        statement(kit, "The last backup is from yesterday 04:00")
            .note("Next one tomorrow 04:00", Ink::Dim)
            .trail(actions(
                kit,
                [one("Bring one in"), one("Back up now").lead()],
            ))
            .into(),
        attention(kit, title, detail)
            .action(one("Look at them"))
            .into(),
        attention(kit, "The last backup is 9 days old", "/backup is full.")
            .action(one("Try again"))
            .action(one("Change folder"))
            .into(),
        statement(kit, "Two films have this title")
            .note("The length points to the older one", Ink::Dim)
            .into(),
        choose("").into(),
        choose("Scans keep your choice.").into(),
        changes(
            kit,
            "2 changes",
            "Apply at once. Nothing restarts.",
            Message::Discard,
            Some(Message::Apply),
        )
        .into(),
        // Each action is longer than half of a narrow bar.
        decision(
            kit,
            "",
            [
                one("Keep the title that is there now"),
                one("Replace it with this one").lead(),
            ],
        )
        .into(),
    ];
    panel(Column::with_children(bars).spacing(kit.px(space::EDGE))).into()
}

/// A panel around some examples.
fn part<'a>(
    kit: &Kit,
    name: &'a str,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let content = surface(Paint::none(), content)
        .width(Length::Fill)
        .padding(kit.pad(16.0, space::EDGE));
    surface(Paint::fill(tone::panel()), column![bar(kit, name), content])
        .width(Length::Fill)
        .into()
}

fn tones(kit: &Kit) -> Element<'_, Message> {
    let tones = [
        ("Well", tone::well()),
        ("Canvas", tone::canvas()),
        ("Track", tone::track()),
        ("Panel", tone::panel()),
        ("Raised", tone::raised()),
        ("Hover", tone::hover()),
        ("Selected", tone::selected()),
        ("Pressed", tone::pressed()),
    ];
    let square = |name: &'static str, color| {
        surface(
            Paint::fill(color),
            label(kit, name).size(Type::Fine).ink(Ink::Soft),
        )
        .width(Length::Fill)
        .height(kit.px(48.0))
        .padding(kit.px(6.0))
        .align_y(Alignment::End)
        .outline(tone::seam_strong())
        .into()
    };
    let tones = tones.into_iter().map(|(name, color)| square(name, color));
    let inks = [
        ("Text", Ink::Text),
        ("Soft", Ink::Soft),
        ("Dim", Ink::Dim),
        ("Live", Ink::Live),
        ("Lead", Ink::Lead),
        ("Attention", Ink::Attention),
        ("Danger", Ink::Danger),
        ("Good", Ink::Good),
    ];
    let inks = inks.into_iter().map(|(name, ink)| {
        label(kit, name).size(Type::Small).ink(ink).fill().into()
    });
    let shades = [
        Shade::Full,
        Shade::Strong,
        Shade::Quiet,
        Shade::Deep,
        Shade::Faint,
    ];
    let shades = shades.into_iter().map(|shade| {
        surface(Paint::fill(kit.shade(shade)), Space::new())
            .width(Length::Fill)
            .height(kit.px(14.0))
            .into()
    });
    let content = column![
        Row::with_children(tones),
        Row::with_children(inks),
        Row::with_children(shades).spacing(3.0),
    ]
    .spacing(kit.px(12.0));
    part(kit, "Tones and meanings", content)
}

fn words(kit: &Kit) -> Element<'_, Message> {
    let sizes = [
        (Type::Statement, "Statement 24"),
        (Type::Title, "Title 20"),
        (Type::Heading, "Heading 17"),
        (Type::Body, "Body 14"),
        (Type::Small, "Small 13"),
        (Type::Fine, "Fine 12"),
        (Type::Label, "Label 11"),
    ];
    let sizes = sizes.into_iter().map(|(size, name)| {
        row![
            label(kit, name).size(size).strong(),
            label(kit, "0123456789 11:11")
                .size(size)
                .ink(Ink::Soft)
                .fill(),
        ]
        .spacing(kit.px(16.0))
        .align_y(Alignment::Center)
        .into()
    });
    let long = "/mnt/media/Films/The Fall (2006)/The.Fall.1080p.BluRay.mkv";
    let cut = column![
        label(kit, long)
            .size(Type::Small)
            .ink(Ink::Soft)
            .width(260.0),
        label(kit, long)
            .size(Type::Small)
            .ink(Ink::Soft)
            .elide(ferrex_player_kit::Elide::Middle)
            .width(260.0),
    ];
    let content = Column::with_children(sizes).push(cut).spacing(kit.px(4.0));
    part(kit, "Type", content)
}

fn buttons(kit: &Kit) -> Element<'_, Message> {
    let nothing = Message::Nothing;
    let line = |parts: Vec<Element<'static, Message>>| {
        Row::with_children(parts)
            .spacing(kit.px(8.0))
            .align_y(Alignment::Center)
            .wrap()
            .vertical_spacing(kit.px(8.0))
    };
    let plain = |name| action(kit, name).on_press(nothing.clone());
    let content = column![
        line(vec![
            plain("Check again").lead().id("lead").into(),
            plain("Change folder").id("plain").into(),
            plain("Look again").bare().id("bare").into(),
            plain("Not now").quiet().id("quiet").into(),
            plain("Stop scan").danger().id("danger").into(),
        ]),
        line(vec![
            action(kit, "Apply").lead().into(),
            action(kit, "Pause").into(),
            action(kit, "Stop").danger().into(),
            plain("Testing").busy(true).into(),
            plain("Applying").lead().busy(true).into(),
        ]),
        line(vec![
            actions(kit, [plain("Pause"), plain("Stop scan")]).into(),
            plain("Settings")
                .only_icon(Icon::SlidersVertical)
                .id("sign")
                .into(),
            plain("Add").icon(Icon::Plus).into(),
        ]),
    ]
    .spacing(kit.px(12.0));
    part(kit, "Actions", content)
}

fn choices(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let named = |name: &'static str, control: Element<'static, Message>| {
        row![
            label(kit, name).ink(Ink::Text).width(kit.px(140.0)),
            control
        ]
        .spacing(kit.px(14.0))
        .align_y(Alignment::Center)
    };
    let films = std::iter::once((0, "Automatic (4)".to_owned()))
        .chain((1..=8).map(|films| (films, films.to_string())));
    let content = column![
        named(
            "Convert films",
            row![
                switch(kit, app.convert, Message::Convert).id("convert"),
                switch(kit, false, Message::Convert),
                switch(kit, true, Message::Convert).disabled(true),
            ]
            .spacing(kit.px(20.0))
            .into(),
        ),
        named(
            "At the same time",
            choice(kit, films, Some(&app.at_once), Message::AtOnce)
                .id("films")
                .into(),
        ),
        named(
            "Largest picture",
            segments(
                kit,
                [
                    (fixtures::Picture::Uhd, "4K"),
                    (fixtures::Picture::Full, "1080p"),
                    (fixtures::Picture::Small, "720p"),
                ],
                &app.picture,
                Message::Picture,
            )
            .id("picture")
            .into(),
        ),
        named(
            "Poster spacing",
            slider(kit, 0.0..=80.0, app.space, Message::Space)
                .rest(24.0)
                .id("space")
                .into(),
        ),
        named(
            "Colors that go together",
            row![
                wheel(kit, app.colors, Message::Colors)
                    .side(168.0)
                    .id("wheel"),
                sample(kit, app.colors.into(), 104.0),
            ]
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center)
            .into(),
        ),
        named(
            "Genres",
            row![
                toggle(kit, "Drama", app.drama, Message::Genre),
                toggle(kit, "Comedy", false, Message::Nothing),
            ]
            .spacing(kit.px(8.0))
            .into(),
        ),
        switch(kit, app.convert, Message::Convert)
            .named("Convert films that a device cannot play as they are"),
        row![
            label(kit, "Skip files ending in")
                .ink(Ink::Text)
                .width(kit.px(140.0)),
            chips(kit, &app.skip).on_remove(Message::RemoveSkip).draft(
                &app.skip_draft,
                "Add",
                Message::Skip,
                Message::AddSkip,
            ),
        ]
        .spacing(kit.px(14.0))
        .align_y(Alignment::Center),
    ]
    .spacing(kit.px(12.0));
    part(kit, "Choices", content)
}

fn fields(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let content = column![
        field::text(kit, &app.find)
            .placeholder("Title, year or a TMDB link")
            .icon(Icon::Search)
            .id("text")
            .on_input(Message::Find),
        row![
            field::number(kit, &app.every, "minutes")
                .id("number")
                .on_input(Message::Every)
                .on_step(Message::Step),
            field::number(kit, "90", "minutes")
                .on_input(Message::Every)
                .problem(Some("At most 60 minutes")),
        ]
        .spacing(kit.px(12.0)),
        field::secret(kit, &app.secret, app.revealed, Message::Reveal)
            .id("secret")
            .on_input(Message::Secret),
        pin(kit, &app.pin, 4..=8)
            .id("pin")
            .on_input(Message::Pin)
            .then(action(kit, "Continue").lead().on_press(Message::Nothing)),
        field::path(kit, "/mnt/media/films", Message::Nothing)
            .on_input(Message::Find),
        field::text(kit, "/mnt/media").locked(true),
    ]
    .spacing(kit.px(12.0));
    part(kit, "Inputs", content)
}

fn rows(kit: &Kit) -> Element<'_, Message> {
    let one = |name, detail, ink| {
        entry(kit, name)
            .icon(Icon::Folder)
            .detail(detail, ink)
            .on_press(Message::Nothing)
    };
    let sources = [
        Source::Default,
        Source::Here,
        Source::Declared("NixOS".into()),
        Source::Locked("Locked in NixOS".into()),
        Source::Pending,
    ];
    let sources = sources
        .into_iter()
        .map(|one| ferrex_player_kit::setting::source(kit, one));
    let sources = Row::with_children(sources)
        .spacing(kit.px(18.0))
        .wrap()
        .vertical_spacing(kit.px(6.0));
    let content = column![
        one("Films", "Scanning, 41%", Ink::Live)
            .aside("3,412", "titles")
            .selected(true)
            .progress(Some(0.41))
            .first(),
        one("Series", "Folder missing", Ink::Attention)
            .aside("214", "shows")
            .id("row"),
        ruled(kit, label(kit, "A plain row").ink(Ink::Text)),
        setting(kit, "Full check", switch(kit, true, Message::Convert),)
            .help("Catches anything the timer missed")
            .source(Source::Here),
        ruled(kit, sources).height(58.0),
    ];
    surface(
        Paint::fill(tone::panel()),
        column![bar(kit, "Rows"), content],
    )
    .width(Length::Fill)
    .into()
}

fn places(kit: &Kit) -> Element<'_, Message> {
    let tab =
        |name, on| cell(kit, name).selected(on).on_press(Message::Nothing);
    let sign = tip(
        kit,
        icon(kit, Icon::Info).ink(Ink::Dim),
        "A hint explains what a sign means.",
    );
    let content = column![
        tabs(
            kit,
            [
                tab("Folders", false),
                tab("Scanning", true),
                tab("Who can watch", false),
                tab("Problems", false).note("4", Ink::Attention),
            ]
        ),
        row![
            label(kit, "Disk").size(Type::Small).width(kit.px(60.0)),
            meter(kit, 0.62)
        ]
        .spacing(kit.px(12.0))
        .align_y(Alignment::Center),
        row![
            sign,
            prose(
                kit,
                "Text that runs over several lines keeps a calm line height \
                 and never leaves its panel.",
                Type::Small,
                Ink::Soft,
            )
        ]
        .spacing(kit.px(10.0)),
    ]
    .spacing(kit.px(14.0));
    part(kit, "Tabs, meters and hints", content)
}

fn menus(kit: &Kit) -> Element<'_, Message> {
    let one = |words| item(kit, words).on_press(Message::Nothing);
    let list = menu(
        kit,
        [
            one("Play from the start").icon(Icon::RotateCcw),
            one("Add to a collection").icon(Icon::Plus).detail("3"),
            item(kit, "Send to a device")
                .icon(Icon::Cast)
                .remark("No other device is turned on"),
        ],
    )
    .then([one("Remove from the list").icon(Icon::Trash2).danger()]);
    let news = |news, words| {
        toast(kit, news, words)
            .on_press_maybe(Some(Message::Nothing))
            .on_close(Message::Nothing)
    };
    let content = column![
        list,
        news(News::Good, "Films was scanned. 3 titles are new."),
        news(News::Failure, "The backup could not be written."),
    ]
    .spacing(kit.px(14.0));
    part(kit, "Menus and news", content)
}

fn states(kit: &Kit) -> Element<'_, Message> {
    let place = |content| {
        surface(Paint::none(), content)
            .width(Length::Fill)
            .height(kit.px(190.0))
            .edge(ferrex_player_kit::paint::Side::Top, tone::seam())
    };
    let nothing = Message::Nothing;
    panel(column![
        bar(kit, "Nothing, not yet, no longer"),
        done(kit, "Road trips was saved with 12 titles.")
            .action(action(kit, "Open collection").on_press(nothing.clone())),
        place(Element::from(
            empty(
                kit,
                Icon::ListChecks,
                "Every file has its title",
                "New files that Ferrex is unsure about appear here.",
            )
            .action(
                action(kit, "Look at all titles").on_press(nothing.clone())
            )
        )),
        place(Element::from(loading(
            kit,
            "Reading the log",
            "The last 24 hours, from the server.",
        ))),
        place(Element::from(
            failed(
                kit,
                "The server did not answer",
                "It was last seen at 19:58. Its address may have changed.",
            )
            .action(action(kit, "Try again").lead().on_press(nothing.clone()))
            .action(action(kit, "Change address").on_press(nothing))
        )),
    ])
    .height(Length::Shrink)
    .into()
}

/// The dialog that asks before it stops something.
pub fn question(
    app: &Gallery,
) -> ferrex_player_kit::dialog::Dialog<'_, Message> {
    let kit = &app.kit;
    dialog(kit, "Stop the scan of Films?", Message::Ask(false))
        .say(
            "41% of the folders are done. What was found so far stays in the \
             library, and the next check goes on where this one stopped.",
        )
        .action(
            action(kit, "Go on scanning")
                .id("stay")
                .on_press(Message::Ask(false)),
        )
        .action(
            action(kit, "Stop scan")
                .danger()
                .id("stop-scan")
                .on_press(Message::Ask(false)),
        )
        .starts_on("stay")
}
