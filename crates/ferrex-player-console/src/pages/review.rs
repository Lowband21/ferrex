//! Files whose match is missing or doubtful, beside the titles they could be.

mod albums;
mod markers;

use super::{Parts, offered};
use crate::window::{Message, Window};
use ferrex_console::{
    desk::Message as Do,
    page::Page,
    review::{
        Candidate, Case, File, Fits, Group, Item, Line, NOTHING, Review,
        Verdict,
    },
};
use ferrex_player_kit::{
    Elide, Icon, Ink, Kit, Room, Seam, Type, above, action, actions, artwork,
    backdrop, bar, choice,
    color::mix,
    decision, empty, entry, failed, field, footer, icon, label, loading,
    paint::{Edges, Mark, Paint, Side},
    panel, picture, press, prose,
    row::Entry,
    ruled, scroll, space, split, statement, surface, tone,
    workbench::{companion_seam, list_seam},
};
use iced::{
    Alignment, Element, Font, Length, Size,
    advanced::text::IntoFragment,
    widget::{Column, Row, Space, column, responsive, row},
};
use uuid::Uuid;

const LIST: Seam = list_seam("review.list");
const DETAILS: Seam = companion_seam("review.details");
/// Five groups below their heading.
const GROUPS: Seam = Seam::units("review.groups", 228.0).min(80.0).rest(190.0);
/// The names of what is compared.
const NAMES: f32 = 122.0;
/// The least width in which a title can be read beside others.
const TITLE: f32 = 150.0;
/// How wide they get where there is more room than that.
const WIDEST: f32 = 320.0;
/// The posters with the names below them.
const HEAD: f32 = 280.0;

pub(super) fn view<'a>(
    desk: &'a Window,
    kit: &Kit,
    room: Room,
) -> Parts<'a, Message> {
    let review = &desk.console.review;
    if review.managing_history()
        && let Some(rows) = progress_review(desk, kit)
    {
        return Parts::new(panel(scroll(kit, rows))).map(Message::Desk);
    }
    if review.markers.library().is_some() {
        return markers::view(desk, kit).map(Message::Desk);
    }
    if review.albums.library().is_some() {
        return albums::view(desk, kit).map(Message::Desk);
    }
    if review.local.visible() {
        let (list, main) = local_review(desk, kit);
        return Parts::new(main.map(Message::Desk))
            .list(LIST, list.map(Message::Desk));
    }
    let Some(known) = review.known() else {
        let Some(why) = review.trouble() else {
            return Parts::waiting(desk, kit).map(Message::Desk);
        };
        let again = action(kit, "Try again").on_press(Do::Open(Page::Review));
        let words = format!("{why}.");
        let lost = failed(kit, "The list cannot be shown", words).action(again);
        return Parts::new(panel(lost)).map(Message::Desk);
    };
    let groups = groups(desk, kit, known).map(Message::Desk);
    let files = files(desk, kit, known).map(Message::Desk);
    let list = split(kit, GROUPS, &desk.panes, groups, files)
        .down()
        .on_change(Message::Moved);
    let main = middle(desk, kit, room.sheet).map(Message::Desk);
    let parts = Parts::new(main).list(LIST, list);
    if room.sheet {
        // Something is always picked, so the details would always lie over
        // the work. They follow it instead.
        return parts;
    }
    let details = details(desk, kit).map(|one| one.map(Message::Desk));
    parts.inspector(DETAILS, details)
}

fn groups<'a>(
    desk: &'a Window,
    kit: &Kit,
    known: &'a Review,
) -> Element<'a, Do> {
    let open = desk.console.review.group();
    let groups = known
        .groups
        .iter()
        .filter(|one| one.group != Group::Unknown);
    let groups = groups.enumerate().map(|(at, one)| {
        let on = one.group == open;
        let name = label(kit, one.group.title())
            .ink(if on { Ink::Text } else { Ink::Soft })
            .fill();
        let name = if on { name.strong() } else { name };
        let waits = one.count > 0 && one.group != Group::Decided;
        let ink = if on && waits {
            Ink::Attention
        } else {
            Ink::Dim
        };
        let count = label(kit, one.count).size(Type::Small).ink(ink);
        let row = ruled(kit, row![name, count].align_y(Alignment::Center))
            .height(36.0)
            .selected(on)
            .id(format!("group:{}", one.group.name()))
            .on_press(Do::ReviewGroup(one.group));
        if at == 0 { row.first() } else { row }.into()
    });
    let head = bar(kit, "Review").note(known.summary());
    let all = column![head, scroll(kit, Column::with_children(groups))];
    panel(all).into()
}

