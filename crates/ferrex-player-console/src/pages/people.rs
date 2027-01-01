//! Everybody with an account: what they may do and see, and their devices.

use super::{Parts, device, known, offered};
use crate::window::Window;
use ferrex_console::{
    capital,
    desk::{Message, Subject},
    people::{Account, Device, Draft, Edit, People},
    question::Question,
    rights::{Held, Rights},
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Seam, Type,
    action::{Action, action},
    bar, entry, field, footer, icon, label,
    paint::{Paint, Side},
    panel, prose, ruled, scroll, segments, space, statement, surface, switch,
    tip, tone,
    workbench::inspector_seam,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, column},
};

const DETAILS: Seam = inspector_seam("people.details");
const PASSWORD: &str = "account:password";

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let Some(all) = &desk.console.people else {
        return Parts::waiting(desk, kit);
    };
    let clock = desk.console.clock();
    let add = action(kit, "Add a person").icon(Icon::Plus);
    let add = desk.offer(add, Message::WriteAccount(None));
    let rows = all.accounts.iter().map(|one| {
        let subject = Subject::Account(one.id);
        let seen = one.seen_at.as_ref();
        let seen =
            seen.map_or("Never here".into(), |at| capital(&clock.ago(at)));
        let name = if one.you {
            format!("{} (you)", one.name)
        } else {
            one.name.clone()
        };
        let ink = if one.active { Ink::Dim } else { Ink::Attention };
        entry(kit, name)
            .icon(Icon::User)
            .detail(one.detail(all), ink)
            .aside(all.sees(one), seen)
            .selected(desk.is_subject(&subject))
            .on_press(Message::Look(subject))
            .into()
    });
    let rows = scroll(kit, Column::with_children(rows));
    let head = statement(kit, all.summary(clock)).trail(add);
    let mut accounts = all.accounts.iter();
    let chosen =
        accounts.find(|one| desk.is_subject(&Subject::Account(one.id)));
    let details = match &desk.account {
        Some(draft) => Some(form(desk, kit, all, draft)),
        None => chosen.map(|one| explained(desk, kit, all, one)),
    };
    Parts::new(panel(column![head, rows])).inspector(DETAILS, details)
}

fn explained<'a>(
    desk: &'a Window,
    kit: &Kit,
    all: &'a People,
    one: &'a Account,
) -> Element<'a, Message> {
    let clock = desk.console.clock();
    let title = |words: &'static str| {
        surface(Paint::none(), label(kit, words).strong())
            .padding(kit.pad(space::GAP, space::EDGE))
            .width(Length::Fill)
            .edge(Side::Top, tone::seam())
    };
    let rights = one.rights(all);
    // An older server does not tell.
    let told = (rights != Rights::default()).then(|| title("Rights"));
    let rights = rights_of(desk, kit, rights, space::EDGE, |held| {
        explained_right(kit, space::EDGE, held)
    });
    let none = one.devices.is_empty().then(|| {
        let words = "They are not signed in anywhere.";
        surface(Paint::none(), prose(kit, words, Type::Small, Ink::Dim))
            .padding(kit.pad(0.0, space::EDGE))
    });
    let devices = one.devices.iter().map(|used| {
        let ask = Question::RemoveDevice {
            account: one.id,
            id: used.id,
            name: used.name.clone(),
        };
        let busy = desk.console.is_busy(&ask.about());
        let out = action(kit, "Sign out").quiet().busy(busy);
        let out = desk.offer(out, Message::Ask(ask));
        owned(kit, used, used.seen(clock), out)
    });
    let more = one.not_listed().map(|words| {
        surface(Paint::none(), prose(kit, words, Type::Small, Ink::Dim))
            .padding(kit.pad(space::GAP, space::EDGE))
    });
    let content = Column::new()
        .push(
            surface(Paint::none(), known(kit, all.facts(one, clock)))
                .padding(kit.pad(space::GAP, space::EDGE))
                .width(Length::Fill),
        )
        .push(told)
        .push(rights)
        .push(title("Devices"))
        .push(none)
        .extend(devices)
        .push(more);
    let (id, name) = (one.id, one.name.clone());
    let remove = Question::RemoveAccount {
        id,
        name: name.clone(),
    };
    let leave = Question::SignOut { id, name };
    let out = desk.console.is_busy(&leave.about());
    let out = action(kit, "Sign out").busy(out);
    let actions = offered([
        desk.offer(action(kit, "Delete").danger(), Message::Ask(remove)),
        desk.offer(out, Message::Ask(leave)),
        desk.offer(action(kit, "Change"), Message::WriteAccount(Some(id))),
    ]);
    let all = Column::new()
        .push(bar(kit, one.name.as_str()))
        .push(scroll(kit, content))
        .push(actions.map(|all| footer(kit, all)));
    surface(Paint::fill(tone::raised()), all).fill().into()
}

