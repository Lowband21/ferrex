//! Libraries: what they hold, where their files are, and their scans.

use super::{Parts, ink, known, offered};
use crate::window::Window;
use ferrex_console::{
    capital,
    desk::{Message, Subject},
    libraries::{
        Draft, Edit, Ended, Folder, How, Kind, Libraries, Library, Order,
        Place, size,
    },
    question::Question,
};
use ferrex_player_kit::{
    Elide, Icon, Ink, Kit, Seam, Type,
    action::{Action, action},
    actions, bar, empty, entry, field, footer, icon,
    instrument::{Part, capacity, legend, meter},
    label,
    paint::{Paint, Side},
    panel, prose, ruled, scroll, segments, space, statement, surface, switch,
    tone,
    workbench::inspector_seam,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, Space, column},
};

const DETAILS: Seam = inspector_seam("libraries.details");
/// Room for a name, what is in it and how its scan goes.
const SHELF: f32 = 104.0;
/// Folders to choose from, of which about six can be seen.
const PLACE: f32 = 232.0;

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let Some(all) = &desk.console.libraries else {
        return Parts::waiting(desk, kit);
    };
    let add = action(kit, "Add a library").icon(Icon::Plus);
    let list: Element<'_, Message> = if all.all.is_empty() {
        let words = "Choose a library type and its folders. Ferrex only reads the \
                     files and never changes them.";
        let title = "There is no library yet";
        empty(kit, Icon::Library, title, desk.without_library(words))
            .action(desk.offer(add.lead(), Message::WriteLibrary(None)))
            .into()
    } else {
        let idle = all.idle().next().is_some();
        let every = action(kit, "Scan all").disabled(!idle);
        let both = offered([
            desk.offer(every, Message::ScanAll),
            desk.offer(add, Message::WriteLibrary(None)),
        ]);
        let head = statement(kit, all.summary())
            .trail(both.map(|both| actions(kit, both)));
        let shelves = all.all.iter().map(|one| shelf(desk, kit, one));
        let disks = all.disks.iter().enumerate();
        let disks = disks.map(|(at, _)| disk(kit, all, at));
        // Titles that only come from sources are on no disk here.
        let place = (!all.disks.is_empty()).then(|| bar(kit, "Where they are"));
        let content = Column::new()
            .push(head)
            .extend(shelves)
            .push(place)
            .extend(disks);
        scroll(kit, content).into()
    };
    let chosen = all
        .all
        .iter()
        .find(|one| desk.is_subject(&Subject::Library(one.id)));
    let details = match &desk.library {
        Some(draft) => Some(form(kit, draft, all)),
        None => chosen.map(|one| explained(desk, kit, all, one)),
    };
    Parts::new(panel(list)).inspector(DETAILS, details)
}

fn sign(kind: Kind) -> Icon {
    match kind {
        Kind::Films => Icon::Film,
        Kind::Series | Kind::Anime => Icon::Tv,
        Kind::Music => Icon::Library,
    }
}

/// One library in the list.
fn shelf<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Library,
) -> Element<'a, Message> {
    let subject = Subject::Library(one.id);
    let selected = desk.is_subject(&subject);
    let kit = &kit.lit(selected);
    let (status, mood) = one.status(desk.console.clock());
    let place = one.looks_at().map(|place| {
        label(kit, place)
            .size(Type::Small)
            .ink(Ink::Dim)
            .elide(Elide::Middle)
            .fill()
    });
    let status = Row::new()
        .push(label(kit, status).size(Type::Small).ink(ink(mood)))
        .push(place)
        .spacing(kit.px(space::GAP));
    let words = Column::new()
        .push(
            label(kit, one.name.as_str())
                .size(Type::Heading)
                .strong()
                .fill(),
        )
        .push(
            label(kit, one.holds())
                .size(Type::Small)
                .ink(Ink::Soft)
                .fill(),
        )
        .push(status)
        .width(Length::Fill);
    let content = Row::new()
        .push(icon(kit, sign(one.kind)).size(26.0).ink(Ink::Dim))
        .push(words)
        .push(orders(desk, kit, one, true))
        .spacing(kit.px(space::EDGE))
        .align_y(Alignment::Center);
    let share = one.scan.as_ref().and_then(|scan| scan.share());
    ruled(kit, content)
        .measured()
        .height(SHELF)
        .selected(selected)
        .progress(share)
        .id(format!("library:{}", one.id))
        .on_press(Message::Look(subject))
        .into()
}

