//! Files whose match is missing or doubtful, and titles of sources that
//! nobody can be sure about, beside the titles they could be.

mod albums;
mod markers;

use super::{LOW, Parts, offered};
use crate::window::{Message, Window};
use ferrex_console::{
    desk::{Message as Do, Stack},
    page::Page,
    review::{
        Candidate, Case, Fits, Group, Item, Line, NOTHING, Review, Verdict,
    },
};
use ferrex_player_kit::{
    Elide, Icon, Ink, Kit, Room, Seam, Type, above, action, actions, artwork,
    backdrop, bar, choice,
    color::mix,
    decision, empty, entry, failed, field, footer, icon,
    label::{Label, Sign, label},
    loading,
    paint::{Edges, Mark, Paint, Side},
    panel, picture, press, prose, prose_height,
    row::Entry,
    ruled, scroll, space, split, statement, surface, tone,
    workbench::{companion_seam, list_seam},
};
use iced::{
    Alignment, Element, Font, Length, Size,
    advanced::text::IntoFragment,
    widget::{Column, Row, Space, column, responsive, row},
};
use std::rc::Rc;
use uuid::Uuid;

const LIST: Seam = list_seam("review.list");
const DETAILS: Seam = companion_seam("review.details");
/// Five groups below their heading.
const GROUPS: Seam = Seam::units("review.groups", 228.0).min(80.0).rest(190.0);
/// The same with that of sources.
const WITH_SOURCES: Seam =
    Seam::units("review.groups", 264.0).min(80.0).rest(190.0);
/// The names of what is compared.
const NAMES: f32 = 122.0;
/// The least width in which a title can be read beside others.
const TITLE: f32 = 150.0;
/// How wide they get where there is more room than that.
const WIDEST: f32 = 320.0;
/// The air around a poster and what is said below it.
const AIR: f32 = 40.0;
/// How large the posters are, and how large they are in a table that is lower
/// than this.
const COVER: Size = Size::new(118.0, 176.0);
const SMALL: Size = Size::new(74.0, 111.0);
const SHORT: f32 = 460.0;
/// The room above and below what a line of the table says, and a sign before
/// it.
const ROUND: f32 = 11.0;
const SIGN: f32 = 17.0;
/// The room beside everything in a column.
const BESIDE: f32 = 16.0;

pub(super) fn playback_markers<'a>(
    desk: &'a Window,
    kit: &Kit,
) -> Parts<'a, Do> {
    if desk.console.waiting_for_libraries() {
        return Parts::waiting(desk, kit);
    }
    if let Some((title, words, name, open)) = desk.marker_setup() {
        let go = action(kit, name).on_press(open);
        let setup = empty(kit, Icon::Film, title, words).action(go);
        return Parts::new(panel(setup));
    }
    markers::view(desk, kit)
}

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
    let all = desk.stacks();
    let seam = if all.len() > 5 { WITH_SOURCES } else { GROUPS };
    let groups = groups(desk, kit, all).map(Message::Desk);
    let files = files(desk, kit, known).map(Message::Desk);
    let list = split(kit, seam, &desk.panes, groups, files)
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

fn groups<'a>(desk: &'a Window, kit: &Kit, all: Vec<Stack>) -> Element<'a, Do> {
    let groups = all.into_iter().enumerate().map(|(at, one)| {
        let name = label(kit, one.name)
            .ink(if one.on { Ink::Text } else { Ink::Soft })
            .fill();
        let name = if one.on { name.strong() } else { name };
        let ink = if one.warns { Ink::Attention } else { Ink::Dim };
        let count = label(kit, one.count).size(Type::Small).ink(ink);
        let id = match &one.open {
            Do::ReviewGroup(group) => group.name(),
            _ => "sources",
        };
        let row = ruled(kit, row![name, count].align_y(Alignment::Center))
            .height(36.0)
            .selected(one.on)
            .id(format!("group:{id}"))
            .on_press(one.open);
        if at == 0 { row.first() } else { row }.into()
    });
    let head = bar(kit, "Review").note(desk.waits_in_review());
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
    let releases = review.releases().iter().map(|r| {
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
    panel(
        Column::new()
            .push(libraries(desk, kit))
            .push(related)
            .push(rows),
    )
    .into()
}

/// Shows the titles of one source alone, if several have some.
fn sources<'a>(desk: &'a Window, kit: &Kit) -> Option<Element<'a, Do>> {
    let all = desk.waiting_sources();
    if all.is_empty() {
        return None;
    }
    let of = desk.console.review.source();
    let choice = choice(kit, all, Some(&of), |id| Do::Unclear(id, None))
        .id("review:source")
        .width(Length::Fill);
    let choice = surface(Paint::none(), choice)
        .padding(kit.pad(space::SMALL, space::GAP))
        .width(Length::Fill)
        .edge(Side::Bottom, tone::seam());
    Some(choice.into())
}