fn files<'a>(
    desk: &'a Window,
    kit: &Kit,
    known: &'a Review,
) -> Element<'a, Do> {
    let review = &desk.console.review;
    let related = review
        .related_label()
        .filter(|_| desk.may(&Do::PickRelated))
        .map(|label| {
            action(kit, label.clone())
                .explained(label)
                .id("review:related")
                .width(Length::Fill)
                .on_press(Do::PickRelated)
        });
    let releases = known.releases.iter().map(|r| {
        let row: Element<'a, Do> = action(kit, r.label())
            .width(Length::Fill)
            .id(format!("review:releases:{}", r.library))
            .on_press(desk.review_row(r))
            .into();
        row
    });
    let rows = known.items.iter().map(|item| file(desk, kit, item));
    let older = known.next.is_some().then(|| {
        action(kit, "Show older ones")
            .quiet()
            .width(Length::Fill)
            .busy(review.is_waiting())
            .on_press(Do::OlderReview)
    });
    let rows =
        scroll(kit, Column::new().extend(releases).extend(rows).push(older));
    let timing = desk.open_markers().map(|open| {
        action(kit, "Playback markers")
            .width(Length::Fill)
            .id("review:markers")
            .on_press(open)
    });
    panel(
        Column::new()
            .push(libraries(desk, kit))
            .push(timing)
            .push(related)
            .push(rows),
    )
    .into()
}

/// Shows one library alone, if there are several.
fn libraries<'a>(desk: &'a Window, kit: &Kit) -> Option<Element<'a, Do>> {
    let Some(directory) = desk.console.libraries.as_ref() else {
        return desk.console.review.local.visible().then(|| {
            action(kit, "All libraries")
                .on_press(Do::ReviewLibrary(None))
                .into()
        });
    };
    let all = &directory.all;
    if all.len() < 2
        && !all.iter().any(|library| {
            library.anime == Some(true)
                || matches!(
                    library.kind,
                    ferrex_console::libraries::Kind::Music
                        | ferrex_console::libraries::Kind::Anime
                )
        })
    {
        return None;
    }
    let every = (None, "All libraries");
    let names = all.iter().map(|one| (Some(one.id), one.name.as_str()));
    let names: Vec<(Option<Uuid>, &str)> =
        std::iter::once(every).chain(names).collect();
    let of = desk.console.review.library();
    let choice = choice(kit, names, Some(&of), Do::ReviewLibrary)
        .id("review:library")
        .width(Length::Fill);
    let links =
        Do::ReviewProgress(ferrex_console::review::progress::Action::Links);
    let visible = all.iter().any(|l| {
        Some(l.id) == of
            && l.on
            && (l.anime == Some(true)
                || l.kind == ferrex_console::libraries::Kind::Anime)
    });
    let rows = Column::new().push(choice).push(
        (visible && desk.may(&links))
            .then(|| action(kit, "Linked histories").quiet().on_press(links)),
    );
    let choice = surface(Paint::none(), rows)
        .padding(kit.pad(space::SMALL, space::GAP))
        .width(Length::Fill)
        .edge(Side::Bottom, tone::seam());
    Some(choice.into())
}

/// One file or series, with a box to decide about several together.
fn file<'a>(desk: &'a Window, kit: &Kit, item: &'a Item) -> Element<'a, Do> {
    let on = desk.console.review.is_picked(&item.id);
    let kit = &kit.lit(on);
    let size = Size::new(kit.px(32.0), kit.px(48.0));
    let poster = desk.picture(item.poster.as_deref());
    let why = if on { Ink::Attention } else { Ink::Dim };
    let words = column![
        label(kit, item.name.as_str()).strong().fill(),
        label(kit, item.why.as_str())
            .size(Type::Small)
            .ink(why)
            .fill(),
    ]
    .width(Length::Fill);
    let also = desk.may(&Do::Also(item.id.clone()));
    let line = Row::new()
        .push(artwork(kit, poster, "", size))
        .push(words)
        .push(also.then(|| tick(kit, item, on)))
        .spacing(kit.px(14.0))
        .align_y(Alignment::Center);
    ruled(kit, line)
        .height(62.0)
        .selected(on)
        .id(format!("file:{}", item.id))
        .on_press(Do::Pick(item.id.clone()))
        .into()
}

fn tick<'a>(kit: &Kit, item: &Item, on: bool) -> Element<'a, Do> {
    let size = kit.px(18.0);
    let sign = on.then(|| icon(kit, Icon::Check).size(13.0).ink(Ink::Live));
    let sign = surface(Paint::none(), Row::new().push(sign))
        .width(size)
        .height(size)
        .center();
    let line = if on { kit.mark() } else { tone::seam_strong() };
    press(kit, sign, move |status| {
        let line = if status.hovered {
            tone::pressed()
        } else {
            line
        };
        Paint::well().edges(Edges::all(line))
    })
    .named(format!("Also {}", item.name))
    .id(format!("also:{}", item.id))
    .on_press(Do::Also(item.id.clone()))
    .into()
}

fn middle<'a>(desk: &'a Window, kit: &Kit, narrow: bool) -> Element<'a, Do> {
    let review = &desk.console.review;
    let picked = review.picked().count();
    let page: Element<'_, Do> = match review.case() {
        Some(case) => compared(desk, kit, case, narrow),
        None if picked > 1 => together(desk, kit, picked),
        None => match review.trouble() {
            Some(why) => {
                let title = "This cannot be shown";
                panel(failed(kit, title, format!("{why}."))).into()
            }
            None if picked == 1 || review.is_waiting() => {
                panel(loading(kit, "Asking the server", "")).into()
            }
            None => {
                let (title, words) = review.empty_message();
                panel(empty(kit, Icon::ListChecks, title, words)).into()
            }
        },
    };
    above(page, buttons(desk, kit, narrow))
}

