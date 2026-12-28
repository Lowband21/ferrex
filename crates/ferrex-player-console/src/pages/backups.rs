//! Backups: whether they are made, what is in them, and the way back.

use super::{Parts, offered, settings};
use crate::window::Window;
use ferrex_console::{
    backup::{BACKUP, Backup, NOTHING, PRIVATE},
    capital,
    desk::{Download, Message, Subject},
    question::Question,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Seam, Type, above, action, actions, attention, bar, entry,
    footer, instrument::meter, label, paint::Paint, panel, prose, scroll,
    space, statement, surface, tone, workbench::inspector_seam,
};
use iced::{
    Element, Length,
    widget::{Column, column},
};

const DETAILS: Seam = inspector_seam("backups.details");

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let Some(known) = &desk.console.backups else {
        return Parts::waiting(desk, kit);
    };
    let clock = desk.console.clock();
    let busy = known.busy.is_some() || desk.console.is_busy("backup");
    let make = action(kit, "Back up now").lead().busy(busy);
    let bring = action(kit, "Bring one in").busy(desk.is_bringing);
    let both = offered([
        desk.offer(bring, Message::BringBackup),
        desk.offer(make, Message::BackUp),
    ]);
    let head = statement(kit, known.summary(clock))
        .trail(both.map(|both| actions(kit, both)));
    let head = match known.next(clock) {
        Some(next) => head.note(next, Ink::Soft),
        None => head,
    };

    let missed = desk.missed_backups().map(|need| {
        let keep = action(kit, "Keep what is there now")
            .busy(desk.console.is_busy("go on"));
        attention(kit, need.title.as_str(), need.said(clock))
            .action(desk.offer(keep, Message::GoOn))
    });
    let trouble = known.trouble(clock);
    let trouble = trouble.map(|(title, why)| attention(kit, title, why));
    let mut all = Column::new().push(head).push(missed).push(trouble);
    if let Some(busy) = &known.busy {
        let words = column![
            label(kit, "Making a backup. The server goes on as usual.")
                .size(Type::Small)
                .ink(Ink::Soft),
            meter(kit, busy.done),
        ]
        .spacing(kit.px(space::SMALL));
        let words = surface(Paint::none(), words)
            .measured(kit)
            .padding(kit.pad(space::GAP, space::EDGE))
            .width(Length::Fill);
        all = all.push(words);
    }
    let rows = known.list.iter().map(|one| {
        let detail = match &one.problem {
            Some(problem) => (problem.clone(), Ink::Attention),
            None => (one.detail(), Ink::Dim),
        };
        let subject = Subject::Backup(one.name.clone());
        entry(kit, capital(&clock.say(&one.made_at)))
            .icon(Icon::Archive)
            .detail(detail.0, detail.1)
            .aside(one.size(), one.version.as_str())
            .selected(desk.is_subject(&subject))
            .on_press(Message::Look(subject))
            .into()
    });
    all = all.extend(rows);
    let view = desk.console.settings.view();
    let section = view.and_then(|view| {
        view.sections.iter().find(|section| section.id == "backup")
    });
    if let Some(section) = section {
        let place = format!("They are in {}.", known.folder);
        all = all
            .push(statement(kit, "When and where").note(place, Ink::Dim))
            .extend(settings::rows(desk, kit, section));
    }
    let nothing = Question::StartFromNothing;
    let busy = desk.console.is_busy(&nothing.about());
    let button = action(kit, "Start from nothing").danger().busy(busy);
    if let Some(button) = desk.offer(button, Message::Ask(nothing)) {
        let last = statement(kit, "Begin again").note(NOTHING, Ink::Dim);
        all = all.push(last.trail(button));
    }
    let list = above(panel(scroll(kit, all)), settings::bar_of(desk, kit));
    let section: Vec<_> = section.into_iter().collect();
    if let Some(details) = settings::details(desk, kit, &section) {
        return Parts::new(list).inspector(settings::EXPLAINED, Some(details));
    }
    let chosen = known
        .list
        .iter()
        .find(|one| desk.is_subject(&Subject::Backup(one.name.clone())));
    Parts::new(list)
        .inspector(DETAILS, chosen.map(|one| details(desk, kit, one)))
}

fn details<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Backup,
) -> Element<'a, Message> {
    let made = desk.console.clock().say(&one.made_at);
    let words =
        Column::new()
            .push(super::known(kit, one.facts(desk.console.clock())))
            .push(one.problem.as_deref().map(|problem| {
                prose(kit, problem, Type::Small, Ink::Attention)
            }))
            .push(prose(kit, PRIVATE, Type::Small, Ink::Dim))
            .spacing(kit.px(space::EDGE));
    let words = surface(Paint::none(), words)
        .padding(kit.px(space::EDGE))
        .width(Length::Fill);
    let restore = Question::Restore {
        name: one.name.clone(),
        made: made.clone(),
    };
    let remove = Question::RemoveBackup {
        name: one.name.clone(),
        made,
    };
    let take = Download {
        path: BACKUP.replace("{name}", &one.name),
        name: one.name.clone(),
    };
    let back = action(kit, "Restore")
        .busy(desk.console.is_busy(&restore.about()))
        .disabled(one.problem.is_some());
    let actions = offered([
        desk.offer(action(kit, "Delete").danger(), Message::Ask(remove)),
        desk.offer(action(kit, "Download"), Message::Save(take)),
        desk.offer(back, Message::Ask(restore)),
    ]);
    let all = Column::new()
        .push(bar(kit, "Backup"))
        .push(scroll(kit, words))
        .push(actions.map(|all| footer(kit, all)));
    surface(Paint::fill(tone::raised()), all).fill().into()
}
