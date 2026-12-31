//! What the servers of friends may play from here.

use super::{asked, lost, ticked, title, within};
use crate::{
    pages::{Parts, ink, known, offered, review::another},
    window::Window,
};
use ferrex_console::{
    clock::count,
    desk::{Message, Subject},
    page::Page,
    shares::{Share, Title, Use},
    sharing::{
        draft::{
            APART, Asked, Blank, COLLECTIONS, Draft, Edit, LATER, LIBRARIES,
            NOTHING, PICTURE, SINGLES, STATES, WHOLE,
        },
        shown::{
            ADD, CONTENT, FREE, INVITES, NO_PLAYS, NONE, ONCE, OVER, PLACES,
            PLAYS, SAME, VIEWERS,
        },
    },
    sources::shown::COMPARE,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Seam, Type, action, bar, choice, code, empty, entry, field,
    footer, icon, label,
    paint::{Paint, Side},
    panel, prose, ruled, scroll, segments, space, statement, surface, switch,
    tone,
    workbench::inspector_seam,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row},
};

const DETAILS: Seam = inspector_seam("sources.share");
/// Room for a name, what it allows and how it is, as for a source.
const SHELF: f32 = 104.0;
/// Room for a title, and below it whether it is in a share.
const SINGLE: f32 = 78.0;

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let sharing = &desk.console.sharing;
    let Some(all) = &sharing.all else {
        return match sharing.trouble() {
            Some(why) => {
                let title = "The shares cannot be shown";
                let again = Message::Open(Page::Sources);
                Parts::new(panel(lost(kit, title, why, again)))
            }
            None => Parts::waiting(desk, kit),
        };
    };
    let add = action(kit, ADD).icon(Icon::Plus);
    let new = Message::WriteShare(None);
    let main: Element<'_, Message> = if all.is_empty() {
        empty(kit, Icon::Users, NONE, INVITES)
            .action(desk.offer(add.lead(), new))
            .into()
    } else {
        let head =
            statement(kit, sharing.summary()).trail(desk.offer(add, new));
        let rows = all.iter().map(|one| row(desk, kit, one));
        scroll(kit, Column::new().push(head).extend(rows)).into()
    };
    let details = match (&desk.share, &desk.subject) {
        (Some(draft), _) => Some(form(desk, kit, draft)),
        (None, Some(Subject::Share(id))) => {
            sharing.share(*id).map(|one| explained(desk, kit, one))
        }
        _ => None,
    };
    Parts::new(panel(main)).inspector(DETAILS, details)
}

/// One share in the list.
fn row<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
) -> Element<'a, Message> {
    let clock = desk.console.clock();
    let subject = Subject::Share(one.id);
    let selected = desk.is_subject(&subject);
    let kit = &kit.lit(selected);
    // How far it goes, and until when, has to be read to its end.
    let small = |words: String, ink| prose(kit, words, Type::Small, ink);
    let (status, mood) = one.status(clock);
    let name = label(kit, one.name.as_str()).size(Type::Heading).strong();
    let words = Column::new()
        .push(name.fill())
        .push(small(one.limits.say(clock), Ink::Soft))
        .push(small(status, ink(mood)))
        .width(Length::Fill);
    let content = Row::new()
        .push(icon(kit, Icon::Users).size(26.0).ink(Ink::Dim))
        .push(words)
        .push(runs(kit, one))
        .spacing(kit.px(space::EDGE))
        .align_y(Alignment::Center);
    ruled(kit, content)
        .measured()
        .height(SHELF)
        .padding(kit.pad(super::MARGIN, space::EDGE))
        .selected(selected)
        .id(format!("share:{}", one.id))
        .on_press(Message::Look(subject))
        .into()
}

/// Whether titles play from here, if somebody can switch that.
fn runs<'a>(kit: &Kit, one: &Share) -> Option<choice::Switch<'a, Message>> {
    let id = one.id;
    let turn = move |on: bool| Message::PauseShare(id, !on);
    Some(switch(kit, one.runs()?, turn).id(format!("switch:{id}")))
}

