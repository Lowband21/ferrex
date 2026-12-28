//! What people changed on the server.

use super::{Parts, known};
use crate::window::Window;
use ferrex_api_types::api::types::server_changes::ServerChange;
use ferrex_console::{
    capital,
    changes::{Area, Difference, differences, facts, who},
    desk::{Message, Subject, Tab},
    people::PEOPLE,
};
use ferrex_player_kit::{
    Elide, Icon, Ink, Kit, Seam, Type, action, bar, choice, empty, failed,
    footer, icon, label, loading,
    paint::{Paint, Side},
    prose, scroll, space, surface,
    table::{column as wide, table},
    tone,
    workbench::inspector_seam,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, column},
};

const DETAILS: Seam = inspector_seam("changes.details");

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let record = &desk.console.changes;
    // Not everybody who reads the record may see who has an account.
    let person = desk.console.access.reads(PEOPLE).then(|| {
        let accounts = desk.console.people.iter().flat_map(|all| &all.accounts);
        let accounts =
            accounts.map(|one| (Some(one.username.clone()), one.name.as_str()));
        let people: Vec<_> = std::iter::once((None, "Everybody"))
            .chain(accounts)
            .collect();
        let person = record.person().map(str::to_owned);
        choice(kit, people, Some(&person), Message::ChangesOf)
            .width(kit.px(190.0))
    });
    let areas = Area::ALL.map(|area| (area, area.title()));
    let filters = Row::new()
        .push(person)
        .push(
            choice(kit, areas, Some(&record.area()), Message::ChangesOn)
                .width(kit.px(190.0)),
        )
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    let filters = surface(Paint::none(), filters)
        .measured(kit)
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Bottom, tone::seam());
    let older = record.has_more().then(|| {
        let older = action(kit, "Show older ones")
            .busy(record.is_waiting())
            .on_press(Message::OlderChanges);
        footer(kit, [older])
    });
    let main = Column::new()
        .push(filters)
        .push(list(desk, kit))
        .push(older);
    let chosen = record
        .changes()
        .iter()
        .find(|one| desk.is_subject(&Subject::Change(one.id)));
    Parts::new(main)
        .inspector(DETAILS, chosen.map(|one| explained(desk, kit, one)))
}

fn list<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let record = &desk.console.changes;
    let all = record.changes();
    if all.is_empty() {
        if record.is_waiting() {
            return loading(kit, "Looking through the record", "").into();
        }
        if let Some(why) = record.trouble() {
            let title = "The record cannot be shown";
            let again = action(kit, "Try again");
            return failed(kit, title, format!("{why}."))
                .action(again.on_press(Message::Tab(Tab::Changes)))
                .into();
        }
        let words = "What administrators change from now on appears here.";
        return empty(kit, Icon::History, "Nothing fits", words).into();
    }
    let clock = *desk.console.clock();
    let columns = [
        wide("what", "What", 240.0).grows(4),
        wide("who", "Who", 110.0).grows(1),
        wide("device", "On", 120.0).grows(1).leaves(1),
        wide("at", "When", 130.0).right(),
    ];
    let cells = move |at: usize, kit: &Kit| {
        let one = &all[at];
        let small = |text: String, ink| {
            label(kit, text).size(Type::Small).ink(ink).fill()
        };
        let when = clock.say(&one.changed_at.to_rfc3339());
        let device = one.device.clone().unwrap_or_default();
        vec![
            small(one.summary.clone(), Ink::Text).into(),
            small(who(one).to_owned(), Ink::Soft).into(),
            small(device, Ink::Dim).into(),
            small(capital(&when), Ink::Dim).right().into(),
        ]
    };
    let chosen = all
        .iter()
        .position(|one| desk.is_subject(&Subject::Change(one.id)));
    table(kit, "changes:all", columns, all.len(), cells)
        .measured()
        .row_height(36.0)
        .selected(chosen)
        .on_select(|at| Message::Look(Subject::Change(all[at].id)))
        .into()
}

fn explained<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a ServerChange,
) -> Element<'a, Message> {
    let head = Column::new()
        .push(prose(kit, one.summary.as_str(), Type::Heading, Ink::Text))
        .push(known(kit, facts(one, desk.console.clock())))
        .push(one.withheld.then(|| {
            let words = "The rest names a library that your account may not \
                         see.";
            prose(kit, words, Type::Small, Ink::Dim)
        }))
        .spacing(kit.px(space::EDGE));
    let head = surface(Paint::none(), head)
        .padding(kit.px(space::EDGE))
        .width(Length::Fill);
    let values = differences(one);
    let content = Column::new()
        .push(head)
        .extend(values.into_iter().map(|value| difference(kit, value)));
    let all = column![bar(kit, "Change"), scroll(kit, content)];
    surface(Paint::fill(tone::raised()), all).fill().into()
}

/// A value before and after, one above the other.
fn difference<'a>(kit: &Kit, value: Difference) -> Element<'a, Message> {
    let line = |sign, text: String, ink| {
        Row::new()
            .push(icon(kit, sign).size(14.0).ink(Ink::Dim))
            .push(
                label(kit, text)
                    .size(Type::Small)
                    .ink(ink)
                    .elide(Elide::Middle)
                    .fill(),
            )
            .spacing(kit.px(space::SMALL))
            .align_y(Alignment::Center)
    };
    let words = Column::new()
        .push(label(kit, value.name).size(Type::Small).strong())
        .push(value.before.map(|was| line(Icon::Minus, was, Ink::Dim)))
        .push(value.after.map(|is| line(Icon::Plus, is, Ink::Text)))
        .spacing(kit.px(space::TINY));
    surface(Paint::none(), words)
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Top, tone::seam())
        .into()
}