/// The bar at the bottom, whose last button does what helps the most.
fn buttons<'a>(
    desk: &'a Window,
    kit: &Kit,
    narrow: bool,
) -> Option<Element<'a, Do>> {
    let review = &desk.console.review;
    let others = review.others().into_iter().map(|(word, verdict)| {
        let other = action(kit, word).id(format!("review:{word}"));
        desk.offer(other, Do::Decide(verdict))
    });
    let lead = review.lead().map(|(word, verdict)| {
        let lead = action(kit, word).lead().id("review:lead");
        desk.offer(lead, Do::Decide(verdict))
    });
    let all = offered(others.chain(lead))?;
    let words = match review.group() {
        // The buttons need the room.
        _ if narrow => "",
        Group::Decided => "What you take back comes up again.",
        _ => "Scans keep your choice.",
    };
    let all = decision(kit, words, all).busy(review.is_deciding());
    Some(all.into())
}

/// The file and the titles it could be, side by side. Where it is narrow, the
/// details follow below.
fn compared<'a>(
    desk: &'a Window,
    kit: &Kit,
    case: &'a Case,
    narrow: bool,
) -> Element<'a, Do> {
    let review = &desk.console.review;
    let head = statement(kit, case.item.why.as_str());
    let head = match &case.hint {
        Some(hint) => head.note(hint.as_str(), Ink::Soft),
        None => head,
    };
    // What is damaged or without its artwork has the right title already.
    let asks = case.item.local_episode_of.is_none()
        && !case
            .local_title
            .as_ref()
            .is_some_and(|local| local.tmdb.is_some())
        && !matches!(case.item.group, Group::Unreadable | Group::Details)
        && desk.may(&Do::FindTitle);
    let (taken, one) = (kit.px(NAMES + TITLE), kit.px(TITLE));
    let copy = *kit;
    let table = responsive(move |size| {
        let kit = &copy;
        let room = ((size.width - taken) / one).floor().max(1.0) as usize;
        let (beside, others) = review.beside(room);
        let lines = case.lines(beside.iter().copied());
        let columns = beside.iter().copied().enumerate();
        let columns = columns.map(|(at, title)| {
            candidate(
                desk,
                kit,
                title,
                lines.iter().map(move |line| {
                    let (words, fits) = &line.titles[at];
                    (words.clone(), *fits)
                }),
            )
        });
        let columns = Row::new()
            .push(names(kit, &lines))
            .push(own(kit, &case.file, &lines))
            .extend(columns);
        let titles = (1 + beside.len()) as f32;
        let widest = kit.px(NAMES + WIDEST * titles);
        let columns =
            surface(Paint::none(), columns).width(widest.min(size.width));
        let columns = if widest < size.width {
            columns.edge(Side::Right, tone::seam())
        } else {
            columns
        };
        let more = others.into_iter().map(|title| {
            let choose = Do::ChooseTitle(title.tmdb);
            other(desk, kit, title).on_press(choose).into()
        });
        let content = Column::new()
            .push(columns)
            .push(asks.then(|| search(desk, kit)))
            .push(nothing(desk, kit).filter(|_| asks))
            .extend(more)
            .push(narrow.then(|| explained(desk, kit, case)))
            .push(narrow.then(|| asides(desk, kit, case)));
        scroll(kit, content).into()
    });
    let table = surface(Paint::fill(tone::panel()), table)
        .fill()
        .edge(Side::Top, tone::seam_strong());
    surface(Paint::fill(tone::canvas()), column![head, table])
        .fill()
        .into()
}

/// What is compared, beside the lines of the table.
fn names<'a>(kit: &Kit, lines: &[Line]) -> Element<'a, Do> {
    let names = lines.iter().map(|line| {
        let name = label(kit, line.name).size(Type::Small).ink(Ink::Dim);
        surface(Paint::none(), name.fill())
            .width(Length::Fill)
            .height(kit.px(42.0))
            .padding(kit.pad(0.0, space::EDGE))
            .align_y(Alignment::Center)
            .edge(Side::Top, tone::seam())
            .into()
    });
    Column::new()
        .push(Space::new().height(kit.px(HEAD)))
        .extend(names)
        .width(kit.px(NAMES))
        .into()
}

/// What the file says about itself.
fn own<'a>(kit: &Kit, file: &'a File, lines: &[Line]) -> Element<'a, Do> {
    // It stands beside the posters of the candidates.
    let size = Size::new(kit.px(118.0), kit.px(176.0));
    let sign = icon(kit, Icon::SquarePlay).ink(Ink::Dim);
    let picture = surface(Paint::well().round(picture::corner(size)), sign)
        .width(size.width)
        .height(size.height)
        .center();
    let yours = if file.holds.is_some() {
        "Your folder"
    } else {
        "Your file"
    };
    let place = file.holds.as_deref().unwrap_or(&file.place);
    let name = file.name.as_str();
    let head = top(kit, false, picture, yours, name, place);
    let said = lines.iter().map(|line| {
        let (words, known) = line.file.clone();
        let ink = if known { Ink::Text } else { Ink::Dim };
        said(kit, false, None, words, ink)
    });
    Column::new()
        .push(head)
        .extend(said)
        .width(Length::Fill)
        .into()
}

