//! What a friend may play from here and within which limits: an invitation
//! that somebody writes, and what there is in a share already.

use super::{
    ALONG, GAP, Give, Parts, WIDE, beside,
    form::{above_work, stepped},
    give, group, head, help, inline, instead, lines, middle, poster, raised,
    sharing, stacked, tile, unsaved,
    wall::{Card, Place, wall},
};
use crate::window::Window;
use ferrex_console::{
    Mood,
    clock::count,
    desk::Message,
    shares::{Share, Title},
    sharing::draft::{
        self, Asked, Draft, ENDS, Edit, LAST_DAY, NOTHING, OWN_NAME, PEOPLE,
        PICTURE, SINGLE, STREAMS, UNTIL, WHO, chosen,
    },
    sources::rules::heading,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, bar, field, footer, icon, label, loading,
    paint::{Paint, Side},
    prose, scroll, segments, space, surface, tone,
};
use iced::{
    Alignment, Element, Length, Padding, Size,
    widget::{Column, Row, column},
};

const LIMITS: &str = "Limits";

/// A new invitation, or one that is on its way and that somebody changes.
pub(super) fn write<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &'a Draft,
    narrow: bool,
) -> Parts<'a, Message> {
    let top = move |kit: &Kit, _: f32| {
        let (title, note) = draft.title();
        let name = blank(kit, draft, &WHO);
        let name = Column::new().push(name).max_width(kit.px(320.0));
        let name = Row::new()
            .push(label(kit, WHO.name).size(Type::Small).ink(Ink::Dim))
            .push(surface(Paint::none(), name).width(Length::Fill))
            .spacing(kit.px(14.0))
            .align_y(Alignment::Center);
        let head = head(kit, title, (note, Mood::Quiet), None);
        column![head, above_work(kit, name)].into()
    };
    let work = move |kit: &Kit, room| {
        let more = narrow.then(|| follows(desk, kit, draft));
        column![given(desk, kit, draft, true, room)]
            .push(more)
            .into()
    };
    let below = changes(desk, kit, draft);
    let main = middle(desk, kit, top, work, Some(below));
    Parts::new(main)
        .inspector(ALONG, (!narrow).then(|| along(desk, kit, draft)))
}

/// What is in a share that the other server uses already. Whoever changes
/// something begins to write it.
pub(super) fn view<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
    narrow: bool,
) -> Parts<'a, Message> {
    let top = move |kit: &Kit, wide| sharing::top(desk, kit, one, wide);
    let Some(draft) = desk.written() else {
        let asks = |kit: &Kit, room| {
            instead(room, loading(kit, "Asking the server", ""))
        };
        return Parts::new(middle(desk, kit, top, asks, None));
    };
    let writes = desk.share.is_some();
    let below = writes.then(|| changes(desk, kit, &draft));
    let along = (!narrow).then(|| match writes {
        true => along(desk, kit, &draft),
        false => sharing::limits(desk, kit, one),
    });
    // Nobody can change one that has ended.
    let can_change = !one.is_over();
    let work = move |kit: &Kit, room| {
        let more = narrow.then(|| match writes {
            true => follows(desk, kit, &draft),
            false => sharing::follows(desk, kit, one),
        });
        column![given(desk, kit, &draft, can_change, room)]
            .push(more)
            .into()
    };
    Parts::new(middle(desk, kit, top, work, below)).inspector(ALONG, along)
}

/// Saves what somebody has written, or forgets it.
fn changes<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &Draft,
) -> Element<'a, Message> {
    let bar = desk.console.sharing.bar(draft);
    let cancel = action(kit, "Cancel")
        .id("share:cancel")
        .disabled(draft.sending)
        .on_press(Message::Close);
    let save = action(kit, draft.saves())
        .lead()
        .id("share:save")
        .busy(draft.sending)
        .disabled(!bar.can_save)
        .on_press(Message::SaveShare);
    unsaved(kit, bar, [cancel, save])
}

/// Whole libraries, collections, single titles, and all of it together.
fn given<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &Draft,
    can_change: bool,
    room: Size,
) -> Element<'a, Message> {
    let is_wide = room.width >= kit.px(WIDE);
    let parts = kinds(desk, kit, draft, can_change);
    let sees = desk.console.sharing.is_told();
    let sees = sees.then(|| sees_all(desk, kit, draft, room.width, is_wide));
    if !is_wide {
        return stacked(parts.into_iter().chain(sees));
    }
    let many = parts.len() as f32;
    let wide = (room.width - kit.px(GAP) * (many - 1.0)) / many;
    let parts = parts.into_iter().map(|part| tile(part, wide.floor()));
    let upper = beside(kit, parts);
    match sees {
        Some(sees) => {
            let sees = tile(sees, room.width).into();
            lines(kit, room.height, Some(upper), sees)
        }
        None => lines(kit, room.height, None, upper),
    }
}

