//! One share: an invitation, a server that asks to get in, and what the
//! people there watch from here.

use super::{
    ALONG, Parts, apart, beside,
    brings::often,
    columns, compared, gives, head, help, inline, lines, middle, pane, parts,
    piled, read, stacked, steps, tile, turn,
    wall::{Card, Place, wall},
};
use crate::{pages::known, window::Window};
use ferrex_console::{
    desk::{Message, Tab},
    origins::Watched,
    shares::{Playing, Share, Use},
    sharing::shown::{AGREES, FREE, FULL, GONE, Guest, MADE_UP, ONCE, OVER},
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action,
    action::Action,
    backdrop, bar, decision, ends, entry, footer, icon, joined, label,
    paint::{Edges, Paint, Side},
    ruled, space, surface, tone,
};
use iced::{
    Alignment, Element, Font, Length, Padding, Size,
    advanced::text::{LineHeight, Wrapping},
    widget::{Column, Row, column, text},
};

/// How high the places are in which something can play.
const PLACES: f32 = 220.0;
/// Nobody counts more free ones than these.
const FREE_PLACES: usize = 4;

pub(super) fn view<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
    narrow: bool,
) -> Parts<'a, Message> {
    if one.is_agreed() && desk.tab == Tab::Given {
        return gives::view(desk, kit, one, narrow);
    }
    let work = move |kit: &Kit, room: Size| {
        let work = match (one.is_asked(), one.is_agreed()) {
            (true, _) => asks(kit, one, room),
            (_, true) => watched(desk, kit, one, room),
            (_, false) => invited(desk, kit, one),
        };
        let more = narrow.then(|| follows(desk, kit, one));
        column![work].push(more).into()
    };
    let top = move |kit: &Kit, wide| top(desk, kit, one, wide);
    let main = middle(desk, kit, top, work, below(desk, kit, one));
    Parts::new(main).inspector(ALONG, (!narrow).then(|| limits(desk, kit, one)))
}

/// Who it is for, and how it is, with its parts below once there are any.
pub(super) fn top<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
    wide: f32,
) -> Element<'a, Message> {
    let id = one.id;
    let turn = one
        .runs()
        .map(|runs| turn(kit, runs, move |on| Message::PauseShare(id, !on)));
    let parts = one.is_agreed().then(|| parts(desk, kit, wide)).flatten();
    let note = one.note(desk.console.clock());
    column![head(kit, one.title(), note, turn)]
        .push(parts)
        .into()
}

/// What it allows, which somebody can change as long as it has not ended.
pub(super) fn limits<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
) -> Element<'a, Message> {
    let known = allowed(desk, kit, one);
    pane(kit, limits_of(one), known, changes(desk, kit, one))
}

/// The same at the end of the work, where there is no room beside it.
pub(super) fn follows<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
) -> Element<'a, Message> {
    let known = allowed(desk, kit, one);
    inline(kit, limits_of(one), known, changes(desk, kit, one))
}

fn limits_of(one: &Share) -> String {
    match one.is_agreed() {
        true => "Limits".into(),
        false => one.gets(),
    }
}

fn allowed<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
) -> Element<'a, Message> {
    let used = desk.console.sharing.used(one.id);
    let facts = known(kit, one.facts(desk.console.clock(), used));
    surface(Paint::none(), facts)
        .width(Length::Fill)
        .padding(kit.px(space::EDGE))
        .into()
}

fn changes<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &Share,
) -> Option<Element<'a, Message>> {
    if one.is_over() {
        return None;
    }
    let change = action(kit, "Change")
        .id("share:change")
        .on_press(Message::WriteShare(Some(one.id)));
    let end = one.is_agreed().then(|| ends_it(desk, kit, one, "End it"));
    Some(footer(kit, end.into_iter().chain([change])).into())
}

/// The button that ends it, in whatever words fit.
fn ends_it<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &Share,
    word: &'static str,
) -> Action<'a, Message> {
    let end = one.end();
    action(kit, word)
        .danger()
        .id("share:end")
        .busy(desk.console.is_busy(&end.about()))
        .on_press(Message::Ask(end))
}

/// What to do with it next, if there is anything.
fn below<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
) -> Option<Element<'a, Message>> {
    if one.is_asked() {
        let (then, yes) = one.lets_in();
        let refuse = ends_it(desk, kit, one, "Refuse");
        let agree = action(kit, yes)
            .lead()
            .id("share:agree")
            .busy(desk.console.is_busy(&format!("agree {}", one.id)))
            .on_press(Message::Agree(one.id));
        return Some(decision(kit, then, [refuse, agree]).whole().into());
    }
    if one.is_agreed() {
        return one.is_over().then(|| {
            let again = action(kit, "Invite again")
                .id("share:again")
                .on_press(Message::InviteAgain(one.id));
            decision(kit, OVER, [again]).whole().into()
        });
    }
    let back = ends_it(desk, kit, one, "Take it back");
    let lead = match desk.console.sharing.link(one.id) {
        Some(link) => action(kit, "Copy the link")
            .lead()
            .icon(Icon::Copy)
            .id("share:copy")
            .on_press(Message::Copy(link.to_owned())),
        None => {
            let busy = desk.share.as_ref().is_some_and(|draft| draft.sending);
            action(kit, "Make another one")
                .lead()
                .id("share:again")
                .busy(busy)
                .on_press(Message::InviteAgain(one.id))
        }
    };
    Some(decision(kit, AGREES, [back, lead]).whole().into())
}