/// The buttons for the scan of a library, small ones in the list.
fn orders<'a>(
    desk: &Window,
    kit: &Kit,
    one: &Library,
    small: bool,
) -> Option<Element<'a, Message>> {
    let busy = desk.console.is_busy(&format!("scan {}", one.id));
    let orders = one.orders().iter().map(|order| {
        let sign = match order {
            Order::Start => Icon::RefreshCw,
            Order::Pause => Icon::Pause,
            Order::Resume => Icon::Play,
            Order::Stop => Icon::Square,
        };
        let button = action(kit, order.word())
            .id(format!("scan:{}:{}", one.id, order.word()))
            .busy(busy);
        let button = if small {
            button.only_icon(sign)
        } else {
            button.icon(sign)
        };
        desk.offer(button, Message::Scan(one.id, *order))
    });
    // Nothing can be done about one that is switched off.
    offered(orders).map(|orders| actions(kit, orders).into())
}

/// What is on a disk and how much more fits.
fn disk<'a>(kit: &Kit, all: &'a Libraries, at: usize) -> Element<'a, Message> {
    let one = &all.disks[at];
    let mut parts: Vec<_> = all
        .parts(at)
        .into_iter()
        .map(|part| {
            let name = part.name.unwrap_or_else(|| "Other files".into());
            Part::used(name, size(part.bytes), part.bytes as f32)
        })
        .collect();
    parts.push(Part::free("Free", size(one.free), one.free as f32));
    let room = if one.is_full() {
        Ink::Attention
    } else {
        Ink::Dim
    };
    let head = Row::new()
        .push(icon(kit, Icon::HardDrive).ink(Ink::Dim))
        .push(
            label(kit, one.place.as_str())
                .strong()
                .elide(Elide::Middle)
                .fill(),
        )
        .push(label(kit, one.room()).size(Type::Small).ink(room))
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    let names = legend(kit, &parts);
    let words = Column::new()
        .push(head)
        .push(capacity(kit, parts).height(kit.px(56.0)))
        .push(names)
        .spacing(kit.px(space::GAP));
    surface(Paint::none(), words)
        .measured(kit)
        .padding(kit.pad(space::EDGE, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Bottom, tone::seam())
        .into()
}

fn title<'a>(kit: &Kit, words: &'a str) -> Element<'a, Message> {
    surface(Paint::none(), label(kit, words).strong())
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Top, tone::seam())
        .into()
}