/// Shows one library alone, if there are several.
fn libraries<'a>(desk: &'a Window, kit: &Kit) -> Option<Element<'a, Do>> {
    if desk.console.review.is_of_sources() {
        return sources(desk, kit);
    }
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
    let warns = desk.console.review.warns(item);
    let why = if warns { Ink::Attention } else { Ink::Dim };
    let words = column![
        label(kit, item.name.as_str()).strong().fill(),
        label(kit, item.why.as_str())
            .size(Type::Small)
            .ink(why)
            .lines(2)
            .fill(),
    ]
    .padding(kit.pad(space::SMALL, 0.0))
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
            None if picked == 1 || review.is_asking() => {
                panel(loading(kit, "Asking the server", "")).into()
            }
            None => {
                let (title, words) = review.empty_message();
                panel(empty(kit, Icon::ListChecks, title, words)).into()
            }
        },
    };
    above(page, buttons(desk, kit))
}

/// The bar at the bottom, whose last button does what helps the most.
fn buttons<'a>(desk: &'a Window, kit: &Kit) -> Option<Element<'a, Do>> {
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
    let all = decision(kit, review.note(), all);
    Some(all.busy(review.is_deciding()).whole().into())
}

/// What there is, and the titles it could be, side by side.
fn compared<'a>(
    desk: &'a Window,
    kit: &Kit,
    case: &'a Case,
    narrow: bool,
) -> Element<'a, Do> {
    let kit = *kit;
    let table = Rc::new(move |room| table(desk, &kit, case, room, narrow));
    let all = responsive(move |size| {
        let head = statement(&kit, case.item.why.as_str()).below();
        let head = match &case.hint {
            Some(hint) => head.note(hint.as_str(), Ink::Soft),
            None => head,
        };
        let below = |table: Element<'a, Do>| {
            surface(Paint::fill(tone::panel()), table)
                .width(Length::Fill)
                .edge(Side::Top, tone::seam_strong())
        };
        if size.height < kit.px(LOW) {
            return scroll(&kit, column![head, below(table(size))]).into();
        }
        let table = Rc::clone(&table);
        let table = responsive(move |room| scroll(&kit, table(room)).into());
        column![head, below(table.into()).height(Length::Fill)].into()
    });
    surface(Paint::fill(tone::canvas()), all).fill().into()
}

