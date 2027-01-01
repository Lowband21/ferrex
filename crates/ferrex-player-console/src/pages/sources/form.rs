//! A new source, a change of one, and another login for one that refuses what
//! it has.

use super::{ALONG, Parts, head, inline, middle, pane, why};
use crate::window::Window;
use ferrex_console::{
    Mood,
    desk::Message,
    sources::draft::{ANSWER, Asked, Draft, Edit, KINDS, RETRY},
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action,
    action::Action,
    actions, decision,
    field::{self, Field},
    icon,
    paint::{Paint, Side},
    prose, segments,
    setting::{Setting, setting},
    space, surface, tone,
};
use iced::{
    Alignment, Element, Length, Padding, Size,
    widget::{Column, Row, column, container},
};

const GOOD: &str = "Good to know";

pub(super) fn view<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &'a Draft,
    narrow: bool,
) -> Parts<'a, Message> {
    let top = move |kit: &Kit, _: f32| {
        let (title, note) = draft.title();
        let kinds = draft.is_new().then(|| {
            let turn = |joins| match joins {
                true => Message::JoinServer,
                false => Message::WriteSource(None),
            };
            let kinds = segments(kit, KINDS, &draft.joins(), turn)
                .id("source:kind")
                .disabled(draft.sending);
            above_work(kit, kinds)
        });
        let head = head(kit, title, (note, Mood::Quiet), None);
        column![head].push(kinds).into()
    };
    let work = move |kit: &Kit, _: Size| {
        let lines = draft.asks().iter().map(|one| {
            let save = Message::SaveSource;
            line(desk, kit, draft, one, Message::EditSource, save).into()
        });
        let good = narrow.then(|| inline(kit, GOOD, about(kit, draft), None));
        Column::with_children(lines)
            .push(answer(desk, kit, draft))
            .push(good)
            .into()
    };
    let cancel = action(kit, "Cancel")
        .id("source:cancel")
        .on_press(Message::Close);
    let tries = draft.can_try().then(|| {
        action(kit, "Try it")
            .id("source:try")
            .busy(draft.trying)
            .disabled(draft.sending)
            .on_press(Message::TrySource)
    });
    let save = saves(kit, draft, Message::SaveSource);
    let all = std::iter::once(cancel).chain(tries).chain([save]);
    let below = decision(kit, draft.note(), all).whole().into();
    let main = middle(desk, kit, top, work, Some(below));
    let along = (!narrow).then(|| pane(kit, GOOD, about(kit, draft), None));
    Parts::new(main).inspector(ALONG, along)
}

/// A choice between the name of something and the work below it.
pub(super) fn above_work<'a>(
    kit: &Kit,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    surface(Paint::none(), content)
        .width(Length::Fill)
        .padding(Padding {
            top: 0.0,
            right: kit.px(space::EDGE),
            bottom: kit.px(16.0),
            left: kit.px(space::EDGE),
        })
        .into()
}

/// The fields for another login.
pub(super) fn again<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &'a Draft,
) -> Element<'a, Message> {
    let lines = draft.asks().iter().enumerate().map(|(at, one)| {
        let save = Message::SaveLogin;
        let line = line(desk, kit, draft, one, Message::EditLogin, save);
        // What it says about the old one ends right above the first field.
        if at == 0 { line.first() } else { line }.into()
    });
    Column::with_children(lines)
        .push(answer(desk, kit, draft))
        .into()
}

/// What tries that login.
pub(super) fn tries<'a>(kit: &Kit, draft: &'a Draft) -> Element<'a, Message> {
    let save = saves(kit, draft, Message::SaveLogin);
    decision(kit, draft.note(), [save])
        .summary(RETRY)
        .whole()
        .into()
}

fn saves<'a>(kit: &Kit, draft: &Draft, save: Message) -> Action<'a, Message> {
    action(kit, draft.saves())
        .lead()
        .id("source:save")
        .busy(draft.sending)
        .disabled(!draft.can_save())
        .on_press(save)
}

/// Something to fill in, with what helps with that beside it.
fn line<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &'a Draft,
    one: &'static Asked,
    edit: fn(Edit) -> Message,
    save: Message,
) -> Setting<'a, Message> {
    let (blank, id) = (one.blank, one.blank.id());
    let text = draft.text(blank);
    let field = if blank.is_secret() {
        let shown = desk.revealed.as_deref() == Some(id);
        field::secret(kit, text, shown, Message::Reveal(id.into()))
    } else if blank.is_number() {
        field::number(kit, text, "")
    } else {
        field::text(kit, text)
    };
    let field = field
        .id(id)
        .placeholder(draft.example(one))
        .on_input(move |text| edit(Edit(blank, text)))
        .on_submit(save);
    let control: Element<'a, Message> = match blank.is_number() {
        true => {
            let [less, more] = [-1, 1].map(|by| edit(draft.step(blank, by)));
            stepped(kit, id, field, less, more)
        }
        false => field.into(),
    };
    let line = setting(kit, one.name, control).alone();
    match one.help {
        "" => line,
        help => line.help(help),
    }
}

/// A field for a number, with one fewer and one more beside it.
pub(super) fn stepped<'a>(
    kit: &Kit,
    id: &str,
    field: Field<'a, Message>,
    less: Message,
    more: Message,
) -> Element<'a, Message> {
    let keys = (less.clone(), more.clone());
    let field = field.on_step(move |by| match by < 0 {
        true => keys.0.clone(),
        false => keys.1.clone(),
    });
    let less = action(kit, "One fewer")
        .only_icon(Icon::Minus)
        .id(format!("{id}:less"))
        .on_press(less);
    let more = action(kit, "One more")
        .only_icon(Icon::Plus)
        .id(format!("{id}:more"))
        .on_press(more);
    Row::new()
        .push(field)
        .push(actions(kit, [less, more]))
        .spacing(kit.px(space::TINY))
        .align_y(Alignment::Center)
        .into()
}

/// What the server says about it: that it works, or what is wrong.
fn answer<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &Draft,
) -> Option<Element<'a, Message>> {
    let (sign, ink, words) = match (&draft.works, &draft.wrong) {
        (Some(account), _) => {
            let words = account.say(desk.console.clock());
            (Icon::Check, Ink::Good, words)
        }
        (None, Some((title, why))) => {
            let words = format!("{title}. {}.", why.trim_end_matches('.'));
            (Icon::TriangleAlert, Ink::Attention, words)
        }
        (None, None) => return None,
    };
    let line = Row::new()
        .push(icon(kit, sign).ink(ink))
        .push(prose(kit, words, Type::Body, ink).width(Length::Fill))
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    let line = surface(Paint::none(), line)
        .width(Length::Fill)
        .padding(kit.pad(14.0, space::EDGE))
        .edge(Side::Top, tone::seam());
    Some(container(line).id(ANSWER).into())
}

/// What is good to know about it, as headings with texts below each.
fn about<'a>(kit: &Kit, draft: &Draft) -> Element<'a, Message> {
    let parts = draft.about().iter().map(|(title, texts)| {
        let texts = texts
            .iter()
            .map(|text| prose(kit, *text, Type::Small, Ink::Soft).into());
        let texts = Column::with_children(texts).spacing(kit.px(6.0));
        why(kit, *title, texts)
    });
    Column::with_children(parts).into()
}