/// An invitation that nobody has used yet.
fn invited<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
) -> Element<'a, Message> {
    let link = desk.console.sharing.link(one.id);
    let shown = link.map(|link| {
        // All of it, so that somebody can also take it down by hand.
        let (size, line) = kit.type_size(Type::Fine);
        let line = LineHeight::Absolute((line + kit.px(3.0)).into());
        let link = text(link)
            .font(Font::MONOSPACE)
            .size(size)
            .line_height(line)
            .wrapping(Wrapping::Glyph)
            .color(kit.ink(Ink::Text));
        let edges = Edges::all(tone::seam_strong());
        let link = surface(Paint::well().edges(edges), link)
            .width(Length::Fill)
            .padding(kit.pad(10.0, space::GAP));
        let link = Column::new().push(link).max_width(kit.px(760.0));
        surface(Paint::none(), link)
            .width(Length::Fill)
            .padding(kit.pad(space::SMALL, 0.0))
    });
    let words = if link.is_some() { ONCE } else { GONE };
    let invitation = column![label(kit, "The invitation").strong().fill()]
        .push(shown)
        .push(read(kit, words))
        .spacing(kit.px(space::SMALL));
    let steps = surface(Paint::none(), steps(kit, &one.steps()))
        .width(Length::Fill)
        .edge(Side::Top, tone::seam_strong());
    column![apart(kit, invitation), steps].into()
}

/// A server that has used the invitation. Both owners see the same digits if
/// nobody is between them.
fn asks<'a>(kit: &Kit, one: &'a Share, room: Size) -> Element<'a, Message> {
    let (question, [same, other]) = one.compares();
    let code = one.code.as_deref();
    let code = code.map(|code| compared(kit, code, room.width));
    let words = column![label(kit, question).strong().fill()]
        .push(code)
        .push(read(kit, same))
        .push(read(kit, other))
        .spacing(kit.px(space::SMALL));
    apart(kit, words)
}

/// What plays there now, what they watched, who did, and when. What there is
/// nothing to say about is not there.
fn watched<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
    room: Size,
) -> Element<'a, Message> {
    let Some(used) = desk.console.sharing.used(one.id) else {
        return Column::new().into();
    };
    let clock = desk.console.clock();
    let lately = used.lately(clock);
    let guests = used.guests(&one.limits, clock);
    let sides = columns(kit, room.width);
    let is_wide = sides.is_some();
    let now = one.plays(used).then(|| now(desk, kit, one, used));
    let who = (!guests.is_empty()).then(|| who(desk, kit, one, guests));
    let when = (lately.times() > 0).then(|| when(desk, kit, &lately, is_wide));
    let most = |room| most(desk, kit, &lately, room, is_wide);
    let Some([left, right]) = sides else {
        let most = Some(most(room.width));
        return stacked([now, most, who, when].into_iter().flatten());
    };
    let side = |upper: Option<_>, lower: Option<_>, wide: f32| {
        let [upper, lower] =
            [upper, lower].map(|one| one.map(|one| tile(one, wide)));
        match (upper, lower) {
            (Some(upper), Some(lower)) => Some(piled(kit, upper, lower, wide)),
            (upper, lower) => upper.or(lower),
        }
    };
    match (now, who, when) {
        (Some(now), Some(who), Some(when)) => {
            let upper = beside(kit, [tile(now, left), tile(when, right)]);
            let most = tile(most(right), right);
            let last = beside(kit, [tile(who, left), most]);
            lines(kit, room.height, Some(upper), last)
        }
        (None, None, when) => {
            let all = side(when, Some(most(room.width)), room.width);
            lines(kit, room.height, None, beside(kit, all))
        }
        (now, who, when) => {
            let left = side(now, who, left);
            let right = side(when, Some(most(right)), right);
            let both = left.into_iter().chain(right);
            lines(kit, room.height, None, beside(kit, both))
        }
    }
}

/// Everything that plays there at this moment, and how much more could.
fn now<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
    used: &'a Use,
) -> Element<'a, Message> {
    let free = (one.limits.streams as usize).saturating_sub(used.now.len());
    let plays = used.now.iter().map(|one| plays(desk, kit, one));
    let free = (0..free.min(FREE_PLACES)).map(|_| {
        let free = label(kit, "Free").size(Type::Small).ink(Ink::Dim);
        surface(Paint::well(), free).fill().center().into()
    });
    let places = joined(plays.chain(free))
        .line(tone::well())
        .even()
        .height(kit.px(PLACES));
    column![bar(kit, "Now").note(one.streams()).whole(), places].into()
}