/// The table of these, and what follows it: more titles, and where it is
/// narrow, the details.
fn table<'a>(
    desk: &'a Window,
    kit: &Kit,
    case: &'a Case,
    size: Size,
    narrow: bool,
) -> Element<'a, Do> {
    let review = &desk.console.review;
    // What is damaged or without its artwork has the right title already.
    let asks = case.item.local_episode_of.is_none()
        && !case
            .local_title
            .as_ref()
            .is_some_and(|local| local.tmdb.is_some())
        && !matches!(case.item.group, Group::Unreadable | Group::Details)
        && desk.may(&Do::FindTitle);
    let (taken, one) = (kit.px(NAMES + TITLE), kit.px(TITLE));
    let room = ((size.width - taken) / one).floor().max(1.0) as usize;
    let (beside, others) = review.beside(room);
    let titles = (1 + beside.len()) as f32;
    let widest = kit.px(NAMES + WIDEST * titles);
    let wide = widest.min(size.width);
    let text = (wide - kit.px(NAMES)) / titles - 2.0 * kit.px(BESIDE);
    let cover = cover(kit, text, size.height < kit.px(SHORT));
    let (place, file) = (&case.file.place, case.file.name.as_str());
    let place = case.file.holds.as_deref().unwrap_or(place);
    let own_words = below(kit, review.side(), file, place);
    let words = beside.iter().map(|title| {
        let by = title.by.as_deref().unwrap_or("");
        let kit = kit.lit(is_chosen(desk, title));
        below(&kit, title.title.as_str(), title.when(), by)
    });
    let words: Vec<_> = words.collect();
    let all = words.iter().chain([&own_words]);
    let all = all.map(|words| {
        let words = words.iter().map(|one| one.high(text));
        words.sum::<f32>()
    });
    let high = kit.px(AIR) + cover.height + all.fold(0.0, f32::max);
    let head = move |words| Head { cover, words, high };
    let lines = review.lines(beside.iter().copied()).into_iter();
    let lines: Vec<_> =
        lines.map(|line| (height(kit, &line, text), line)).collect();
    let columns = beside.iter().copied().zip(words).enumerate();
    let columns = columns.map(|(at, (title, words))| {
        candidate(
            desk,
            kit,
            title,
            head(words),
            lines.iter().map(move |(high, line)| {
                let (words, fits) = &line.titles[at];
                (*high, words.clone(), *fits, line.is_long)
            }),
        )
    });
    let columns = Row::new()
        .push(names(kit, high, &lines))
        .push(own(desk, kit, case, head(own_words), &lines))
        .extend(columns);
    let columns = surface(Paint::none(), columns).width(wide);
    let columns = if widest < size.width {
        columns.edge(Side::Right, tone::seam())
    } else {
        columns
    };
    let more = others.into_iter().map(|title| {
        let choose = Do::ChooseTitle(title.tmdb);
        other(desk, kit, title).on_press(choose).into()
    });
    Column::new()
        .push(columns)
        .push(asks.then(|| search(desk, kit)))
        .push(nothing(desk, kit).filter(|_| asks))
        .extend(more)
        .push(narrow.then(|| explained(desk, kit, case)))
        .push(narrow.then(|| asides(desk, kit, case)))
        .into()
}

/// What stands above the lines of a column: a poster of this size, what is
/// said below it, and how high all of that is in each of them.
struct Head<'a> {
    cover: Size,
    words: [Label<'a>; 3],
    high: f32,
}

/// What is said below a poster: a name, and two things about it. All of it
/// goes on below, for two titles may only differ at their end.
fn below<'a>(
    kit: &Kit,
    name: impl IntoFragment<'a>,
    first: impl IntoFragment<'a>,
    second: &'a str,
) -> [Label<'a>; 3] {
    let name = label(kit, name).size(Type::Heading).strong();
    let first = label(kit, first).size(Type::Small).ink(Ink::Soft);
    let second = label(kit, second).size(Type::Small).ink(Ink::Dim);
    [name.ink(Ink::Text), first.elide(Elide::Middle), second]
        .map(|one| one.lines(3).fill())
}

/// Whether this is the title that somebody is about to take.
fn is_chosen(desk: &Window, title: &Candidate) -> bool {
    let chosen = desk.console.review.chosen();
    chosen.is_some_and(|one| one.tmdb == title.tmdb)
}

/// How large a poster is in a column with this room. Where the table is low,
/// it leaves more of that to what is compared.
fn cover(kit: &Kit, room: f32, is_low: bool) -> Size {
    let most = if is_low { SMALL } else { COVER };
    let share = (room / kit.px(most.width)).clamp(0.1, 1.0);
    let side = |units: f32| (kit.px(units) * share).round();
    Size::new(side(most.width), side(most.height))
}

/// How high a line of the table gets, so that it is as high in each column.
/// It has room for the longest that one of them says.
fn height(kit: &Kit, line: &Line, width: f32) -> f32 {
    let file = (&line.file.0, None);
    let all = line.titles.iter().map(|(words, fits)| (words, *fits));
    let high = all.chain([file]).map(|(words, fits)| {
        if line.is_long {
            return prose_height(kit, words, Type::Small, width);
        }
        let signed = kit.px(SIGN) + kit.px(space::SMALL);
        let beside = sign(kit, fits).map_or(0.0, |_| signed);
        told(kit, words.as_str()).high(width - beside)
    });
    let name = told(kit, line.name.as_str());
    let name = name.high(kit.px(NAMES - 2.0 * space::EDGE));
    high.fold(name, f32::max).ceil() + 2.0 * kit.px(ROUND)
}