/// What somebody may do: what was decided for them alone, and the rest once
/// somebody wants to see it. `row` draws a right, and everything else keeps
/// `inset` from the sides.
fn rights_of<'a>(
    desk: &Window,
    kit: &Kit,
    rights: Rights<'a>,
    inset: f32,
    row: impl Fn(Held<'a>) -> Element<'a, Message>,
) -> Column<'a, Message> {
    let open = desk.all_rights;
    let within = |content: Element<'a, Message>| -> Element<'a, Message> {
        surface(Paint::none(), content)
            .padding(kit.pad(space::SMALL, inset))
            .width(Length::Fill)
            .into()
    };
    let more = rights.more(open).map(|word| {
        let more = action(kit, word).id("account:rights");
        within(more.on_press(Message::AllRights(!open)).into())
    });
    let said = rights
        .said
        .map(|said| within(prose(kit, said, Type::Small, Ink::Dim).into()));
    let mut others = Vec::new();
    for (group, some) in rights.others.into_iter().filter(|_| open) {
        let name = label(kit, group).size(Type::Small).strong();
        others.push(within(name.into()));
        others.extend(some.into_iter().map(&row));
    }
    let own: Vec<_> = rights.own.into_iter().map(&row).collect();
    Column::new()
        .push(said)
        .extend(own)
        .push(more)
        .extend(others)
}

/// Whether somebody may do something, and why.
fn explained_right<'a>(
    kit: &Kit,
    inset: f32,
    held: Held<'a>,
) -> Element<'a, Message> {
    let (sign, ink) = match held.allowed {
        true => (Icon::Check, Ink::Good),
        false => (Icon::X, Ink::Dim),
    };
    let words = column![
        label(kit, held.right.title.as_str())
            .size(Type::Small)
            .fill(),
        prose(kit, held.why, Type::Small, Ink::Dim),
    ]
    .width(Length::Fill);
    let line = Row::new()
        .push(icon(kit, sign).ink(ink))
        .push(words)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    let line = ruled(kit, line).padding(kit.pad(space::SMALL, inset));
    tip(kit, line, held.right.help.as_str()).into()
}

/// A right, and what is decided about it for one person.
fn choose_right<'a>(
    desk: &Window,
    kit: &Kit,
    held: Held<'a>,
) -> Element<'a, Message> {
    let choices = desk.choices(&held);
    if choices.len() < 2 {
        return explained_right(kit, 0.0, held);
    }
    let name = held.right.name.as_str();
    let choice = segments(kit, choices, &held.choice(), move |choice| {
        Message::EditAccount(Edit::Right(name.to_owned(), choice))
    });
    let why: Element<'a, Message> = match held.exception {
        Some(one) => {
            field::text(kit, one.reason.as_deref().unwrap_or_default())
                .placeholder("Why, for whoever looks later")
                .id(format!("why:{name}"))
                .on_input(move |why| {
                    Message::EditAccount(Edit::Reason(name.to_owned(), why))
                })
                .on_submit(Message::SaveAccount)
                .into()
        }
        None => prose(kit, held.why, Type::Small, Ink::Dim).into(),
    };
    let all = column![
        label(kit, held.right.title.as_str()).fill(),
        prose(kit, held.right.help.as_str(), Type::Small, Ink::Dim),
        choice.id(format!("right:{name}")),
        why,
    ]
    .spacing(kit.px(space::SMALL));
    ruled(kit, all).padding(kit.pad(space::GAP, 0.0)).into()
}

fn owned<'a>(
    kit: &Kit,
    used: &'a Device,
    seen: String,
    out: Option<Action<'a, Message>>,
) -> Element<'a, Message> {
    let sign = device(Some(&used.name), used.platform.as_deref());
    let place = used
        .place()
        .map(|place| label(kit, place).size(Type::Small).ink(Ink::Dim).fill());
    let words = Column::new()
        .push(label(kit, used.name.as_str()).size(Type::Small).fill())
        .push(label(kit, seen).size(Type::Small).ink(Ink::Dim).fill())
        .push(place)
        .width(Length::Fill);
    let line = Row::new()
        .push(icon(kit, sign).ink(Ink::Dim))
        .push(words)
        .push(out)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    ruled(kit, line)
        .padding(kit.pad(space::SMALL, space::EDGE))
        .height(56.0)
        .into()
}

