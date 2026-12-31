//! Sources: what somebody else has and lets play here, how to connect it, and
//! what is taken from it.

mod catalogue;
mod rules;
mod shared;

use super::{Parts, ink, known, offered};
use crate::window::Window;
use ferrex_console::{
    capital,
    desk::{Message, Subject, Tab},
    origins::{Kind, Origin},
    page::Page,
    question::Question,
    sources::{
        draft::{Asked, Draft, Edit},
        shown::{ADD, AGREES, INVITES, JOIN, NONE, SAME},
        viewers::{CHOICES, MEANS, NOBODY, TITLE, Who},
    },
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Seam, Type,
    action::{Action, action},
    actions, bar, choice, empty, failed, field, footer, icon, label,
    paint::{Edges, Paint, Side},
    panel, prose, ruled, scroll, segments, space, statement, surface, switch,
    tone,
    workbench::inspector_seam,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, column},
};

const DETAILS: Seam = inspector_seam("sources.details");
/// Room for a name, what it has and how it is, as for a library.
const SHELF: f32 = 104.0;
/// What stays free above and below them, however many lines they take.
const MARGIN: f32 = 14.0;
/// The height of something to choose.
const TICKED: f32 = 38.0;

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    if desk.tab == Tab::Shared {
        return shared::view(desk, kit);
    }
    let sources = &desk.console.sources;
    let Some(all) = &sources.all else {
        return match sources.trouble() {
            Some(why) => {
                let title = "The sources cannot be shown";
                let again = Message::Open(Page::Sources);
                Parts::new(panel(lost(kit, title, why, again)))
            }
            None => Parts::waiting(desk, kit),
        };
    };
    let add = action(kit, ADD).icon(Icon::Plus);
    let join = action(kit, JOIN).icon(Icon::Users);
    let main: Element<'_, Message> = match desk.tab {
        _ if all.is_empty() => empty(kit, Icon::Cloud, NONE, INVITES)
            .action(desk.offer(add.lead(), Message::WriteSource(None)))
            .action(desk.offer(join, Message::JoinServer))
            .into(),
        Tab::Catalogue => return catalogue::view(desk, kit),
        Tab::Taking => return rules::view(desk, kit),
        _ => {
            let both = offered([
                desk.offer(join, Message::JoinServer),
                desk.offer(add, Message::WriteSource(None)),
            ]);
            let brings = sources.brings().unwrap_or_default();
            let head = statement(kit, sources.summary())
                .note(brings, Ink::Dim)
                .trail(both.map(|both| actions(kit, both)));
            let rows = all.iter().map(|one| row(desk, kit, one));
            scroll(kit, Column::new().push(head).extend(rows)).into()
        }
    };
    let details = match (&desk.source, &desk.subject) {
        (Some(draft), _) => Some(form(desk, kit, draft)),
        (None, Some(Subject::Source(id))) => {
            sources.source(*id).map(|one| explained(desk, kit, one))
        }
        _ => None,
    };
    Parts::new(panel(main)).inspector(DETAILS, details)
}

fn sign(kind: Kind) -> Icon {
    match kind {
        Kind::Peer => Icon::Users,
        Kind::Xtream | Kind::Unknown => Icon::Cloud,
    }
}