/// Words in a line of the table.
fn told<'a>(kit: &Kit, words: impl IntoFragment<'a>) -> Label<'a> {
    label(kit, words).size(Type::Small).lines(3).fill()
}

/// How well something fits, as a sign before the words.
fn sign(kit: &Kit, fits: Option<Fits>) -> Option<Sign> {
    let (sign, ink) = match fits? {
        Fits::Same => (Icon::Check, Ink::Live),
        Fits::Close => (Icon::Check, Ink::Dim),
        Fits::Different => (Icon::X, Ink::Attention),
        Fits::Unknown => return None,
    };
    Some(icon(kit, sign).ink(ink))
}

/// What is compared, beside the lines of the table.
fn names<'a>(kit: &Kit, top: f32, lines: &[(f32, Line)]) -> Element<'a, Do> {
    let names = lines.iter().map(|(high, line)| {
        let name = told(kit, line.name.clone()).ink(Ink::Dim);
        surface(Paint::none(), name)
            .width(Length::Fill)
            .height(*high)
            .padding(kit.pad(ROUND, space::EDGE))
            .align_y(down(line.is_long))
            .edge(Side::Top, tone::seam())
            .into()
    });
    Column::new()
        .push(Space::new().height(top))
        .extend(names)
        .width(kit.px(NAMES))
        .into()
}

/// Where words lie in their line: texts begin at its top.
fn down(is_long: bool) -> Alignment {
    if is_long {
        Alignment::Start
    } else {
        Alignment::Center
    }
}

/// What the file says about itself, or the source about its title.
fn own<'a>(
    desk: &'a Window,
    kit: &Kit,
    case: &'a Case,
    head: Head<'a>,
    lines: &[(f32, Line)],
) -> Element<'a, Do> {
    let cover = head.cover;
    // It stands beside the posters of the candidates.
    let picture = if desk.console.review.is_of_sources() {
        let poster = desk.picture(case.item.poster.as_deref());
        artwork(kit, poster, "No artwork", cover)
    } else {
        let sign = icon(kit, Icon::SquarePlay).ink(Ink::Dim);
        surface(Paint::well().round(picture::corner(cover)), sign)
            .width(cover.width)
            .height(cover.height)
            .center()
            .into()
    };
    let head = top(kit, false, picture, head);
    let said = lines.iter().map(|(high, line)| {
        let (words, known) = line.file.clone();
        let ink = match (known, line.is_long) {
            (false, _) => Ink::Dim,
            (true, true) => Ink::Soft,
            (true, false) => Ink::Text,
        };
        said(kit, false, None, words, ink, (*high, line.is_long))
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
    head: Head<'a>,
    lines: impl Iterator<Item = (f32, String, Option<Fits>, bool)>,
) -> Element<'a, Do> {
    let chosen = is_chosen(desk, title);
    let kit = &kit.lit(chosen);
    let picture = desk.picture(title.poster.as_deref());
    let picture = artwork(kit, picture, "No artwork", head.cover);
    let head = top(kit, chosen, picture, head);
    let lines = lines.map(|(high, words, fits, is_long)| {
        let ink = match fits {
            Some(Fits::Same | Fits::Close) => Ink::Text,
            Some(Fits::Different) => Ink::Attention,
            Some(Fits::Unknown) => Ink::Dim,
            // There is nothing to compare, only to read.
            None if is_long => Ink::Soft,
            None => Ink::Text,
        };
        said(kit, chosen, sign(kit, fits), words, ink, (high, is_long))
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

/// A picture, and what is said below it.
fn top<'a>(
    kit: &Kit,
    chosen: bool,
    picture: Element<'a, Do>,
    Head { words, high, .. }: Head<'a>,
) -> Element<'a, Do> {
    let words = Column::new().extend(words.map(Element::from));
    let mark = Mark::new(Side::Top, kit.px(3.0), kit.mark());
    let paint = column_paint(kit, chosen, Edges::NONE);
    surface(
        paint.mark(chosen.then_some(mark)),
        column![picture, words].spacing(kit.px(space::GAP)),
    )
    .width(Length::Fill)
    .height(high)
    .padding(kit.px(BESIDE))
    .into()
}

/// What one of them says in one respect, in a line of this height. A text
/// runs over several lines.
fn said<'a>(
    kit: &Kit,
    chosen: bool,
    sign: Option<Sign>,
    words: String,
    ink: Ink,
    (high, is_long): (f32, bool),
) -> Element<'a, Do> {
    let line: Element<'a, Do> = if is_long {
        prose(kit, words, Type::Small, ink).into()
    } else {
        Row::new()
            .push(sign)
            .push(told(kit, words).ink(ink))
            .spacing(kit.px(space::SMALL))
            .align_y(Alignment::Center)
            .into()
    };
    let edges = Edges::on(Side::Top, tone::seam());
    surface(column_paint(kit, chosen, edges), line)
        .width(Length::Fill)
        .height(high)
        .padding(kit.pad(ROUND, BESIDE))
        .align_y(down(is_long))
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
const ANOTHER: &str = "Title, year or a TMDB link";