/// A new account, or one that somebody changes.
fn form<'a>(
    desk: &'a Window,
    kit: &Kit,
    all: &'a People,
    draft: &'a Draft,
) -> Element<'a, Message> {
    let new = draft.id.is_none();
    let decides = desk.may_decide();
    let asked = |name: &'static str, control: Element<'a, Message>| {
        let name = label(kit, name).size(Type::Small).ink(Ink::Dim);
        column![name, control].spacing(kit.px(space::TINY))
    };
    let name = desk.may_edit(&Edit::Name(String::new())).then(|| {
        let field = field::text(kit, &draft.name)
            .id("account:name")
            .on_input(|text| Message::EditAccount(Edit::Name(text)))
            .on_submit(Message::SaveAccount);
        asked("Name", field.into())
    });
    let username = new.then(|| {
        let field = field::text(kit, &draft.username)
            .id("account:username")
            .on_input(|text| Message::EditAccount(Edit::Username(text)))
            .on_submit(Message::SaveAccount);
        asked("Signs in as", field.into())
    });
    let password = desk.may_edit(&Edit::Password(String::new())).then(|| {
        let shown = desk.revealed.as_deref() == Some(PASSWORD);
        let reveal = Message::Reveal(PASSWORD.into());
        let field = field::secret(kit, &draft.password, shown, reveal)
            .placeholder(if new { "" } else { "Stays as it is" })
            .id(PASSWORD)
            .on_input(|text| Message::EditAccount(Edit::Password(text)))
            .on_submit(Message::SaveAccount);
        asked("Password", field.into())
    });
    // What else happens has to be there before somebody saves it.
    let after_password = (!new && password.is_some())
        .then(|| field::guidance(kit, draft.after_password()));
    let title =
        |text: &'static str| label(kit, text).size(Type::Small).strong();
    type Turn = fn(bool, uuid::Uuid) -> Edit;
    let choice = |name: String, on: bool, turn: Turn, id| {
        let usable = desk.may_edit(&turn(!on, id));
        let turn = move |on| Message::EditAccount(turn(on, id));
        choose(kit, name, on, usable, turn)
    };
    let roles = all.roles.iter().flat_map(|role| {
        let on = draft.roles.contains(&role.id);
        let explained = all.explained(role).filter(|_| on);
        let explained = explained
            .map(|words| prose(kit, words, Type::Small, Ink::Dim).into());
        let name =
            choice(role.title(), on, |on, id| Edit::Role(id, on), role.id);
        std::iter::once(name).chain(explained)
    });
    let everything = draft.libraries.is_none();
    let some = draft.libraries.iter().flat_map(|some| {
        all.libraries.iter().map(move |library| {
            (library.name.clone(), some.contains(&library.id), library.id)
        })
    });
    let some = some.map(|(name, on, id)| {
        choice(name, on, |on, id| Edit::Library(id, on), id)
    });
    let signs_in = desk.may_edit(&Edit::Active(!draft.active)).then(|| {
        let turn = |on| Message::EditAccount(Edit::Active(on));
        choose(kit, "Sign in".into(), draft.active, true, turn)
    });
    let wrong = field::explanation(
        kit,
        draft
            .wrong
            .as_ref()
            .map(|why| format!("Not saved yet. {why}.")),
    );
    let fields = Column::new()
        .push(name)
        .push(username)
        .push(password)
        .push(after_password)
        .spacing(kit.px(space::GAP));
    let mut content = Column::new().push(fields);
    if decides {
        let turn = |on| Message::EditAccount(Edit::Everything(on));
        content = content
            .push(title("They are"))
            .extend(roles)
            .push(title("They see"))
            .push(choose(kit, "Everything".into(), everything, true, turn))
            .extend(some);
    } else if new {
        let words = all.ordinary();
        content = content.push(prose(kit, words, Type::Small, Ink::Soft));
    }
    let may = decides || signs_in.is_some();
    content = content
        .push(may.then(|| title("They may")))
        .push(signs_in)
        .push(
            (!new && may)
                .then(|| field::guidance(kit, draft.after_switching_off())),
        );
    if decides {
        let rights = draft.rights(all);
        content = content.push(rights_of(desk, kit, rights, 0.0, |held| {
            choose_right(desk, kit, held)
        }));
    }
    let content = content.spacing(kit.px(space::SMALL));
    let content = surface(Paint::none(), content)
        .padding(kit.px(space::EDGE))
        .width(Length::Fill);
    let actions = [
        action(kit, "Cancel").on_press(Message::Close),
        action(kit, "Save")
            .lead()
            .busy(draft.sending)
            .on_press(Message::SaveAccount),
    ];
    let all = Column::new()
        .push(bar(kit, draft.title()))
        .push(scroll(kit, content))
        .push(wrong)
        .push(footer(kit, actions));
    surface(Paint::fill(tone::raised()), all).fill().into()
}

/// A name with a switch at its end.
fn choose<'a>(
    kit: &Kit,
    name: String,
    on: bool,
    usable: bool,
    turn: impl Fn(bool) -> Message + 'a,
) -> Element<'a, Message> {
    let id = format!("account:{name}");
    Row::new()
        .push(label(kit, name).fill())
        .push(switch(kit, on, turn).disabled(!usable).id(id))
        .align_y(Alignment::Center)
        .height(kit.px(36.0))
        .into()
}