/// One title. Whoever presses it sees what it would change to take it.
fn candidate<'a>(
    desk: &'a Window,
    kit: &Kit,
    title: &'a Candidate,
    lines: impl Iterator<Item = (String, Fits)>,
) -> Element<'a, Do> {
    let chosen = desk.console.review.chosen();
    let chosen = chosen.is_some_and(|one| one.tmdb == title.tmdb);
    let kit = &kit.lit(chosen);
    let size = Size::new(kit.px(118.0), kit.px(176.0));
    let picture = desk.picture(title.poster.as_deref());
    let picture: Element<'a, Do> = artwork(kit, picture, "No artwork", size);
    let by = title.by.as_deref().unwrap_or("");
    let when = title.when();
    let head = top(kit, chosen, picture, title.title.as_str(), when, by);
    let lines = lines.map(|(words, fits)| {
        let (sign, ink) = match fits {
            Fits::Same => (Some((Icon::Check, Ink::Live)), Ink::Text),
            Fits::Close => (Some((Icon::Check, Ink::Dim)), Ink::Text),
            Fits::Different => {
                (Some((Icon::X, Ink::Attention)), Ink::Attention)
            }
            Fits::Unknown => (None, Ink::Dim),
        };
        said(kit, chosen, sign, words, ink)
    });
    let all = Column::new().push(head).extend(lines).width(Length::Fill);
    press(kit, all, |status| Paint {
        fill: status.hovered.then_some(tone::hover()),
        ..Paint::default()
    })
    .width(Length::Fill)
    .named(title.name())
    .id(format!("title:{}", title.tmdb))
    .on_press(Do::ChooseTitle(title.tmdb))
    .into()
}

/// The background of a column, lighter if its title is chosen.
fn column_paint(kit: &Kit, chosen: bool, edges: Edges) -> Paint {
    let tint = mix(tone::panel(), kit.mark(), 0.09);
    Paint {
        fill: chosen.then_some(tint),
        edges: edges.with(Side::Left, tone::seam()),
        ..Paint::default()
    }
}

/// A picture with three lines below it.
fn top<'a>(
    kit: &Kit,
    chosen: bool,
    picture: impl Into<Element<'a, Do>>,
    name: &'a str,
    first: impl IntoFragment<'a>,
    second: &'a str,
) -> Element<'a, Do> {
    let picture: Element<'a, Do> = picture.into();
    let words = column![
        label(kit, name)
            .size(Type::Heading)
            .strong()
            .ink(Ink::Text)
            .fill(),
        label(kit, first)
            .size(Type::Small)
            .ink(Ink::Soft)
            .elide(Elide::Middle)
            .fill(),
        label(kit, second).size(Type::Small).ink(Ink::Dim).fill(),
    ];
    let mark = Mark::new(Side::Top, kit.px(3.0), kit.mark());
    let paint = column_paint(kit, chosen, Edges::NONE);
    surface(
        paint.mark(chosen.then_some(mark)),
        column![picture, words].spacing(kit.px(space::GAP)),
    )
    .width(Length::Fill)
    .height(kit.px(HEAD))
    .padding(kit.px(16.0))
    .into()
}

/// What one of them says in one respect.
fn said<'a>(
    kit: &Kit,
    chosen: bool,
    sign: Option<(Icon, Ink)>,
    words: String,
    ink: Ink,
) -> Element<'a, Do> {
    let line = Row::new()
        .push(sign.map(|(sign, ink)| icon(kit, sign).ink(ink)))
        .push(label(kit, words).size(Type::Small).ink(ink).fill())
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center);
    let edges = Edges::on(Side::Top, tone::seam());
    surface(column_paint(kit, chosen, edges), line)
        .width(Length::Fill)
        .height(kit.px(42.0))
        .padding(kit.pad(0.0, 16.0))
        .align_y(Alignment::Center)
        .into()
}

fn search<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Do> {
    let review = &desk.console.review;
    let (words, busy) = (review.find(), review.is_searching());
    let line = Row::new()
        .push(
            label(kit, "Another title")
                .size(Type::Small)
                .ink(Ink::Dim)
                .width(kit.px(NAMES - 28.0)),
        )
        .push(another(
            kit,
            ANOTHER,
            words,
            busy,
            Do::TypeTitle,
            Do::FindTitle,
        ))
        .spacing(kit.px(10.0))
        .align_y(Alignment::Center);
    surface(Paint::none(), line)
        .measured(kit)
        .width(Length::Fill)
        .padding(kit.pad(14.0, space::EDGE))
        .edge(Side::Top, tone::seam())
        .into()
}