fn explained<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
) -> Element<'a, Message> {
    let clock = desk.console.clock();
    let used = desk.console.sharing.used(one.id);
    let (status, mood) = one.status(clock);
    let over = one.is_over();
    let over = over.then(|| prose(kit, OVER, Type::Small, Ink::Dim));
    let on = if one.runs() == Some(true) {
        "On"
    } else {
        "Off"
    };
    let now = Column::new()
        .push(prose(kit, status, Type::Body, ink(mood)))
        .push(over)
        .push(runs(kit, one).map(|runs| runs.named(on)))
        .spacing(kit.px(space::GAP));
    let now = surface(Paint::none(), now)
        .padding(kit.px(space::EDGE))
        .width(Length::Fill);
    let digits = one.code.as_ref().filter(|_| one.is_asked());
    let digits = digits.map(|digits| compare(kit, digits, SAME));
    let facts = surface(Paint::none(), known(kit, one.facts(clock)))
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Top, tone::seam());
    let content = Column::new()
        .push(now)
        .push(digits)
        .push(facts)
        .push(used.map(|used| seen(desk, kit, one, used)));
    // Nobody changes what they have not seen yet.
    let is_new = used.is_none();
    let (id, end) = (one.id, one.end());
    let is_busy = |about: &str| desk.console.is_busy(about);
    let actions = if one.is_over() {
        let again = action(kit, "Invite again").disabled(is_new);
        offered([desk.offer(again, Message::InviteAgain(id))])
    } else {
        let ends = action(kit, end.yes()).danger().busy(is_busy(&end.about()));
        let change = action(kit, "Change").disabled(is_new);
        let agree = action(kit, "Let it in")
            .lead()
            .busy(is_busy(&format!("agree {id}")));
        offered([
            desk.offer(ends, Message::Ask(end)),
            desk.offer(change, Message::WriteShare(Some(id))),
            desk.offer(agree, Message::Agree(id))
                .filter(|_| one.is_asked()),
        ])
    };
    let all = Column::new()
        .push(bar(kit, one.name.as_str()))
        .push(scroll(kit, content))
        .push(actions.map(|all| footer(kit, all)));
    surface(Paint::fill(tone::raised()), all).fill().into()
}

/// Digits that two owners compare.
pub(super) fn compare<'a>(
    kit: &Kit,
    digits: &'a str,
    help: &'a str,
) -> Element<'a, Message> {
    // Somebody reads them out on the phone.
    let digits = label(kit, digits).size(Type::Statement).strong();
    let all = Column::new()
        .push(digits)
        .push(prose(kit, help, Type::Small, Ink::Soft))
        .spacing(kit.px(space::SMALL));
    Column::new()
        .push(title(kit, COMPARE))
        .push(within(kit, all))
        .into()
}

/// What is in a share, and what was watched.
fn seen<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Share,
    used: &'a Use,
) -> Element<'a, Message> {
    let clock = desk.console.clock();
    let id = one.id;
    let limited = one.limits.viewers.is_some() && !one.is_over();
    let viewers = used.viewers().into_iter().filter(|_| limited);
    let viewers = viewers.map(|alias| {
        let free = action(kit, FREE)
            .quiet()
            .id(format!("free:{alias}"))
            .busy(desk.console.is_busy(&format!("free {alias}")));
        let line = Row::new()
            .push(icon(kit, Icon::User).ink(Ink::Dim))
            .push(label(kit, alias).fill())
            .push(desk.offer(free, Message::FreeViewer(id, alias.to_owned())))
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center);
        ruled(kit, line).into()
    });
    let viewers: Vec<Element<'a, Message>> = viewers.collect();
    let plays = used.recent().map(|play| {
        let row = entry(kit, play.title.as_str());
        row.detail(play.say(clock), Ink::Dim).into()
    });
    let small = |words| within(kit, prose(kit, words, Type::Small, Ink::Soft));
    let quiet = used.plays.is_empty().then(|| small(NO_PLAYS));
    let libraries = desk.console.libraries.as_ref();
    let facts = used.facts(libraries, desk.console.sharing.collections());
    let mut all = Column::new()
        .push(title(kit, CONTENT))
        .push(within(kit, known(kit, facts)));
    if !viewers.is_empty() {
        all = all
            .push(title(kit, VIEWERS))
            .push(small(PLACES))
            .extend(viewers);
    }
    all.push(title(kit, PLAYS)).push(quiet).extend(plays).into()
}