/// One source in the list.
fn row<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
) -> Element<'a, Message> {
    let clock = desk.console.clock();
    let subject = Subject::Source(one.id);
    let selected = desk.is_subject(&subject);
    let kit = &kit.lit(selected);
    let small =
        |words: String, ink: Ink| label(kit, words).size(Type::Small).ink(ink);
    let (status, mood) = one.status(clock);
    let terms = one.terms(clock);
    let terms = terms.map(|words| prose(kit, words, Type::Small, Ink::Dim));
    // What is wrong with it has to be read to its end.
    let status = Row::new()
        .push(prose(kit, status, Type::Small, ink(mood)))
        .push(terms)
        .spacing(kit.px(space::GAP))
        .wrap()
        .vertical_spacing(0.0);
    let name = label(kit, one.name.as_str()).size(Type::Heading).strong();
    let words = Column::new()
        .push(name.fill())
        .push(prose(kit, one.holds(), Type::Small, Ink::Soft))
        .push(status)
        .width(Length::Fill);
    let connected = !one.waits();
    let taken = connected.then(|| {
        column![
            small(capital(&one.titles.taken()), Ink::Text).strong(),
            small("in your libraries".into(), Ink::Dim),
        ]
        .align_x(Alignment::End)
    });
    let looks = looks(desk, kit, one, true).filter(|_| connected);
    let content = Row::new()
        .push(icon(kit, sign(one.kind)).size(26.0).ink(Ink::Dim))
        .push(words)
        .push(taken)
        .push(looks)
        .push(connected.then(|| turned(kit, one)))
        .spacing(kit.px(space::EDGE))
        .align_y(Alignment::Center);
    ruled(kit, content)
        .measured()
        .height(SHELF)
        .padding(kit.pad(MARGIN, space::EDGE))
        .selected(selected)
        .id(format!("source:{}", one.id))
        .on_press(Message::Look(subject))
        .into()
}

/// The button for its catalogue, a small one in the list.
fn looks<'a>(
    desk: &Window,
    kit: &Kit,
    one: &Origin,
    small: bool,
) -> Option<Action<'a, Message>> {
    let (word, begins) = one.looks()?;
    let sign = if begins {
        Icon::RefreshCw
    } else {
        Icon::Square
    };
    let button = action(kit, word)
        .id(format!("look:{}", one.id))
        .busy(desk.console.is_busy(&format!("look {}", one.id)));
    let button = if small {
        button.only_icon(sign)
    } else {
        button.icon(sign)
    };
    desk.offer(button, Message::LookThrough(one.id, begins))
}

/// Whether titles play from it.
fn turned<'a>(kit: &Kit, one: &Origin) -> choice::Switch<'a, Message> {
    let id = one.id;
    switch(kit, one.enabled, move |on| Message::SwitchSource(id, on))
        .id(format!("switch:{id}"))
}

fn title<'a>(kit: &Kit, words: &'a str) -> Element<'a, Message> {
    surface(Paint::none(), label(kit, words).strong())
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Top, tone::seam())
        .into()
}

/// Something that keeps its distance from the sides.
fn within<'a>(
    kit: &Kit,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    surface(Paint::none(), content)
        .padding(iced::Padding {
            top: 0.0,
            ..kit.pad(space::EDGE, space::EDGE)
        })
        .width(Length::Fill)
        .into()
}

fn explained<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
) -> Element<'a, Message> {
    let (status, mood) = one.status(desk.console.clock());
    let on = if one.enabled { "On" } else { "Off" };
    let both = (!one.waits()).then(|| {
        Row::new()
            .push(looks(desk, kit, one, false))
            .push(turned(kit, one).named(on))
            .spacing(kit.px(space::EDGE))
            .align_y(Alignment::Center)
    });
    let now = Column::new()
        .push(prose(kit, status, Type::Body, ink(mood)))
        .push(both)
        .spacing(kit.px(space::GAP));
    let now = surface(Paint::none(), now)
        .padding(kit.px(space::EDGE))
        .width(Length::Fill);
    let digits = one.code.as_ref();
    let digits = digits.map(|digits| shared::compare(kit, digits, SAME));
    let content = Column::new().push(now).push(digits);
    let content = if one.waits() {
        let asks = looks(desk, kit, one, false).map(|one| actions(kit, [one]));
        let asks = Column::new()
            .push(prose(kit, AGREES, Type::Small, Ink::Soft))
            .push(asks)
            .spacing(kit.px(space::GAP));
        let asks = surface(Paint::none(), asks)
            .padding(kit.pad(space::GAP, space::EDGE))
            .width(Length::Fill)
            .edge(Side::Top, tone::seam());
        content.push(asks)
    } else {
        connected(desk, kit, one, content)
    };
    let end = Question::LeaveSource {
        id: one.id,
        name: one.name.clone(),
        friend: one.kind == Kind::Peer,
    };
    let ends = action(kit, end.yes())
        .danger()
        .busy(desk.console.is_busy(&end.about()));
    let change = Message::WriteSource(Some(one.id));
    let actions = offered([
        desk.offer(ends, Message::Ask(end)),
        desk.offer(action(kit, "Change"), change)
            .filter(|_| one.can_change()),
    ]);
    let all = Column::new()
        .push(bar(kit, one.name.as_str()))
        .push(scroll(kit, content))
        .push(actions.map(|all| footer(kit, all)));
    surface(Paint::fill(tone::raised()), all).fill().into()
}