/// What the search for another title takes.
pub(super) const ANOTHER: &str = "Title, year or a TMDB link";

/// A search for a title. `typed` and `find` say what happens with the words.
pub(super) fn another<'a>(
    kit: &Kit,
    takes: &'a str,
    words: &'a str,
    busy: bool,
    typed: fn(String) -> Do,
    find: Do,
) -> Element<'a, Do> {
    let field = field::text(kit, words)
        .placeholder(takes)
        .id("another:title")
        .on_input(typed)
        .on_submit(find.clone());
    let search = action(kit, "Search")
        .busy(busy)
        .disabled(words.trim().is_empty())
        .on_press(find);
    Row::new()
        .push(field)
        .push(search)
        .spacing(kit.px(10.0))
        .align_y(Alignment::Center)
        .into()
}

/// A search that found nothing says so, and what to try.
fn nothing<'a>(desk: &'a Window, kit: &Kit) -> Option<Element<'a, Do>> {
    let review = &desk.console.review;
    let none = review.is_searched() && review.titles().is_empty();
    none.then(|| empty(kit, Icon::Search, NOTHING.0, NOTHING.1).into())
}

/// A title in a list, with its poster.
pub(super) fn other<'a>(
    desk: &'a Window,
    kit: &Kit,
    title: &'a Candidate,
) -> Entry<'a, Do> {
    let size = Size::new(kit.px(32.0), kit.px(48.0));
    let picture = desk.picture(title.poster.as_deref());
    entry(kit, title.name())
        .lead(artwork(kit, picture, "", size))
        .detail(title.made(), Ink::Dim)
        .id(format!("title:{}", title.tmdb))
}

/// Several files that somebody decides about together.
fn together<'a>(desk: &'a Window, kit: &Kit, picked: usize) -> Element<'a, Do> {
    let review = &desk.console.review;
    let head = statement(kit, format!("{picked} files"))
        .note("What you decide goes for all of them", Ink::Soft);
    let rows = review.picked().map(|item| {
        let size = Size::new(kit.px(32.0), kit.px(48.0));
        let poster = desk.picture(item.poster.as_deref());
        let best = match &item.best {
            Some(best) => format!("Fits best: {best}"),
            None if item.local_version.is_some() => {
                "Review before publishing".into()
            }
            None if item.is_short => "Short enough for a trailer".into(),
            None => "Nothing fits well".into(),
        };
        let words = column![
            label(kit, item.name.as_str()).strong().fill(),
            label(kit, item.why.as_str())
                .size(Type::Small)
                .ink(Ink::Dim)
                .fill(),
        ]
        .width(Length::Fill);
        let line = Row::new()
            .push(artwork(kit, poster, "", size))
            .push(words)
            .push(label(kit, best).size(Type::Small).ink(Ink::Soft).fill())
            .push(
                action(kit, "Leave out")
                    .quiet()
                    .only_icon(Icon::X)
                    .id(format!("out:{}", item.id))
                    .on_press(Do::Also(item.id.clone())),
            )
            .spacing(kit.px(14.0))
            .align_y(Alignment::Center);
        ruled(kit, line).measured().height(62.0).into()
    });
    let rows = scroll(kit, Column::with_children(rows));
    let rows = surface(Paint::fill(tone::panel()), rows)
        .fill()
        .edge(Side::Top, tone::seam_strong());
    surface(Paint::fill(tone::canvas()), column![head, rows])
        .fill()
        .into()
}

/// Why it is here, what a choice changes, and how to avoid the question.
fn details<'a>(desk: &'a Window, kit: &Kit) -> Option<Element<'a, Do>> {
    let review = &desk.console.review;
    let case = review.case()?;
    let head: Element<'_, Do> = match review.chosen() {
        Some(title) => {
            let words = column![
                label(kit, title.title.as_str())
                    .size(Type::Title)
                    .strong()
                    .ink(Ink::Text)
                    .fill(),
                label(kit, title.about())
                    .size(Type::Small)
                    .ink(Ink::Soft)
                    .fill(),
            ];
            let words = surface(Paint::none(), words)
                .width(Length::Fill)
                .padding(kit.pad(14.0, space::EDGE));
            backdrop(kit, desk.picture(title.backdrop.as_deref()), words)
                .onto(tone::raised())
                .height(kit.px(150.0))
                .into()
        }
        None => bar(kit, case.item.name.as_str()).into(),
    };
    let content = scroll(kit, column![head, explained(desk, kit, case)]);
    let all = column![content, asides(desk, kit, case)];
    Some(surface(Paint::fill(tone::raised()), all).fill().into())
}

/// Everything there is to say about it, part by part.
fn explained<'a>(
    desk: &'a Window,
    kit: &Kit,
    case: &'a Case,
) -> Element<'a, Do> {
    let review = &desk.console.review;
    let stopped = part(kit, "Why it is here", case.story.clone(), None);
    let effect = review.effect();
    let changes = effect.map(|effect| {
        part(kit, "What this choice changes", effect.say(), None)
    });
    let next = effect.and_then(|effect| effect.advice());
    let next = next.map(|(words, folder)| {
        let name = "So it matches by itself next time";
        part(kit, name, words, Some(folder))
    });
    let trailer = case.as_trailer();
    let trailer =
        trailer.map(|(name, words)| part(kit, name, words.into(), None));
    let place = part(
        kit,
        "Where it is",
        String::new(),
        Some(case.file.path.as_str()),
    );
    Column::new()
        .push(stopped)
        .push(trailer)
        .push(changes)
        .push(next)
        .push(progress_review(desk, kit))
        .push(place)
        .into()
}