fn explained<'a>(
    desk: &'a Window,
    kit: &Kit,
    all: &'a Libraries,
    one: &'a Library,
) -> Element<'a, Message> {
    let clock = desk.console.clock();
    let (status, mood) = one.status(clock);
    let share = one.scan.as_ref().and_then(|scan| scan.share());
    let place = one.looks_at().map(|place| {
        label(kit, place)
            .size(Type::Small)
            .ink(Ink::Dim)
            .elide(Elide::Middle)
            .fill()
    });
    let now = Column::new()
        .push(prose(kit, status, Type::Body, ink(mood)))
        .push(place)
        .push(share.map(|share| meter(kit, share)))
        .push(orders(desk, kit, one, false))
        .spacing(kit.px(space::GAP));
    let now = surface(Paint::none(), now)
        .padding(kit.px(space::EDGE))
        .width(Length::Fill);
    let facts = surface(Paint::none(), known(kit, one.facts()))
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Top, tone::seam());
    let progress = all.progress(one.id).map(|report| {
        let mut contents = Column::new()
            .push(prose(kit, report.matching(), Type::Body, Ink::Soft))
            .push(prose(kit, report.artwork(), Type::Small, Ink::Soft))
            .spacing(kit.px(space::GAP));
        if let Some(at) = &report.completed {
            contents = contents.push(prose(
                kit,
                format!("Scan completed {}", clock.say(at)),
                Type::Small,
                Ink::Dim,
            ));
        }
        if let Some(cause) = report.next(clock) {
            contents =
                contents.push(prose(kit, cause, Type::Small, Ink::Attention));
        }
        if report.enabled
            && desk.may(&Message::ReviewLibrary(Some(one.id)))
            && let Some(open) = desk.album_matches(one.id)
        {
            contents = contents
                .push(desk.offer(action(kit, "Review album matches"), open));
        }
        Column::new().push(title(kit, "Music matching")).push(
            surface(Paint::none(), contents)
                .padding(kit.pad(space::GAP, space::EDGE))
                .width(Length::Fill),
        )
    });
    let folders = one.folders.iter().map(|folder| place_of(kit, all, folder));
    let none = one.without_folders().map(|words| {
        surface(Paint::none(), prose(kit, words, Type::Small, Ink::Soft))
            .padding(iced::Padding {
                top: 0.0,
                ..kit.pad(space::GAP, space::EDGE)
            })
            .width(Length::Fill)
    });
    let scans = one.ended.iter().map(|scan| {
        let bad = scan.how == How::Failed || scan.problems > 0;
        let ink = if bad { Ink::Attention } else { Ink::Dim };
        entry(kit, scan.title(clock))
            .icon(sign_of(scan))
            .detail(scan.detail(), ink)
            .aside(capital(&clock.say(&scan.at)), "")
            .into()
    });
    let content = Column::new()
        .push(now)
        .push(facts)
        .push(progress)
        .push((!one.recordings).then(|| title(kit, "Folders")))
        .extend(folders)
        .push(none)
        .push((!one.ended.is_empty()).then(|| title(kit, "Last scans")))
        .extend(scans);
    let (id, name) = (one.id, one.name.clone());
    let remove = Question::RemoveLibrary {
        id,
        name: name.clone(),
    };
    let again = Question::ResetLibrary { id, name };
    let ask = |button: Action<'a, Message>, question: Question| {
        let busy = desk.console.is_busy(&question.about());
        desk.offer(button.busy(busy), Message::Ask(question))
    };
    let actions = offered([
        ask(action(kit, "Delete").danger(), remove),
        // Without a folder, no scan finds anything again.
        ask(action(kit, "Start over"), again)
            .filter(|_| !one.folders.is_empty()),
        desk.offer(action(kit, "Change"), Message::WriteLibrary(Some(id))),
    ]);
    let all = Column::new()
        .push(bar(kit, one.name.as_str()))
        .push(scroll(kit, content))
        .push(
            actions
                .filter(|_| !one.recordings)
                .map(|all| footer(kit, all)),
        );
    surface(Paint::fill(tone::raised()), all).fill().into()
}

fn sign_of(scan: &Ended) -> Icon {
    match scan.how {
        How::Done => Icon::Check,
        How::Stopped => Icon::Square,
        How::Failed => Icon::TriangleAlert,
    }
}

fn place_of<'a>(
    kit: &Kit,
    all: &'a Libraries,
    folder: &'a Folder,
) -> Element<'a, Message> {
    let detail = match (&folder.wrong, all.disk_of(folder)) {
        (Some(wrong), _) => (capital(wrong), Ink::Attention),
        (None, Some(disk)) if disk.is_full() => (disk.room(), Ink::Attention),
        (None, Some(disk)) => (disk.room(), Ink::Dim),
        (None, None) => (String::new(), Ink::Dim),
    };
    let words = column![
        label(kit, folder.path.as_str()).elide(Elide::Middle).fill(),
        label(kit, detail.0).size(Type::Small).ink(detail.1).fill(),
    ]
    .width(Length::Fill);
    let line = Row::new()
        .push(icon(kit, Icon::Folder).ink(Ink::Dim))
        .push(words)
        .push(
            label(kit, size(folder.bytes))
                .size(Type::Small)
                .ink(Ink::Soft),
        )
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    ruled(kit, line).height(56.0).into()
}

