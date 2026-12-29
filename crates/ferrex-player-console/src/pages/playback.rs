//! What films are converted with, how much of it is allowed, and how the
//! library plays on each device.

use super::{Parts, device, settings};
use crate::window::Window;
use ferrex_api_types::api::types::playback::{
    ConverterStatus, PlaybackCoverage, PlaybackDevice,
};
use ferrex_console::{
    activity,
    clock::{count, many},
    desk::{Message, Subject},
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Seam, Type, above, action, bar, entry,
    instrument::{Part, capacity, legend},
    label, loading,
    paint::{Paint, Side},
    panel, prose, scroll, space, statement, surface, tone,
    workbench::inspector_seam,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, column},
};

const DEVICE: Seam = inspector_seam("playback.device");

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let console = &desk.console;
    let mut all = Column::new();
    if let Some(now) = &console.activity {
        // Both would be slower than they are.
        let free = now.conversions == 0 && !now.testing;
        let again = action(kit, "Test hardware")
            .busy(now.testing || console.is_busy("converters"))
            .disabled(!free);
        let again = desk.offer(again, Message::TryConverters);
        let head = statement(kit, activity::converting(now))
            .note(activity::room(now), Ink::Soft)
            .trail(again);
        all = all
            .push(head)
            .extend(now.converters.iter().map(|one| converter(kit, one)));
    }
    let view = console.settings.view();
    let mut sections = view.iter().flat_map(|view| &view.sections);
    let limits = sections.find(|one| one.id == "conversion");
    if let Some(section) = limits {
        let head = statement(kit, "Limits");
        all = all
            .push(head.note(section.help.as_str(), Ink::Dim))
            .extend(settings::rows(desk, kit, section));
    }
    if let Some(devices) = &console.devices {
        let note = "Choose one to see how your library plays on it";
        all = all.push(statement(kit, "Devices").note(note, Ink::Dim));
        if devices.is_empty() {
            let words = "A device appears here once it has played something.";
            let words = prose(kit, words, Type::Small, Ink::Dim);
            all = all.push(
                surface(Paint::none(), words)
                    .padding(kit.pad(space::GAP, space::EDGE)),
            );
        }
        all = all.extend(devices.iter().map(|one| known(desk, kit, one)));
    }
    let list = above(
        panel(scroll(kit, all)),
        settings::bar_of(
            desk,
            kit,
            limits.into_iter().flat_map(|section| &section.settings),
        ),
    );

    let sections: Vec<_> = limits.into_iter().collect();
    if let Some(details) = settings::details(desk, kit, &sections) {
        return Parts::new(list).inspector(settings::EXPLAINED, Some(details));
    }
    let mut devices = console.devices.iter().flatten();
    let chosen = devices
        .find(|one| desk.is_subject(&Subject::Device(one.id.to_string())));
    Parts::new(list)
        .inspector(DEVICE, chosen.map(|one| covered(desk, kit, one)))
}

fn converter<'a>(kit: &Kit, one: &'a ConverterStatus) -> Element<'a, Message> {
    if !one.works {
        let title = format!("{} cannot be used", one.name);
        return entry(kit, title)
            .icon(Icon::TriangleAlert)
            .detail(one.about.as_str(), Ink::Attention)
            .aside("How to set it up", "")
            .on_press(Message::Read(activity::HELP))
            .into();
    }
    let films = match one.films {
        0 => String::new(),
        films => many(films.into(), "film", "films"),
    };
    entry(kit, one.name.as_str())
        .icon(Icon::Cpu)
        .detail(one.about.as_str(), Ink::Dim)
        .aside(one.state.as_str(), films)
        .into()
}

fn known<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a PlaybackDevice,
) -> Element<'a, Message> {
    let subject = Subject::Device(one.id.to_string());
    let clock = desk.console.clock();
    let seen = clock.ago(&one.seen_at.to_rfc3339());
    entry(kit, one.name.as_str())
        .icon(device(Some(&one.name), one.platform.as_deref()))
        .detail(format!("Seen {seen}"), Ink::Dim)
        .selected(desk.is_subject(&subject))
        .on_press(Message::Look(subject))
        .into()
}

/// How the library plays on one device, and what is in the way.
fn covered<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a PlaybackDevice,
) -> Element<'a, Message> {
    let id = one.id.to_string();
    let known = desk.console.coverage.as_ref();
    let head = bar(kit, one.name.as_str());
    let content: Element<'a, Message> = match known {
        Some((device, coverage)) if *device == id => {
            scroll(kit, shares(kit, coverage)).into()
        }
        _ => loading(kit, "Going through the library", "").into(),
    };
    surface(Paint::fill(tone::raised()), column![head, content])
        .fill()
        .into()
}

fn shares<'a>(kit: &Kit, known: &'a PlaybackCoverage) -> Element<'a, Message> {
    let parts = activity::ways(known).into_iter().map(|(name, files)| {
        Part::used(name, count(files.into()), files as f32)
    });
    let parts: Vec<_> = parts.collect();
    let words = |text: String, ink| prose(kit, text, Type::Small, ink);
    let waiting = (known.waiting > 0).then(|| {
        let files = many(known.waiting.into(), "file", "files");
        words(format!("{files} not looked at yet."), Ink::Dim)
    });
    let unreadable = (known.unreadable > 0).then(|| {
        let files = many(known.unreadable.into(), "file", "files");
        words(format!("{files} cannot be read."), Ink::Attention)
    });
    let row = |name: String, value: String, ink| {
        let line = Row::new()
            .push(label(kit, name).size(Type::Small).ink(ink).fill())
            .push(label(kit, value).size(Type::Small).ink(Ink::Dim))
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center);
        surface(Paint::none(), line)
            .width(Length::Fill)
            .height(kit.px(30.0))
            .align_y(Alignment::Center)
            .edge(Side::Top, tone::seam())
            .into()
    };
    let title = |text| label(kit, text).size(Type::Small).strong();
    let reasons = (!known.reasons.is_empty()).then(|| {
        let rows = activity::hindrances(known).into_iter().take(12);
        let rows =
            rows.map(|(name, files)| row(name, count(files.into()), Ink::Soft));
        Column::new()
            .push(title("Why files are not played as they are"))
            .extend(rows)
            .spacing(kit.px(space::TINY))
    });
    let lost = (!known.unplayable_files.is_empty()).then(|| {
        let rows = known.unplayable_files.iter().take(12).map(|file| {
            row(file.filename.clone(), String::new(), Ink::Attention)
        });
        Column::new()
            .push(title("Files that do not play there"))
            .extend(rows)
            .spacing(kit.px(space::TINY))
    });
    let shown = legend(kit, &parts);
    let words = Column::new()
        .push(capacity(kit, parts).height(kit.px(64.0)))
        .push(shown)
        .push(waiting)
        .push(unreadable)
        .push(reasons)
        .push(lost)
        .spacing(kit.px(space::EDGE));
    surface(Paint::none(), words)
        .padding(kit.px(space::EDGE))
        .width(Length::Fill)
        .into()
}