/// What does not decide anything.
fn asides<'a>(desk: &'a Window, kit: &Kit, case: &'a Case) -> Element<'a, Do> {
    let again = case.can.contains(&Verdict::LookAgain).then(|| {
        let again = action(kit, "Look again");
        again.busy(desk.console.review.is_deciding())
    });
    let look = Do::Decide(Verdict::LookAgain);
    let again = again.and_then(|again| desk.offer(again, look));
    let copy =
        action(kit, "Copy the path").on_press(Do::Copy(case.file.path.clone()));
    let check = case.shoko.and_then(|_| {
        desk.offer(
            action(kit, "Check Shoko").busy(desk.console.review.is_comparing()),
            Do::CompareShoko,
        )
    });
    let all = footer(kit, check.into_iter().chain(again).chain([copy]));
    surface(Paint::none(), all)
        .width(Length::Fill)
        .edge(Side::Top, tone::seam_strong())
        .into()
}

/// A heading with some words, and perhaps a name to take over as it is.
fn part<'a>(
    kit: &Kit,
    name: &'static str,
    words: String,
    code: Option<&'a str>,
) -> Element<'a, Do> {
    let words =
        (!words.is_empty()).then(|| prose(kit, words, Type::Small, Ink::Soft));
    let code = code.map(|code| {
        let copy = action(kit, "Copy")
            .quiet()
            .only_icon(Icon::Copy)
            .id(format!("copy:{name}"))
            .on_press(Do::Copy(code.to_owned()));
        let line = Row::new()
            .push(
                prose(kit, code, Type::Fine, Ink::Soft)
                    .font(Font::MONOSPACE)
                    .width(Length::Fill),
            )
            .push(actions(kit, [copy]))
            .spacing(kit.px(space::SMALL))
            .align_y(Alignment::Center);
        surface(Paint::well().edges(Edges::all(tone::seam())), line)
            .width(Length::Fill)
            .padding(kit.pad(space::TINY, space::GAP))
    });
    let content = Column::new()
        .push(label(kit, name).size(Type::Small).strong())
        .push(words)
        .push(code)
        .spacing(kit.px(space::TINY));
    surface(Paint::none(), content)
        .width(Length::Fill)
        .padding(kit.pad(space::GAP, space::EDGE))
        .edge(Side::Top, tone::seam())
        .into()
}

