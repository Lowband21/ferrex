//! Changing a setting of a library, with its origin and what it changes.

use super::{Gallery, Message, fixtures};
use ferrex_player_kit::field;
use ferrex_player_kit::paint::{Paint, Side};
use ferrex_player_kit::seam::Seam;
use ferrex_player_kit::setting::origin;
use ferrex_player_kit::workbench::{inspector_seam, list_seam};
use ferrex_player_kit::{
    Icon, Ink, Kit, Source, Type, above, action, actions, bar, cell, changes,
    chips, code, ends, entry, footer, label, prose, ruled, scroll, segments,
    setting, space, statement, surface, tabs, tone,
};
use iced::widget::{Column, column};
use iced::{Element, Length};

const LIST: Seam = list_seam("libraries.list");
const INSPECTOR: Seam = inspector_seam("libraries.inspector");

pub fn view(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let changed = app.every != "2";
    let bar = changed.then(|| {
        changes(
            kit,
            "1 change not applied yet",
            "Films checks its folders again. Nothing restarts.",
            Message::Discard,
            Some(Message::Apply),
        )
        .into()
    });
    let main = above(page(app, changed), bar);
    let bench = app.bench(main).list(LIST, libraries(app));
    match app.setting {
        Some(_) => bench
            .inspector(
                INSPECTOR,
                explained(app, changed),
                Message::Setting(None),
            )
            .into(),
        None => bench.into(),
    }
}

fn libraries(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let entries = fixtures::LIBRARIES.iter().enumerate().map(|(index, one)| {
        let entry = entry(kit, one.name)
            .icon(Icon::Folder)
            .detail(one.state, one.ink)
            .aside(one.count, one.unit)
            .selected(app.library == index)
            .id(format!("library:{index}"))
            .on_press(Message::Library(index));
        if index == 0 { entry.first() } else { entry }.into()
    });
    let sum = column![
        label(kit, "15,614 titles in 4 libraries")
            .size(Type::Small)
            .ink(Ink::Dim)
            .fill(),
        label(kit, "9.8 of 14 TB used")
            .size(Type::Small)
            .ink(Ink::Dim)
            .fill(),
    ];
    let sum = surface(Paint::none(), sum)
        .width(Length::Fill)
        .padding(kit.pad(14.0, space::EDGE))
        .edge(Side::Top, tone::seam());
    let head = bar(kit, "Libraries").action(
        action(kit, "Add")
            .icon(Icon::Plus)
            .id("add")
            .on_press(Message::Nothing),
    );
    let entries = Column::with_children(entries).push(sum);
    surface(
        Paint::fill(tone::panel()),
        column![
            head,
            scroll(
                kit,
                ferrex_player_kit::focus::arrows(
                    ferrex_player_kit::focus::Walk::Down,
                    entries,
                ),
            ),
        ],
    )
    .fill()
    .into()
}

fn page(app: &Gallery, changed: bool) -> Element<'_, Message> {
    let kit = &app.kit;
    let head = statement(kit, "Films")
        .note("Scanning, 41%", Ink::Live)
        .trail(actions(
            kit,
            [
                action(kit, "Pause").id("pause").on_press(Message::Nothing),
                action(kit, "Stop scan")
                    .id("stop")
                    .on_press(Message::Ask(true)),
            ],
        ));
    let names = [
        "Folders",
        "Scanning",
        "Matching",
        "Who can watch",
        "Problems",
    ];
    let tabs = tabs(
        kit,
        names.into_iter().enumerate().map(|(index, name)| {
            let tab = cell(kit, name)
                .selected(app.library_tab == index)
                .id(format!("tab:{index}"))
                .on_press(Message::LibraryTab(index));
            if index == 4 {
                tab.note("4", Ink::Attention)
            } else {
                tab
            }
        }),
    );
    let rows = scroll(kit, rows(app, changed)).id("settings");
    let rows = surface(Paint::fill(tone::panel()), rows).fill();
    surface(Paint::fill(tone::canvas()), column![head, tabs, rows])
        .fill()
        .into()
}

