//! Backups: whether they are made, what is in them, and the way back.

use super::{Parts, settings};
use crate::{
    bench::Bench,
    charts::meter,
    controls::{action, attention, bar, entry, facts, footer, statement},
    seam::{Seam, details as details_seam},
};
use dioxus::prelude::*;
use ferrex_console::{
    backup::{BACKUP, Backup, NOTHING, PRIVATE},
    capital,
    desk::{Download, Message, Subject},
    question::Question,
};

const DETAILS: Seam = details_seam("backups.details");

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let Some(known) = &desk.console.backups else {
        return Parts::waiting();
    };
    let clock = desk.console.clock();
    let busy = known.busy.is_some() || desk.console.is_busy("backup");
    let make = action("Back up now").lead().busy(busy);
    let make = make.on_press(Message::BackUp).view(bench);
    let bring = action("Bring one in").busy(desk.is_bringing);
    let bring = bring.on_press(Message::BringBackup).view(bench);
    let both = rsx! { div { class: "group", {bring} {make} } };
    let nothing = Question::StartFromNothing;
    let is_busy = desk.console.is_busy(&nothing.about());
    let nothing = Message::Ask(nothing);
    let begins = desk.may(&nothing);
    let begin = action("Start from nothing").danger().busy(is_busy);
    let begin = begin.on_press(nothing).view(bench);
    let next = known.next(clock);
    let missed = desk.missed_backups().map(|need| {
        let keep = action("Keep what is there now");
        let keep = keep.busy(desk.console.is_busy("go on"));
        let keep = keep.on_press(Message::GoOn).view(bench);
        attention(&need.title, &need.said(clock), Some(keep))
    });
    let trouble = known.trouble(clock);
    let rows = known.list.iter().map(|one| row(bench, one));
    let view = desk.console.settings.view();
    let section = view.and_then(|view| {
        view.sections.iter().find(|section| section.id == "backup")
    });
    let place = format!("They are in {}.", known.folder);
    let main = rsx! {
        div { class: "scroll",
            {statement(&known.summary(clock), next.as_deref(), Some(both))}
            {missed}
            if let Some((title, why)) = trouble {
                {attention(&title, why, None)}
            }
            if let Some(busy) = &known.busy {
                div { class: "making",
                    p { "Making a backup. The server goes on as usual." }
                    {meter(busy.done)}
                }
            }
            {rows}
            if let Some(section) = section {
                {statement("When and where", Some(&place), None)}
                {settings::rows(bench, section)}
            }
            if begins {
                {statement("Begin again", Some(NOTHING), Some(begin))}
            }
        }
        {settings::changes(bench)}
    };
    let section: Vec<_> = section.into_iter().collect();
    if let Some(details) = settings::details(bench, &section) {
        return Parts::new(main).details(settings::EXPLAINED, Some(details));
    }
    let chosen = known
        .list
        .iter()
        .find(|one| desk.is_subject(&Subject::Backup(one.name.clone())));
    Parts::new(main).details(DETAILS, chosen.map(|one| details(bench, one)))
}

fn row(bench: Bench, one: &Backup) -> Element {
    let desk = bench.desk.read();
    let (words, ink) = match &one.problem {
        Some(problem) => (problem.clone(), "warn"),
        None => (one.detail(), "dim"),
    };
    let subject = Subject::Backup(one.name.clone());
    entry(capital(&desk.console.clock().say(&one.made_at)))
        .sign("archive")
        .detail(words, ink)
        .aside(one.size(), one.version.as_str())
        .selected(desk.is_subject(&subject))
        .on_press(Message::Look(subject))
        .view(bench)
}

fn details(bench: Bench, one: &Backup) -> Element {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let (name, made) = (one.name.clone(), clock.say(&one.made_at));
    let restore = Question::Restore {
        name: name.clone(),
        made: made.clone(),
    };
    let remove = Question::RemoveBackup {
        name: name.clone(),
        made,
    };
    let busy = desk.console.is_busy(&restore.about());
    let broken = one.problem.is_some();
    let actions = [
        action("Delete").danger().on_press(Message::Ask(remove)),
        action("Download").on_press(Message::Save(Download {
            path: BACKUP.replace("{name}", &name),
            name,
        })),
        action("Restore")
            .busy(busy)
            .off(broken)
            .on_press(Message::Ask(restore)),
    ];
    rsx! {
        {bar("Backup", "", vec![])}
        div { class: "scroll",
            {facts(one.facts(clock))}
            if let Some(problem) = &one.problem {
                p { class: "help warn", "{problem}" }
            }
            p { class: "help dim", "{PRIVATE}" }
        }
        {footer(bench, actions)}
    }
}