/// A search for a title. `typed` and `find` say what happens with the words.
fn another<'a>(
    kit: &Kit,
    takes: &'a str,
    words: &'a str,
    busy: bool,
    typed: fn(String) -> Do,
    find: Do,
) -> Element<'a, Do> {
    let field = field::text(kit, words)
        .icon(Icon::Search)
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
fn other<'a>(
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

/// Several of them, which somebody decides about together.
fn together<'a>(desk: &'a Window, kit: &Kit, picked: usize) -> Element<'a, Do> {
    let review = &desk.console.review;
    let what = if review.is_of_sources() {
        "titles"
    } else {
        "files"
    };
    let head = statement(kit, format!("{picked} {what}"))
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
            label(kit, item.name.as_str()).strong().lines(3).fill(),
            label(kit, item.why.as_str())
                .size(Type::Small)
                .ink(Ink::Dim)
                .lines(2)
                .fill(),
        ]
        .padding(kit.pad(space::SMALL, 0.0))
        .width(Length::Fill);
        let best = label(kit, best).size(Type::Small).ink(Ink::Soft);
        let line = Row::new()
            .push(artwork(kit, poster, "", size))
            .push(words)
            .push(best.lines(3).fill())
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
                label(kit, desk.console.review.about(title))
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
    let parts = review.says().into_iter();
    let parts = parts.map(|one| part(kit, one.name, one.words, one.code));
    let place = (!review.is_of_sources()).then(|| {
        let path = Some(case.file.path.clone());
        part(kit, "Where it is", String::new(), path)
    });
    Column::new()
        .extend(parts)
        .push(progress_review(desk, kit))
        .push(place)
        .into()
}

/// What does not decide anything.
fn asides<'a>(desk: &'a Window, kit: &Kit, case: &'a Case) -> Element<'a, Do> {
    let review = &desk.console.review;
    let source = desk.opens_source();
    let source = source.map(|(name, open)| {
        action(kit, name).id("review:opens").on_press(open)
    });
    let check = case.shoko.and_then(|_| {
        desk.offer(
            action(kit, "Check Shoko").busy(review.is_comparing()),
            Do::CompareShoko,
        )
    });
    let again = case.can.contains(&Verdict::LookAgain).then(|| {
        let again = action(kit, "Look again");
        again.busy(review.is_deciding())
    });
    let look = Do::Decide(Verdict::LookAgain);
    let again = again.and_then(|again| desk.offer(again, look));
    let copy = (!review.is_of_sources()).then(|| {
        let path = case.file.path.clone();
        action(kit, "Copy the path").on_press(Do::Copy(path))
    });
    let all = [source, check, again, copy].into_iter().flatten();
    surface(Paint::none(), footer(kit, all))
        .width(Length::Fill)
        .edge(Side::Top, tone::seam_strong())
        .into()
}

/// A heading with some words, and perhaps a name to take over as it is.
fn part<'a>(
    kit: &Kit,
    name: &'static str,
    words: String,
    code: Option<String>,
) -> Element<'a, Do> {
    let words =
        (!words.is_empty()).then(|| prose(kit, words, Type::Small, Ink::Soft));
    let code = code.map(|code| {
        let copy = action(kit, "Copy")
            .quiet()
            .only_icon(Icon::Copy)
            .id(format!("copy:{name}"))
            .on_press(Do::Copy(code.clone()));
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