/// A new library, or one that somebody changes.
fn form<'a>(
    kit: &Kit,
    draft: &'a Draft,
    all: &'a Libraries,
) -> Element<'a, Message> {
    let asked = |name: &'static str, control: Element<'a, Message>| {
        let name = label(kit, name).size(Type::Small).ink(Ink::Dim);
        column![name, control].spacing(kit.px(space::TINY))
    };
    let new = draft.id.is_none();
    // What is in a library is decided once.
    let kind = new.then(|| {
        let kinds = all.choices().map(|kind| (kind, kind.title()));
        let choice = segments(kit, kinds, &draft.kind, |kind| {
            Message::EditLibrary(Edit::Kind(kind))
        });
        column![
            asked("It has", choice.into()),
            prose(kit, draft.kind.help(), Type::Small, Ink::Dim),
        ]
        .spacing(kit.px(space::SMALL))
    });
    let name = field::text(kit, &draft.name)
        .id("library:name")
        .on_input(|text| Message::EditLibrary(Edit::Name(text)))
        .on_submit(Message::SaveLibrary);
    let head = Column::new()
        .push(kind)
        .push(asked("Name", name.into()))
        .spacing(kit.px(space::GAP));
    let head = surface(Paint::none(), head)
        .padding(kit.px(space::EDGE))
        .width(Length::Fill);

    let folders = draft.folders.iter().map(|path| {
        let line = Row::new()
            .push(icon(kit, Icon::Folder).ink(Ink::Dim))
            .push(label(kit, path.as_str()).elide(Elide::Middle).fill())
            .push(
                action(kit, "Leave out")
                    .quiet()
                    .only_icon(Icon::X)
                    .id(format!("leave:{path}"))
                    .on_press(Message::EditLibrary(Edit::Leave(path.clone()))),
            )
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center);
        ruled(kit, line).into()
    });
    let about = draft.about_folders().map(|words| {
        surface(Paint::none(), prose(kit, words, Type::Small, Ink::Dim))
            .padding(kit.pad(space::GAP, space::EDGE))
            .width(Length::Fill)
    });
    let look = action(kit, "Add a folder")
        .icon(Icon::FolderPlus)
        .id("library:folder")
        .on_press(Message::LookInto(None));
    let look = surface(Paint::none(), look)
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill);
    let chooser: Element<'_, Message> = match &draft.place {
        Some(place) => choose_in(kit, draft, place),
        None => look.into(),
    };

    let turn =
        |edit: fn(bool) -> Edit| move |on| Message::EditLibrary(edit(on));
    let every = draft.regular.then(|| {
        let minutes = field::number(kit, &draft.every_minutes, "minutes")
            .id("library:every")
            .on_input(|text| Message::EditLibrary(Edit::Every(text)))
            .on_submit(Message::SaveLibrary);
        asked("Every", minutes.into())
    });
    let now = draft.may_wait().then(|| {
        turned(
            kit,
            "Scan it now",
            "Without it, what is in the folders waits until somebody scans it",
            draft.now,
            turn(Edit::Now),
        )
    });
    let more = draft.on.then(|| {
        Column::new()
            .push(turned(
                kit,
                "Notice new files at once",
                "Works for disks in the server and for many network shares",
                draft.watches,
                turn(Edit::Watches),
            ))
            .push(turned(
                kit,
                "Scan regularly",
                "Finds what was missed, and files that are gone",
                draft.regular,
                turn(Edit::Regular),
            ))
            .push(every)
            .push(now)
            .spacing(kit.px(space::GAP))
    });
    let anime = draft.anime.map(|on| {
        turned(
            kit,
            "Anime matching",
            "Read release names and absolute episode numbers. Approve local-only matches in Review. Existing matches and watch history stay in place.",
            on,
            turn(Edit::Anime),
        )
    });
    let lookups = draft.lookup_controls().into_iter().map(|setting| {
        turned(
            kit,
            setting.name,
            setting.help,
            setting.on,
            turn(setting.edit),
        )
    });
    let progress = draft
        .id
        .and_then(|id| all.progress(id))
        .filter(|report| {
            Some(report.enabled) == draft.music_lookup && report.enabled
        })
        .map(|report| {
            prose(
                kit,
                format!("{} · {}", report.matching(), report.artwork()),
                Type::Small,
                Ink::Dim,
            )
        });
    let rules = Column::new()
        .extend(lookups)
        .push(progress)
        .push(anime)
        .push(turned(
            kit,
            "Keep it up to date",
            "Without it, nothing is scanned and nothing new is found",
            draft.on,
            turn(Edit::On),
        ))
        .push(more)
        .spacing(kit.px(space::GAP));
    let rules = surface(Paint::none(), rules)
        .padding(kit.px(space::EDGE))
        .width(Length::Fill);

    let content = Column::new()
        .push(head)
        .push(title(kit, "Folders"))
        .extend(folders)
        .push(about)
        .push(chooser)
        .push(title(kit, "Scanning"))
        .push(rules);
    let wrong = field::explanation(
        kit,
        draft
            .wrong
            .as_ref()
            .map(|why| format!("Not saved yet. {why}.")),
    );
    let actions = [
        action(kit, "Cancel").on_press(Message::Close),
        action(kit, "Save")
            .lead()
            .busy(draft.sending)
            .on_press(Message::SaveLibrary),
    ];
    let all = Column::new()
        .push(bar(kit, draft.title()))
        .push(scroll(kit, content))
        .push(wrong)
        .push(footer(kit, actions));
    surface(Paint::fill(tone::raised()), all).fill().into()
}