/// Adds what there is to know and to decide about a source that lets titles
/// play here.
fn connected<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
    content: Column<'a, Message>,
) -> Column<'a, Message> {
    let clock = desk.console.clock();
    let facts = surface(Paint::none(), known(kit, one.facts(clock)))
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Top, tone::seam());
    let leads = [("Catalogue", Tab::Catalogue), ("Rules", Tab::Taking)];
    let leads = leads.map(|(word, tab)| {
        let open = Message::OpenSource(one.id, tab);
        desk.offer(action(kit, word).id(format!("open:{word}")), open)
    });
    let next = one.next();
    let next = next.map(|words| prose(kit, words, Type::Small, Ink::Soft));
    let titles = Column::new()
        .push(next)
        .push(offered(leads).map(|leads| actions(kit, leads)))
        .spacing(kit.px(space::GAP));
    let content = content
        .push(facts)
        .push(title(kit, "Its titles"))
        .push(within(kit, titles))
        .push(title(kit, TITLE))
        .push(within(kit, watched_by(desk, kit, one)));
    let Some(last) = &one.refresh else {
        return content;
    };
    let held = last.held();
    let held = held.map(|words| prose(kit, words, Type::Small, Ink::Soft));
    let look = Column::new()
        .push(known(kit, last.facts(clock)))
        .push(held)
        .spacing(kit.px(space::GAP));
    content
        .push(title(kit, last.title()))
        .push(within(kit, look))
}

/// Who may watch from it.
fn watched_by<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
) -> Column<'a, Message> {
    let sources = &desk.console.sources;
    let id = one.id;
    let everybody = sources.is_for_everybody(one);
    let choices = segments(kit, CHOICES, &everybody, move |all| {
        Message::LetWatch(id, Who::Everybody(all))
    });
    let all = sources.viewers(one, desk.console.people.as_ref());
    let accounts = all.into_iter().map(|(account, name, may)| {
        let turn = Message::LetWatch(id, Who::Account(account, !may));
        ticked(kit, &format!("viewer:{account}"), name, None, may, turn)
    });
    let accounts: Vec<_> = accounts.collect();
    let accounts = (!accounts.is_empty()).then(|| {
        surface(Paint::well(), Column::with_children(accounts))
            .width(Length::Fill)
    });
    let nobody = sources.is_for_nobody(one);
    let nobody =
        nobody.then(|| prose(kit, NOBODY, Type::Small, Ink::Attention));
    Column::new()
        .push(choices.id("source:viewers"))
        .push(accounts)
        .push(nobody)
        .push(prose(kit, MEANS, Type::Small, Ink::Soft))
        .spacing(kit.px(space::GAP))
}

/// Something to choose: a box, its name, and what there is to know about it.
fn ticked<'a>(
    kit: &Kit,
    id: &str,
    name: String,
    aside: Option<String>,
    on: bool,
    turn: Message,
) -> Element<'a, Message> {
    let sign = on.then(|| icon(kit, Icon::Check).size(13.0).ink(Ink::Live));
    let line = if on { kit.mark() } else { tone::seam_strong() };
    let paint = Paint::fill(tone::track()).edges(Edges::all(line));
    let tick = surface(paint, Row::new().push(sign))
        .width(kit.px(18.0))
        .height(kit.px(18.0))
        .center();
    let aside =
        aside.map(|words| label(kit, words).size(Type::Small).ink(Ink::Dim));
    let line = Row::new()
        .push(tick)
        .push(label(kit, name).fill())
        .push(aside)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    ruled(kit, line)
        .height(TICKED)
        .id(id.to_owned())
        .on_press(turn)
        .into()
}