fn local_review<'a>(
    desk: &'a Window,
    kit: &Kit,
) -> (Element<'a, Do>, Element<'a, Do>) {
    use ferrex_console::review::local::Action;
    let form = &desk.console.review.local;
    let edit = Do::LocalReview;
    let find = field::text(kit, &form.query)
        .id("review:local:query")
        .placeholder(if form.repairing {
            "File path"
        } else {
            "File, title or credit"
        })
        .on_input(|value| Do::LocalReview(Action::Query(value)))
        .on_submit(edit(Action::Find));
    let filters = row![
        action(kit, "Find")
            .busy(form.busy())
            .on_press(edit(Action::Find)),
        action(
            kit,
            if form.edited {
                "All files"
            } else {
                "Edited only"
            }
        )
        .on_press(edit(Action::Edited)),
    ]
    .push((!form.repairing && !form.moving).then(|| {
        action(
            kit,
            if form.count() == form.rows().len() {
                "Clear"
            } else {
                "Select page"
            },
        )
        .on_press(edit(Action::All))
    }))
    .spacing(kit.px(6.0))
    .wrap();
    let files = form.rows().iter().map(|item| {
        let id = item.target.id;
        let mark = match item.retain_audio {
            Some(true) => "Confirmed · ",
            Some(false) => "Changed file · ",
            None if item.corrected => "Edited · ",
            None => "",
        };
        let file = if let Some(reason) = form.automatic_label(item) {
            format!("{reason} · {}", item.filename)
        } else if let Some((why, _)) = form.hold(item) {
            format!("{why} · {}", item.filename)
        } else {
            format!("{mark}{}", item.filename)
        };
        let label = column![
            label(kit, item.current.as_str()).strong().fill(),
            label(kit, file).size(Type::Small).ink(Ink::Dim).fill(),
        ];
        ruled(kit, label)
            .height(60.0)
            .selected(form.picked(id))
            .id(format!("review:local:{id}"))
            .on_press(edit(Action::Select(id)))
            .into()
    });
    let more = form
        .more()
        .then(|| action(kit, "Next page").on_press(edit(Action::Next)));
    let left = Column::new()
        .push(libraries(desk, kit))
        .push(find)
        .push(filters)
        .push(
            desk.console
                .review
                .library()
                .and_then(|id| desk.album_matches(id))
                .map(|open| {
                    action(kit, "Album matches")
                        .id("review:album:open")
                        .width(Length::Fill)
                        .on_press(open)
                }),
        )
        .push(form.show_moves().then(|| {
            action(
                kit,
                if form.moving {
                    "All files"
                } else {
                    "Possible moves"
                },
            )
            .busy(form.busy())
            .on_press(edit(Action::Moves))
        }))
        .push((!form.music).then(|| {
            let filters = row![
                action(
                    kit,
                    if form.awaiting {
                        "All releases"
                    } else {
                        "Awaiting review"
                    },
                )
                .busy(form.busy())
                .on_press(edit(Action::Awaiting))
            ]
            .spacing(kit.px(6.0));
            let filters = if form.show_repairs() {
                filters.push(
                    action(
                        kit,
                        if form.repairing {
                            "All releases"
                        } else {
                            "Needs repair"
                        },
                    )
                    .busy(form.busy())
                    .on_press(edit(Action::Repairs)),
                )
            } else {
                filters
            };
            let filters = if form.automatic_filter() {
                filters.push(
                    action(
                        kit,
                        if form.automatic {
                            "All releases"
                        } else {
                            "Automatic only"
                        },
                    )
                    .busy(form.busy())
                    .on_press(edit(Action::Automatic)),
                )
            } else {
                filters
            };
            filters.wrap()
        }))
        .push(scroll(kit, Column::new().extend(files).push(more)))
        .spacing(kit.px(8.0));
    let mut body = Column::new().spacing(kit.px(10.0)).padding(kit.px(14.0));
    body = body.push(
        label(
            kit,
            if form.moving {
                "Review · Possible recording moves".to_owned()
            } else if form.repairing {
                "Review · Needs repair".to_owned()
            } else {
                format!("Review · {} selected", form.count())
            },
        )
        .strong(),
    );
    if let Some(message) = &form.notice {
        body = body.push(prose(kit, message, Type::Small, Ink::Attention));
    }
    if let Some(history) = progress_review(desk, kit) {
        body = body.push(history);
    }
    if form.moving {
        body = body.push(label(
            kit,
            "Each saved choice is checked again on the next full scan.",
        ));
        for card in form.move_cards() {
            body = body
                .push(label(kit, "Incoming recording").strong())
                .push(prose(kit, card.incoming, Type::Small, Ink::Soft))
                .push(prose(kit, card.reason, Type::Small, Ink::Attention));
            for (name, choose, saved) in card.choices {
                body = body
                    .push(label(kit, "Earlier recording").strong())
                    .push(prose(kit, name, Type::Small, Ink::Dim));
                if let Some(a) = choose {
                    body = body.push(
                        action(
                            kit,
                            if saved {
                                "Keep this history · saved"
                            } else {
                                "Keep this history"
                            },
                        )
                        .busy(form.busy())
                        .on_press(edit(a)),
                    );
                }
            }
            body = body.push(
                action(
                    kit,
                    if card.separated {
                        "Import separately · saved"
                    } else {
                        "Import separately"
                    },
                )
                .busy(form.busy())
                .on_press(edit(card.separate)),
            );
            if let Some(a) = card.clear {
                body = body.push(
                    action(kit, "Withdraw choice")
                        .busy(form.busy())
                        .on_press(edit(a)),
                );
            }
            if let Some((question, a)) = card.confirmation {
                body = body.push(label(kit, question).strong()).push(
                    row![
                        action(kit, "Confirm")
                            .busy(form.busy())
                            .on_press(edit(a)),
                        action(kit, "Cancel").on_press(edit(Action::Cancel))
                    ]
                    .spacing(kit.px(8.0)),
                );
            }
        }
    } else if form.repairing {
        body = body.push(label(
            kit,
            "These files need attention before Ferrex can match them.",
        ));
        for (name, why, help) in form.repair_rows() {
            body = body
                .push(label(kit, name).strong())
                .push(prose(kit, why, Type::Small, Ink::Attention))
                .push(prose(kit, help, Type::Small, Ink::Dim));
        }
    } else if form.count() == 0 {
        body = body.push(label(kit,"Select a file or several files to review their tags and placement."));
    } else if let Some(rows) = form.comparison() {
        for row in rows {
            body = body
                .push(label(kit, row.filename.as_str()).strong())
                .push(prose(kit, &row.current, Type::Small, Ink::Dim))
                .push(prose(
                    kit,
                    row.proposed.as_deref().unwrap_or_default(),
                    Type::Small,
                    Ink::Soft,
                ));
        }
        body = body.push(
            row![
                action(kit, "Back to editing").on_press(edit(Action::Cancel)),
                action(kit, form.apply_label())
                    .lead()
                    .busy(form.busy())
                    .on_press(edit(Action::Apply)),
            ]
            .spacing(kit.px(8.0)),
        );
    } else {
        for row in form
            .rows()
            .iter()
            .filter(|r| form.picked(r.target.id))
            .take(3)
        {
            body = body
                .push(label(kit, row.filename.as_str()).strong())
                .push(prose(kit, &row.scanned, Type::Small, Ink::Dim));
            if let Some(reason) = form.automatic_label(row) {
                body = body.push(prose(kit, reason, Type::Small, Ink::Soft));
            }
            if let Some((_, hint)) = form.hold(row) {
                body = body.push(prose(kit, hint, Type::Small, Ink::Soft));
            }
            if row.corrected {
                body =
                    body.push(prose(kit, &row.current, Type::Small, Ink::Soft));
            }
        }
        if form.tmdb_enabled() && form.count() > 0 {
            body=body.push(prose(kit,
                "TMDB receives the title or ID you enter. Select one film or episodes of the same series.",
                Type::Small, Ink::Dim))
                .push(label(kit,"TMDB title or ID"))
                .push(field::text(kit,&form.tmdb_title)
                    .placeholder("Title (year), tv/123 or movie/123")
                    .id("review:local:tmdb")
                    .on_input(|v| Do::LocalReview(Action::TmdbTitle(v))))
                .push(action(kit,form.browse_label())
                    .disabled(!form.can_browse()).busy(form.busy())
                    .on_press(edit(Action::BrowseTmdb)));
            for (index, result) in form.choices.iter().enumerate() {
                body = body.push(
                    row![
                        action(kit, "Use")
                            .on_press(edit(Action::UseTmdb(index))),
                        label(kit, result.label.clone()),
                    ]
                    .spacing(kit.px(8.0)),
                );
            }
            body = body
                .push(label(kit, "Episode group ID (optional)"))
                .push(
                    field::text(kit, &form.episode_group)
                        .placeholder("Use regular season numbers")
                        .id("review:local:group")
                        .on_input(|v| Do::LocalReview(Action::EpisodeGroup(v))),
                )
                .push(
                    action(kit, "Check TMDB")
                        .disabled(form.tmdb_title.trim().is_empty())
                        .busy(form.busy())
                        .on_press(edit(Action::CheckTmdb)),
                );
        }
        body = body.push(
            label(
                kit,
                "Blank fields keep their current values. Files stay unchanged.",
            )
            .ink(Ink::Dim),
        );
        for (key, value) in form.form() {
            let name = key.label(form.music);
            let input = field::text(kit, value)
                .placeholder("Keep current")
                .id(format!("review:local:{key:?}"))
                .on_input(move |text| Do::LocalReview(Action::Edit(key, text)));
            body =
                body.push(column![label(kit, name).size(Type::Small), input]);
        }
        let undo = form
            .rows()
            .iter()
            .filter(|r| form.picked(r.target.id))
            .all(|r| r.undo);
        if !form.music && (3..=6).contains(&form.count()) {
            body = body.push(
                action(kit, "Find openings and endings")
                    .busy(form.busy())
                    .on_press(edit(Action::DetectScenes)),
            );
        }
        if let Some(name) = form.retag_label() {
            body = body.push(
                action(kit, name)
                    .busy(form.busy())
                    .on_press(edit(Action::Retag)),
            );
        }
        if let Some(name) = form.lookup() {
            body = body.push(
                action(kit, name)
                    .busy(form.busy())
                    .on_press(edit(Action::Lookup)),
            );
        }
        body = body.push(
            row![
                action(kit, form.preview_label())
                    .lead()
                    .busy(form.busy())
                    .on_press(edit(Action::Preview)),
                action(kit, "Preview undo")
                    .disabled(!undo)
                    .on_press(edit(Action::Undo)),
                action(kit, "Restore scanned tags")
                    .disabled(form.publishing())
                    .on_press(edit(Action::Reset)),
            ]
            .spacing(kit.px(6.0))
            .wrap(),
        );
    }
    (panel(left).into(), panel(scroll(kit, body)).into())
}