/// The folders of the server, to go into them and take one.
fn choose_in<'a>(
    kit: &Kit,
    draft: &'a Draft,
    place: &'a Place,
) -> Element<'a, Message> {
    let above = place
        .above
        .clone()
        .map(|above| Message::LookInto(Some(above)));
    let head = Row::new()
        .push(
            action(kit, "One folder up")
                .quiet()
                .only_icon(Icon::ArrowUp)
                .id("place:up")
                .on_press_maybe(above),
        )
        .push(
            label(kit, place.path.as_str())
                .strong()
                .elide(Elide::Middle)
                .fill(),
        )
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center);
    let folders = place.folders.iter().map(|name| {
        let line = Row::new()
            .push(icon(kit, Icon::Folder).ink(Ink::Dim))
            .push(label(kit, name.as_str()).fill())
            .push(icon(kit, Icon::ChevronRight).size(15.0).ink(Ink::Dim))
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center);
        ruled(kit, line)
            .height(38.0)
            .id(format!("place:{name}"))
            .on_press(Message::LookInto(Some(place.inside(name))))
            .into()
    });
    let list =
        surface(Paint::well(), scroll(kit, Column::with_children(folders)))
            .width(Length::Fill)
            .height(kit.px(PLACE));
    let take = Edit::Take(place.path.clone());
    let below = Row::new()
        .push(
            label(kit, place.holds())
                .size(Type::Small)
                .ink(Ink::Dim)
                .fill(),
        )
        .push(
            action(kit, "Take this folder")
                .id("place:take")
                .on_press(Message::EditLibrary(take)),
        )
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    let typed = Edit::Take(draft.path.clone());
    let typed = Row::new()
        .push(
            field::text(kit, &draft.path)
                .placeholder("Or type its path")
                .id("library:path")
                .on_input(|text| Message::EditLibrary(Edit::Path(text)))
                .on_submit(Message::EditLibrary(typed.clone())),
        )
        .push(
            action(kit, "Add").on_press_maybe(
                (!draft.path.trim().is_empty())
                    .then_some(Message::EditLibrary(typed)),
            ),
        )
        .spacing(kit.px(space::SMALL));
    let all = column![head, list, below, typed].spacing(kit.px(space::GAP));
    surface(Paint::none(), all)
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .into()
}

/// A name and what it means, with a switch at its end.
pub(super) fn turned<'a>(
    kit: &Kit,
    name: &'static str,
    help: &'static str,
    on: bool,
    turn: impl Fn(bool) -> Message + 'a,
) -> Element<'a, Message> {
    let words = column![
        label(kit, name).fill(),
        prose(kit, help, Type::Small, Ink::Dim),
    ]
    .width(Length::Fill);
    Row::new()
        .push(words)
        .push(Space::new().width(kit.px(space::GAP)))
        .push(switch(kit, on, turn).id(format!("library:{name}")))
        .align_y(Alignment::Center)
        .into()
}