/// Which source a page is about, if there are several.
fn which<'a>(
    desk: &'a Window,
    kit: &Kit,
    tab: Tab,
) -> Option<Element<'a, Message>> {
    let sources = &desk.console.sources;
    let all = sources.all.as_ref().filter(|all| all.len() > 1)?;
    let open = sources.open()?.id;
    let names = all.iter().map(|one| (one.id, one.name.as_str()));
    let choice = choice(kit, names, Some(&open), move |id| {
        Message::OpenSource(id, tab)
    });
    let choice = choice.id("sources:open").width(kit.px(180.0));
    Some(choice.into())
}

/// Something could not be read, with a way to ask once more.
fn lost<'a>(
    kit: &Kit,
    title: &'a str,
    why: &str,
    again: Message,
) -> Element<'a, Message> {
    let again = action(kit, "Try again").on_press(again);
    failed(kit, title, format!("{why}.")).action(again).into()
}

/// A new source, or one that somebody changes.
fn form<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &'a Draft,
) -> Element<'a, Message> {
    let intro = draft.intro();
    let intro = intro.map(|words| prose(kit, words, Type::Small, Ink::Dim));
    let asks = draft.asks().iter();
    let content = Column::new()
        .push(intro)
        .extend(asks.map(|one| blank(desk, kit, draft, one)))
        .spacing(kit.px(space::GAP));
    let content = surface(Paint::none(), content)
        .padding(kit.px(space::EDGE))
        .width(Length::Fill);
    let trying = draft.can_try().then(|| {
        action(kit, "Try")
            .busy(draft.trying)
            .on_press(Message::TrySource)
    });
    let save = action(kit, draft.saves())
        .lead()
        .busy(draft.sending)
        .on_press(Message::SaveSource);
    let cancel = action(kit, "Cancel").on_press(Message::Close);
    let actions = std::iter::once(cancel).chain(trying).chain([save]);
    let all = Column::new()
        .push(bar(kit, draft.title()))
        .push(scroll(kit, content))
        .push(answer(desk, kit, draft))
        .push(footer(kit, actions));
    surface(Paint::fill(tone::raised()), all).fill().into()
}

/// What came of a try, or what is wrong. Both take the same room.
fn answer<'a>(desk: &Window, kit: &Kit, draft: &Draft) -> Element<'a, Message> {
    let said: Element<'a, Message> = match &draft.works {
        Some(account) => {
            let words = format!("{}.", account.say(desk.console.clock()));
            let words = prose(kit, words, Type::Small, Ink::Good);
            Row::new()
                .push(icon(kit, Icon::Check).size(14.0).ink(Ink::Good))
                .push(words.width(Length::Fill))
                .spacing(kit.px(space::SMALL))
                .height(2.0 * kit.type_size(Type::Small).1)
                .into()
        }
        None => {
            let wrong = draft.wrong.as_ref();
            let wrong = wrong.map(|(title, why)| format!("{title}. {why}."));
            field::guidance(kit, wrong)
        }
    };
    surface(Paint::none(), said)
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .into()
}

fn blank<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &'a Draft,
    one: &'static Asked,
) -> Element<'a, Message> {
    let (blank, id) = (one.blank, one.blank.id());
    let text = draft.text(blank);
    let control = if blank.is_secret() {
        let shown = desk.revealed.as_deref() == Some(id);
        field::secret(kit, text, shown, Message::Reveal(id.into()))
    } else {
        field::text(kit, text)
    };
    let control = control
        .placeholder(draft.example(one))
        .id(id)
        .on_input(move |text| Message::EditSource(Edit(blank, text)))
        .on_submit(Message::SaveSource);
    asked(kit, one.name, control, one.help)
}

/// Something to fill in or to choose with its name above it, and below it
/// what helps with that.
fn asked<'a>(
    kit: &Kit,
    name: &'a str,
    control: impl Into<Element<'a, Message>>,
    help: &'a str,
) -> Element<'a, Message> {
    let help =
        (!help.is_empty()).then(|| prose(kit, help, Type::Small, Ink::Dim));
    let control: Element<'a, Message> = control.into();
    Column::new()
        .push(label(kit, name).size(Type::Small).ink(Ink::Dim))
        .push(control)
        .push(help)
        .spacing(kit.px(space::TINY))
        .into()
}