/// What somebody can share, kind by kind.
fn kinds<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &Draft,
    can_change: bool,
) -> Vec<Element<'a, Message>> {
    let sharing = &desk.console.sharing;
    let libraries = sharing.to_give(draft);
    let collections = sharing.to_collect(draft);
    let singles = sharing.singles(draft);
    let found = sharing.found(draft);
    let of_libraries = chosen(&libraries);
    let of_collections = chosen(&collections);
    let row = move |kit: &Kit, id, picture, one: Shown, turn| {
        give(
            kit,
            Give {
                id,
                name: one.name,
                note: one.note,
                aside: one.aside,
                picture: Some(picture),
                on: one.on,
                turn: can_change.then_some(Message::EditShare(turn)),
            },
        )
    };
    let libraries = libraries.into_iter().map(|one| {
        let turn = Edit::Library(one.key, !one.on);
        let sign = icon(kit, super::film(one.series)).ink(Ink::Dim);
        let id = format!("give:{}", one.key);
        row(kit, id, sign.into(), Shown::of(one), turn)
    });
    let libraries = column![
        bar(kit, "Libraries").note(of_libraries).whole(),
        Column::with_children(libraries),
    ];
    let has_collections = !collections.is_empty();
    let collections = collections.into_iter().map(|one| {
        let turn = Edit::Collection(one.key, !one.on);
        let sign = icon(kit, Icon::Library).ink(Ink::Dim);
        let id = format!("give:{}", one.key);
        row(kit, id, sign.into(), Shown::of(one), turn)
    });
    let collections = column![
        bar(kit, "Collections").note(of_collections).whole(),
        Column::with_children(collections),
    ];
    let size = Size::new(kit.px(28.0), kit.px(42.0));
    let single = |one: draft::Give<Title>| {
        let turn = Edit::Single(one.key.clone(), !one.on);
        let cover = one.poster.as_deref();
        let cover = poster(desk, kit, cover, one.series, size);
        let id = format!("give:{}:{}", one.key.id, one.series);
        row(kit, id, cover, Shown::of(one), turn)
    };
    let nothing = found.as_ref().is_some_and(Vec::is_empty);
    let nothing = nothing.then(|| help(kit, NOTHING, Ink::Dim));
    let rows = found.into_iter().flatten().chain(singles).map(single);
    let singles = column![bar(kit, "Single titles").note(draft.decides())]
        .push(can_change.then(|| find(kit, draft)))
        .push(nothing)
        .push(Column::with_children(rows));
    std::iter::once(libraries.into())
        .chain(has_collections.then(|| collections.into()))
        .chain([singles.into()])
        .collect()
}

/// What there is to read about something that somebody can share.
struct Shown {
    name: String,
    note: String,
    aside: String,
    on: bool,
}

impl Shown {
    fn of<K>(one: draft::Give<K>) -> Self {
        Self {
            name: one.name,
            note: one.note,
            aside: one.aside,
            on: one.on,
        }
    }
}

/// A search for a title to add or to leave out.
fn find<'a>(kit: &Kit, draft: &Draft) -> Element<'a, Message> {
    let field = field::text(kit, draft.find().to_owned())
        .placeholder(SINGLE)
        .icon(Icon::Search)
        .id("share:find")
        .on_input(|text| Message::EditShare(Edit::Find(text)))
        .on_submit(Message::FindToShare);
    let search = (!draft.find().trim().is_empty()).then(|| {
        action(kit, "Search")
            .id("share:search")
            .busy(draft.is_searching())
            .on_press(Message::FindToShare)
    });
    let line = Row::new()
        .push(field)
        .push(search)
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center);
    surface(Paint::none(), line)
        .width(Length::Fill)
        .padding(kit.pad(space::GAP, space::EDGE))
        .into()
}