fn plays<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Playing,
) -> Element<'a, Message> {
    let who = Row::new()
        .push(icon(kit, Icon::User).ink(Ink::Soft))
        .push(
            label(kit, one.alias.as_str())
                .size(Type::Small)
                .ink(Ink::Soft)
                .fill(),
        )
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center);
    let how = ends(
        label(kit, one.picture().unwrap_or_default())
            .size(Type::Small)
            .ink(Ink::Soft),
        label(kit, one.rate().unwrap_or_default())
            .size(Type::Small)
            .strong()
            .ink(Ink::Text),
    );
    let how = surface(Paint::none(), how)
        .width(Length::Fill)
        .padding(Padding::ZERO.top(kit.px(space::SMALL)));
    let words = column![
        label(kit, one.named())
            .size(Type::Title)
            .strong()
            .ink(Ink::Text)
            .fill(),
        who,
        how,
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
    let still = one.still().map(String::as_str);
    backdrop(kit, desk.picture(still), words).into()
}

/// What they watched most lately.
fn most<'a>(
    desk: &'a Window,
    kit: &Kit,
    lately: &Watched,
    room: f32,
    is_wide: bool,
) -> Element<'a, Message> {
    let head = bar(kit, "Watched most").note(lately.several()).whole();
    if lately.titles.is_empty() {
        let nothing = "Nobody has watched anything lately.";
        return column![head, help(kit, nothing, Ink::Dim)].into();
    }
    let cards = lately.titles.iter();
    let cards = cards.map(|one| Card::of(&one.title).note(one.say()));
    let place = Place {
        room,
        is_wide,
        lines: (!is_wide).then_some(1),
    };
    column![head, wall(desk, kit, cards.collect(), place)].into()
}

/// Everybody who takes a place.
fn who<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
    guests: Vec<Guest>,
) -> Element<'a, Message> {
    let note = match guests.len() {
        1 => "1 person".into(),
        some => format!("{some} people"),
    };
    let is_full = guests.iter().any(|one| one.can_go);
    let rows = guests.into_iter().enumerate();
    let rows = rows.map(|(at, guest)| guest_row(desk, kit, one, at, guest));
    Column::new()
        .push(bar(kit, "Who").note(note).whole())
        .extend(rows)
        .push(is_full.then(|| help(kit, FULL, Ink::Attention)))
        .push(help(kit, MADE_UP, Ink::Dim))
        .into()
}

/// Somebody there. If every place is taken, theirs can be given to another.
fn guest_row<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
    at: usize,
    guest: Guest,
) -> Element<'a, Message> {
    let ink = if guest.is_here { Ink::Live } else { Ink::Dim };
    let times = if guest.plays == "1" { "play" } else { "plays" };
    let free = guest.can_go.then(|| {
        let busy = desk.console.is_busy(&format!("free {}", guest.alias));
        action(kit, FREE)
            .id(format!("guest:{}", guest.alias))
            .busy(busy)
            .on_press(Message::FreeViewer(one.id, guest.alias.clone()))
    });
    let is_first = at == 0;
    let Some(free) = free else {
        let row = entry(kit, guest.alias)
            .icon(Icon::User)
            .detail(guest.note, ink)
            .counted(guest.plays, times);
        return if is_first { row.first() } else { row }.into();
    };
    let small = |words: String| label(kit, words).size(Type::Small);
    let words = column![
        label(kit, guest.alias).strong().ink(Ink::Text).fill(),
        small(guest.note).ink(ink).fill(),
    ]
    .width(Length::Fill);
    let some = column![
        small(guest.plays).strong().ink(Ink::Text),
        small(times.into()).ink(Ink::Dim),
    ]
    .align_x(Alignment::End);
    let line = Row::new()
        .push(icon(kit, Icon::User).ink(Ink::Dim))
        .push(words)
        .push(some)
        .push(free)
        .spacing(kit.px(14.0))
        .align_y(Alignment::Center);
    let row = ruled(kit, line).height(62.0);
    if is_first { row.first() } else { row }.into()
}

/// How often somebody there watched something, day by day.
fn when<'a>(
    desk: &'a Window,
    kit: &Kit,
    lately: &Watched,
    is_wide: bool,
) -> Element<'a, Message> {
    let clock = desk.console.clock();
    let (bars, axis) = (lately.bars(clock), lately.axis(clock));
    let days = surface(Paint::none(), often(kit, bars, axis, is_wide))
        .width(Length::Fill)
        .padding(Padding::ZERO.bottom(kit.px(14.0)));
    column![bar(kit, "When").note(lately.often()).whole(), days].into()
}