/// A new share, or one that somebody changes. An invitation that was just
/// made takes its place.
fn form<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &'a Draft,
) -> Element<'a, Message> {
    if let Some(link) = &draft.link {
        // Nobody can see it again, so this is the one thing to do here.
        let copy = Message::Copy(link.clone());
        let copy = action(kit, "Copy").icon(Icon::Copy).lead().on_press(copy);
        let content = Column::new()
            .push(code(kit, "Invitation", link.as_str(), None))
            .push(prose(kit, ONCE, Type::Body, Ink::Soft))
            .spacing(kit.px(space::GAP));
        let content = surface(Paint::none(), content)
            .padding(kit.px(space::EDGE))
            .width(Length::Fill);
        let done = action(kit, "Done").on_press(Message::Close);
        let all = Column::new()
            .push(bar(kit, draft.text(Blank::Name)))
            .push(scroll(kit, content))
            .push(footer(kit, [done, copy]));
        return surface(Paint::fill(tone::raised()), all).fill().into();
    }
    let heights =
        segments(kit, draft.heights(), &draft.height(), move |height| {
            Message::EditShare(Edit::Height(height))
        });
    let libraries = draft.libraries(desk.console.libraries.as_ref());
    let libraries = libraries.map(|(one, on)| {
        let turn = Message::EditShare(Edit::Library(one.id, !on));
        let titles = Some(count(one.titles));
        let id = format!("share:library:{}", one.id);
        ticked(kit, &id, one.name.clone(), titles, on, turn)
    });
    let small = |words| prose(kit, words, Type::Small, Ink::Dim);
    let above = |words| label(kit, words).size(Type::Small).strong();
    let well = |rows: Vec<Element<'a, Message>>| {
        surface(Paint::well(), Column::with_children(rows)).width(Length::Fill)
    };
    let collections = draft.collections(desk.console.sharing.collections());
    let collections = collections.map(|(one, on)| {
        let turn = Message::EditShare(Edit::Collection(one.id, !on));
        let titles = Some(count(one.titles.unsigned_abs()));
        let id = format!("share:collection:{}", one.id);
        ticked(kit, &id, one.title.clone(), titles, on, turn)
    });
    let collections: Vec<_> = collections.collect();
    let collections = (!collections.is_empty()).then(|| {
        Column::new()
            .push(above(COLLECTIONS))
            .push(well(collections))
            .push(small(LATER))
            .spacing(kit.px(space::GAP))
    });
    let content = Column::new()
        .extend(draft.asks().map(|one| blank(kit, draft, one)))
        .push(asked(kit, PICTURE, heights.id("share:picture"), ""))
        .push(above(LIBRARIES))
        .push(well(libraries.collect()))
        .push(small(WHOLE))
        .push(collections)
        .push(above(SINGLES))
        .push(small(APART))
        .push(singles(kit, draft))
        .spacing(kit.px(space::GAP));
    let content = surface(Paint::none(), content)
        .padding(kit.px(space::EDGE))
        .width(Length::Fill);
    let wrong = draft.wrong.as_ref();
    let wrong = wrong.map(|why| format!("Not saved yet. {why}."));
    let wrong = surface(Paint::none(), field::guidance(kit, wrong))
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill);
    let actions = [
        action(kit, "Cancel").on_press(Message::Close),
        action(kit, draft.saves())
            .lead()
            .busy(draft.sending)
            .on_press(Message::SaveShare),
    ];
    let all = Column::new()
        .push(bar(kit, draft.title()))
        .push(scroll(kit, content))
        .push(wrong)
        .push(footer(kit, actions));
    surface(Paint::fill(tone::raised()), all).fill().into()
}

/// Titles that are in it or not whatever the libraries say, and a search for
/// more.
fn singles<'a>(kit: &Kit, draft: &'a Draft) -> Element<'a, Message> {
    let chosen = draft.singles().iter().map(|(one, is_in)| {
        let states = segments(kit, STATES, is_in, move |is_in| {
            Message::EditShare(Edit::Single(one.clone(), is_in))
        });
        let words = Column::new()
            .push(label(kit, one.named()).fill())
            .push(states.id(format!("single:{}", one.id)))
            .spacing(kit.px(space::TINY))
            .width(Length::Fill);
        let forget = action(kit, "Leave it to the libraries")
            .quiet()
            .only_icon(Icon::X)
            .id(format!("forget:{}", one.id))
            .on_press(Message::EditShare(Edit::Forget(one.id)));
        let line = Row::new()
            .push(icon(kit, kind(one)).ink(Ink::Dim))
            .push(words)
            .push(forget)
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center);
        ruled(kit, line).height(SINGLE).into()
    });
    let search = another(
        kit,
        "Words in a title",
        draft.find(),
        draft.is_searching(),
        |words| Message::EditShare(Edit::Find(words)),
        Message::FindToShare,
    );
    let nothing = draft.finds_nothing();
    let nothing = nothing.then(|| prose(kit, NOTHING, Type::Small, Ink::Dim));
    let found = draft.found().map(|(one, word, is_in)| {
        let single = Edit::Single(one.clone(), is_in);
        entry(kit, one.named())
            .icon(kind(one))
            .detail(word, Ink::Live)
            .id(format!("found:{}", one.id))
            .on_press(Message::EditShare(single))
            .into()
    });
    Column::new()
        .extend(chosen)
        .push(search)
        .push(nothing)
        .extend(found)
        .spacing(kit.px(space::SMALL))
        .into()
}

fn kind(title: &Title) -> Icon {
    if title.series { Icon::Tv } else { Icon::Film }
}

fn blank<'a>(
    kit: &Kit,
    draft: &'a Draft,
    one: &'static Asked,
) -> Element<'a, Message> {
    let blank = one.blank;
    let control = field::text(kit, draft.text(blank))
        .placeholder(one.example)
        .id(blank.id())
        .on_input(move |text| Message::EditShare(Edit::Text(blank, text)))
        .on_submit(Message::SaveShare);
    asked(kit, one.name, control, one.help)
}