/// All that the other side gets to see.
fn sees_all<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &Draft,
    room: f32,
    is_wide: bool,
) -> Element<'a, Message> {
    let sharing = &desk.console.sharing;
    let head = bar(kit, draft.sees());
    let head = match sharing.sees() {
        Some((films, series)) => {
            let kinds = [(false, films), (true, series)].map(|(kind, some)| {
                let some = count(some.unsigned_abs());
                (kind, format!("{} {some}", heading(kind)))
            });
            let kinds =
                segments(kit, kinds, &sharing.series, Message::ShowSeries);
            head.trail(kinds.id("share:kinds"))
        }
        None => head,
    };
    let cards = sharing.titles().iter().map(Card::of).collect();
    // All of it together. Beside other things one line is enough.
    let place = Place {
        room,
        is_wide,
        lines: (!is_wide).then_some(1),
    };
    let more = (is_wide && sharing.has_more()).then(|| {
        let more = action(kit, "Show more")
            .id("share:more")
            .on_press(Message::MoreToShare);
        footer(kit, [more])
    });
    column![head, wall(desk, kit, cards, place)]
        .push(more)
        .into()
}

/// The limits beside the work, and what comes of all that.
fn along<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &Draft,
) -> Element<'a, Message> {
    let all = column![bar(kit, LIMITS), scroll(kit, limits(kit, draft))];
    raised(all.push(sum(desk, kit, draft)))
}

/// The same at the end of the work, where there is no room beside it.
fn follows<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &Draft,
) -> Element<'a, Message> {
    inline(kit, LIMITS, limits(kit, draft), sum(desk, kit, draft))
}

/// How much of it, for how many, and until when.
fn limits<'a>(kit: &Kit, draft: &Draft) -> Element<'a, Message> {
    let off = draft.sending;
    let heights = segments(kit, draft.heights(), &draft.height(), |height| {
        Message::EditShare(Edit::Height(height))
    })
    .fill()
    .disabled(off)
    .id("share:height");
    let ends = segments(kit, ENDS, &draft.ends(), |ends| {
        Message::EditShare(Edit::Ends(ends))
    })
    .fill()
    .disabled(off)
    .id("share:ends");
    let ends = column![ends]
        .push(draft.ends().then(|| asked(kit, draft, &LAST_DAY)))
        .spacing(kit.px(space::SMALL));
    let own_name = draft
        .is_new()
        .then(|| group(kit, OWN_NAME.name, None, asked(kit, draft, &OWN_NAME)));
    let all = column![
        group(kit, STREAMS.name, None, asked(kit, draft, &STREAMS)),
        group(kit, PEOPLE.name, None, asked(kit, draft, &PEOPLE)),
        group(kit, PICTURE, None, heights),
        group(kit, UNTIL, None, ends),
    ]
    .push(own_name)
    .spacing(kit.px(20.0));
    surface(Paint::none(), all)
        .width(Length::Fill)
        .padding(kit.px(space::EDGE))
        .into()
}

/// A field with what helps to fill it in.
fn asked<'a>(
    kit: &Kit,
    draft: &Draft,
    one: &'static Asked,
) -> Element<'a, Message> {
    let help = (!one.help.is_empty())
        .then(|| prose(kit, one.help, Type::Small, Ink::Dim));
    column![blank(kit, draft, one)]
        .push(help)
        .spacing(kit.px(6.0))
        .into()
}

fn blank<'a>(
    kit: &Kit,
    draft: &Draft,
    one: &'static Asked,
) -> Element<'a, Message> {
    let blank = one.blank;
    let text = draft.text(blank).to_owned();
    let field = match blank.is_number() {
        true => field::number(kit, text, one.unit).width(Length::Fill),
        false => field::text(kit, text),
    };
    let field = match blank == WHO.blank {
        true => field.icon(Icon::User),
        false => field,
    };
    let field = field
        .id(blank.id())
        .placeholder(one.example)
        .on_input(move |text| Message::EditShare(Edit::Text(blank, text)))
        .on_submit(Message::SaveShare);
    if !blank.is_number() {
        return field.into();
    }
    let [less, more] =
        [-1, 1].map(|by| Message::EditShare(draft.step(blank, by)));
    stepped(kit, blank.id(), field, less, more)
}

/// What comes of all that, as soon as the server has added it up.
fn sum<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &Draft,
) -> Option<Element<'a, Message>> {
    let (title, words) = desk.console.sharing.sum(draft)?;
    let all = column![
        label(kit, title)
            .size(Type::Heading)
            .strong()
            .ink(Ink::Text)
            .lines(2)
            .fill(),
        prose(kit, words, Type::Small, Ink::Soft),
    ];
    let sum = surface(Paint::none(), all.spacing(kit.px(space::TINY)))
        .width(Length::Fill)
        .padding(Padding {
            top: kit.px(14.0),
            right: kit.px(space::EDGE),
            bottom: kit.px(14.0),
            left: kit.px(space::EDGE),
        })
        .edge(Side::Top, tone::seam_strong());
    Some(sum.into())
}