fn rows(app: &Gallery, changed: bool) -> Element<'_, Message> {
    let kit = &app.kit;
    let look = segments(
        kit,
        [
            (fixtures::Look::Automatic, "Automatic"),
            (fixtures::Look::Watch, "Watch"),
            (fixtures::Look::Timer, "Timer"),
        ],
        &app.look,
        Message::Look,
    )
    .id("look");
    let problem = app
        .every
        .parse::<u32>()
        .is_err()
        .then_some("Write a number of minutes");
    let every = field::number(kit, &app.every, "minutes")
        .id("every")
        .on_input(Message::Every)
        .on_step(Message::Step)
        .problem(problem);
    let rows = [
        setting(kit, "Look for changes", look)
            .help("How Ferrex notices new and changed files")
            .source(Source::Declared("NixOS".into())),
        setting(kit, "Time between checks", every)
            .help(
                "Shorter finds new files sooner and reads the disks more often",
            )
            .source(if changed {
                Source::Pending
            } else {
                Source::Declared("NixOS".into())
            }),
        setting(
            kit,
            "Full check",
            field::number(kit, &app.full, "minutes").on_input(Message::Full),
        )
        .help("Catches anything the timer missed"),
        setting(
            kit,
            "Folders at the same time",
            field::number(kit, &app.folders, "folders")
                .on_input(Message::Folders),
        )
        .help("More is faster on SSDs and slower on hard disks"),
        setting(
            kit,
            "Keep missing files for",
            field::number(kit, &app.keep, "days").on_input(Message::Keep),
        )
        .help("Before their titles leave the library")
        .source(Source::Here),
        setting(
            kit,
            "Skip files ending in",
            chips(kit, &app.skip).on_remove(Message::RemoveSkip).draft(
                &app.skip_draft,
                "Add",
                Message::Skip,
                Message::AddSkip,
            ),
        )
        .help("Downloads that are still arriving"),
        setting(
            kit,
            "Media folder",
            field::path(kit, "/mnt/media", Message::Nothing).locked(true),
        )
        .help("Where every library lives")
        .source(Source::Locked("Locked in NixOS".into())),
    ];
    let rows = rows.into_iter().enumerate().map(|(index, row)| {
        let row = row
            .selected(app.setting == Some(index))
            .id(format!("setting:{index}"))
            .on_press(Message::Setting(Some(index)));
        if index == 0 { row.first() } else { row }.into()
    });
    Column::with_children(rows).into()
}

fn explained(app: &Gallery, changed: bool) -> Element<'_, Message> {
    let kit = &app.kit;
    let about = prose(
        kit,
        "How long Ferrex waits between two looks at the folders. Your media \
         arrives over a network mount, so watching for changes would miss \
         some.",
        Type::Body,
        Ink::Soft,
    );
    let about = surface(Paint::none(), about)
        .width(Length::Fill)
        .padding(kit.pad(14.0, space::EDGE));
    let now = format!("{} minutes", app.every);
    let value = |kit: &Kit, source, words, value: String, ink| {
        let value = label(kit, value).ink(ink);
        let value = if ink == Ink::Text {
            value.strong()
        } else {
            value
        };
        ends(origin(kit, &source, words), value)
    };
    let lit = kit.lit(true);
    let nix = || Source::Declared("NixOS".into());
    let values = Column::new()
        .push(changed.then(|| {
            let row =
                value(&lit, Source::Pending, "This change", now, Ink::Text);
            ruled(kit, row).selected(true)
        }))
        .push(ruled(
            kit,
            value(
                kit,
                nix(),
                "NixOS",
                "2 minutes".into(),
                if changed { Ink::Soft } else { Ink::Text },
            ),
        ))
        .push(ruled(
            kit,
            value(
                kit,
                Source::Default,
                "Ferrex default",
                "30 seconds".into(),
                Ink::Dim,
            ),
        ));
    let part = |content: Element<'static, Message>| {
        surface(Paint::none(), content)
            .width(Length::Fill)
            .padding(kit.pad(14.0, space::EDGE))
            .edge(Side::Top, tone::seam())
    };
    let every = if app.every.is_empty() {
        "2"
    } else {
        &app.every
    };
    let flake = part(code(
        kit,
        "Keep it in your flake",
        format!(
            "services.ferrex.settings = {{\n  scanner.watch.every = \
             \"{every}m\";\n}};"
        ),
        Message::Nothing,
    ));
    let earlier = part(
        column![
            label(kit, "Earlier changes")
                .size(Type::Small)
                .strong()
                .ink(Ink::Text),
            label(kit, "2 minutes, from NixOS on 25 November")
                .size(Type::Small)
                .ink(Ink::Soft)
                .fill(),
            label(kit, "30 seconds before that")
                .size(Type::Small)
                .ink(Ink::Dim)
                .fill(),
        ]
        .into(),
    );
    let head = bar(kit, "Time between checks").note("Films");
    let back = footer(
        kit,
        [action(kit, "Return to NixOS")
            .icon(Icon::CornerUpLeft)
            .id("return")
            .on_press(Message::Discard)],
    );
    column![
        head,
        scroll(kit, column![about, values, flake, earlier]),
        back
    ]
    .into()
}