fn progress_review<'a>(desk: &'a Window, kit: &Kit) -> Option<Element<'a, Do>> {
    use ferrex_console::review::progress::Action;
    let review = &desk.console.review;
    let dialog = review.progress_dialog()?;
    let send = Do::ReviewProgress;
    if !desk.may(&send(Action::Preview)) {
        return None;
    }
    let mut details = Column::new()
        .spacing(kit.px(8.0))
        .padding(kit.px(12.0))
        .push(label(kit, "Watch history").strong())
        .push(prose(kit, dialog.note(), Type::Small, Ink::Soft));
    for impact in dialog.impacts() {
        details = details
            .push(prose(kit, impact.name, Type::Small, Ink::Soft))
            .push(prose(kit, impact.description, Type::Small, Ink::Dim));
        if let Some((name, choice)) = impact.option {
            details =
                details.push(action(kit, name).quiet().on_press(send(choice)));
        }
    }
    for (name, choice) in dialog.actions() {
        let button = action(kit, name);
        let button = if choice == Action::Confirm {
            button.lead()
        } else {
            button
        };
        details = details.push(button.on_press(send(choice)));
    }
    Some(
        surface(Paint::well().edges(Edges::all(tone::seam())), details)
            .width(Length::Fill)
            .into(),
    )
}
