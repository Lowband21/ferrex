//! Settings as rows, each with its control and where its value comes from,
//! and what explains the chosen one.

use super::Parts;
use crate::window::Window;
use ferrex_console::{
    console::Console,
    desk::{Message, Subject},
    health::Need,
    page::Page,
    settings::{Mark, say, step},
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Seam, Source, Type, above, action, attention, bar, changes,
    choice, code, entry, field, footer, label,
    paint::{Mark as Line, Paint, Side},
    panel, prose, scroll, segments,
    setting::{origin, setting},
    space, statement, surface, switch, tone,
    workbench::{inspector_seam, list_seam},
};
use ferrex_settings::{
    Origin, Value,
    wire::{SectionView, SettingView, Shape},
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, column},
};

const SECTIONS: Seam = list_seam("settings.sections");
/// Beside every page that has settings.
pub(super) const EXPLAINED: Seam = inspector_seam("settings.explained");

/// Every setting there is, one section after the other.
pub(super) fn all<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let Some(view) = desk.console.settings.view() else {
        return Parts::waiting(desk, kit);
    };
    let open = desk.section.as_deref();
    let first = view.sections.first();
    let open = view.sections.iter().find(|one| Some(&*one.id) == open);
    let open = open.or(first);
    let entries = view.sections.iter().enumerate().map(|(i, section)| {
        let set = section.settings.iter();
        let set = set.filter(|one| one.origin == Origin::Set).count();
        let count = section.settings.len();
        let detail = match set {
            0 => format!("{count} settings"),
            set => format!("{count} settings, {set} set here"),
        };
        let row = entry(kit, section.title.as_str())
            .detail(detail, Ink::Dim)
            .selected(open.is_some_and(|open| open.id == section.id))
            .on_press(Message::Section(section.id.clone()));
        if i == 0 {
            row.first().into()
        } else {
            row.into()
        }
    });
    let list = column![
        bar(kit, "All settings"),
        scroll(kit, Column::with_children(entries)),
    ];
    let sections: Vec<_> = open.into_iter().collect();
    explained(desk, kit, &sections).list(SECTIONS, panel(list))
}

/// A page that consists of the settings it is about.
pub(super) fn page<'a>(
    desk: &'a Window,
    kit: &Kit,
    page: Page,
) -> Parts<'a, Message> {
    let Some(view) = desk.console.settings.view() else {
        return Parts::waiting(desk, kit);
    };
    let sections: Vec<_> = page
        .sections()
        .iter()
        .filter_map(|id| view.sections.iter().find(|one| one.id == *id))
        .collect();
    explained(desk, kit, &sections)
}

/// What needs somebody on the open page.
pub(super) fn needed<'a>(
    desk: &'a Window,
    kit: &Kit,
) -> impl Iterator<Item = Element<'a, Message>> {
    let kit = *kit;
    desk.needs_on(desk.page())
        .map(move |need| attended(desk, &kit, need))
}

/// Something that needs somebody, with what can be done about it.
pub(super) fn attended<'a>(
    desk: &'a Window,
    kit: &Kit,
    need: &'a Need,
) -> Element<'a, Message> {
    let said = need.said(desk.console.clock());
    let row = attention(kit, need.title.as_str(), said);
    match super::overview::remedy(desk, kit, need) {
        Some(remedy) => row.action(remedy).into(),
        None => row.into(),
    }
}

/// The rows of some sections, with the bar for what is not applied and the
/// explanation of the chosen setting.
fn explained<'a>(
    desk: &'a Window,
    kit: &Kit,
    sections: &[&'a SectionView],
) -> Parts<'a, Message> {
    let mut rows = Column::with_children(needed(desk, kit));
    for section in sections {
        let head = statement(kit, section.title.as_str());
        rows = rows
            .push(head.note(section.help.as_str(), Ink::Dim))
            .extend(self::rows(desk, kit, section));
    }
    let list = panel(scroll(kit, rows));
    Parts::new(above(list, bar_of(desk, kit)))
        .inspector(EXPLAINED, details(desk, kit, sections))
}

/// Explains the setting that was chosen, if it is in one of these sections.
pub(super) fn details<'a>(
    desk: &'a Window,
    kit: &Kit,
    sections: &[&'a SectionView],
) -> Option<Element<'a, Message>> {
    let Some(Subject::Setting(key)) = &desk.subject else {
        return None;
    };
    let mut shown = sections.iter().flat_map(|section| &section.settings);
    let one = shown.find(|one| one.key == *key)?;
    Some(explanation(desk, kit, one))
}

/// The bar that holds changes back until somebody applies them.
pub(super) fn bar_of<'a>(
    desk: &'a Window,
    kit: &Kit,
) -> Option<Element<'a, Message>> {
    let bar = desk.console.settings.bar()?;
    let busy = desk.console.settings.is_sending();
    let apply = bar.ready.then_some(Message::Apply);
    let bar = changes(kit, bar.title, bar.effect, Message::Discard, apply);
    Some(bar.busy(busy).into())
}

pub(super) fn rows<'a>(
    desk: &'a Window,
    kit: &Kit,
    section: &'a SectionView,
) -> impl Iterator<Item = Element<'a, Message>> {
    let kit = *kit;
    section.settings.iter().map(move |one| row(desk, &kit, one))
}

/// One setting with its control.
pub(super) fn row<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a SettingView,
) -> Element<'a, Message> {
    let console = &desk.console;
    let subject = Subject::Setting(one.key.clone());
    setting(kit, one.title.as_str(), control(desk, kit, one))
        .help(one.help.as_str())
        .source(source(console, one))
        .selected(desk.is_subject(&subject))
        .on_press(Message::Look(subject))
        .id(format!("setting:{}", one.key))
        .into()
}

fn source<'a>(console: &'a Console, one: &SettingView) -> Source<'a> {
    let settings = &console.settings;
    let by = settings.view().and_then(|view| view.declared_by.as_deref());
    match settings.mark(&one.key) {
        Mark::Default => Source::Default,
        Mark::Declared => Source::Declared(by.unwrap_or("the system").into()),
        Mark::Set => Source::Here,
        Mark::Locked => Source::Locked(settings.source(&one.key).into()),
        Mark::Draft => Source::Pending,
    }
}

fn control<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a SettingView,
) -> Element<'a, Message> {
    let settings = &desk.console.settings;
    let locked = !settings.may_change(one);
    let key = || one.key.clone();
    let text = settings.text(&one.key);
    let choose = {
        let key = key();
        move |value: Value| Message::Choose(key.clone(), value)
    };
    let typed = {
        let key = key();
        move |text| Message::Type(key.clone(), text)
    };
    let step = {
        let key = key();
        move |steps| Message::Step(key.clone(), steps)
    };
    let field = match &one.shape {
        Shape::Switch => {
            let on = settings.value(&one.key) == Some(Value::Switch(true));
            let turn = move |on| choose(Value::Switch(on));
            return switch(kit, on, turn).disabled(locked).into();
        }
        Shape::Choice { of } => {
            let now = settings.value(&one.key);
            let now = match &now {
                Some(Value::Text(text)) => text.clone(),
                _ => String::new(),
            };
            let entries = of
                .iter()
                .map(|entry| (entry.value.clone(), entry.title.as_str()));
            let choose = move |value: String| choose(Value::Text(value));
            // A few short words fit beside each other. A long list opens.
            let letters: usize = of.iter().map(|one| one.title.len()).sum();
            return if of.len() <= 4 && letters <= 34 {
                segments(kit, entries, &now, choose).disabled(locked).into()
            } else {
                let entries: Vec<_> = entries.collect();
                choice(kit, entries, Some(&now), choose)
                    .disabled(locked)
                    .into()
            };
        }
        Shape::Unknown => {
            let value = one.value.as_ref();
            let value = value.map(|value| say(&one.shape, value));
            return label(kit, value.unwrap_or_default()).fill().into();
        }
        Shape::Number { automatic, .. } => {
            let unit = settings.unit(&one.key).unwrap_or_default();
            let field = field::number(kit, text, unit).on_step(step);
            if *automatic {
                field.placeholder("Automatic")
            } else {
                field
            }
        }
        Shape::Time { .. } | Shape::Size { .. } => {
            let unit = settings.unit(&one.key).unwrap_or_default();
            field::number(kit, text, unit).on_step(step)
        }
        Shape::Secret { .. } => {
            let known = one.secret.as_ref();
            let set = known.is_some_and(|secret| secret.present);
            let shown = desk.revealed.as_deref() == Some(&*one.key);
            let reveal = Message::Reveal(one.key.clone());
            field::secret(kit, text, shown, reveal).placeholder(if set {
                "Set. Type to replace it"
            } else {
                "Not set"
            })
        }
        _ => {
            let unfilled = settings.unfilled(&one.key);
            field::text(kit, text).placeholder(unfilled)
        }
    };
    field
        .on_input(typed)
        .on_submit(Message::Apply)
        .locked(locked)
        .problem(settings.wrong(&one.key))
        .id(format!("field:{}", one.key))
        .into()
}

/// Everything about one setting: what it does, every value that could count,
/// how to keep it elsewhere, and who changed it.
fn explanation<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a SettingView,
) -> Element<'a, Message> {
    let settings = &desk.console.settings;
    let inside = |content: Element<'a, Message>| {
        surface(Paint::none(), content)
            .padding(kit.pad(14.0, space::EDGE))
            .width(Length::Fill)
            .edge(Side::Bottom, tone::seam())
    };
    let mut words = Column::new()
        .push(prose(kit, one.help.as_str(), Type::Small, Ink::Soft))
        .spacing(kit.px(space::SMALL));
    let ink = match settings.is_waiting(one) {
        true => Ink::Attention,
        false => Ink::Dim,
    };
    words = words.push(prose(kit, settings.when(one), Type::Small, ink));
    if settings.changed_elsewhere(&one.key) {
        let words_ = "Somebody else changed it in the meantime.";
        words = words.push(prose(kit, words_, Type::Small, Ink::Attention));
    }
    let layers = settings.layers(&one.key);
    let layers = layers.into_iter().map(|layer| {
        let source = match layer.mark {
            Mark::Default => Source::Default,
            Mark::Set => Source::Here,
            Mark::Declared => Source::Declared("".into()),
            Mark::Locked => Source::Locked("".into()),
            Mark::Draft => Source::Pending,
        };
        let kit = kit.lit(layer.counts);
        let value = label(&kit, layer.value).size(Type::Small).right();
        let value = if layer.counts {
            value.strong()
        } else {
            value.ink(Ink::Dim)
        };
        let line = Row::new()
            .push(
                surface(Paint::none(), origin(&kit, &source, layer.name))
                    .width(Length::Fill),
            )
            .push(value)
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center);
        let paint = if layer.counts {
            let line = Line::new(Side::Left, kit.px(3.0), kit.mark());
            Paint::fill(tone::selected()).mark(Some(line))
        } else {
            Paint::none().edge(Side::Bottom, tone::seam())
        };
        surface(paint, line)
            .padding(kit.pad(0.0, space::EDGE))
            .width(Length::Fill)
            .height(kit.px(42.0))
            .align_y(Alignment::Center)
            .into()
    });
    let layers = Column::with_children(layers);

    let elsewhere = settings.elsewhere(&one.key).map(|(title, text)| {
        inside(code(kit, title, text.clone(), Message::Copy(text)))
    });
    let head = bar(kit, one.title.as_str());
    let content = Column::new()
        .push(inside(words.into()))
        .push(layers)
        .push(elsewhere)
        .push(inside(earlier(desk, kit, one)));
    let back = settings.way_back(&one.key);
    let back = back.map(|word| {
        let back = action(kit, word)
            .icon(Icon::CornerDownLeft)
            .on_press(Message::Unset(one.key.clone()));
        footer(kit, [back])
    });
    let all = Column::new()
        .push(head)
        .push(scroll(kit, content))
        .push(back);
    surface(Paint::fill(tone::raised()), all).fill().into()
}

/// Who changed it before, with a way back.
fn earlier<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a SettingView,
) -> Element<'a, Message> {
    let title = label(kit, "Earlier changes").size(Type::Small).strong();
    let known = desk.console.history.as_ref();
    let known = known.filter(|(key, _)| *key == one.key);
    let Some((_, entries)) = known else {
        let words = label(kit, "Asking the server");
        return column![title, words.size(Type::Small).ink(Ink::Dim)].into();
    };
    if entries.is_empty() {
        let words = label(kit, "Nobody changed it yet");
        return column![title, words.size(Type::Small).ink(Ink::Dim)].into();
    }
    let clock = desk.console.clock();
    let lines = entries.iter().take(5).enumerate().map(|(i, entry)| {
        let words = step(one, entry, clock);
        let words = label(kit, words).size(Type::Small).ink(Ink::Soft).fill();
        // Only the latest change can be taken back without surprises.
        let undo = (i == 0 && entry.steps.iter().all(|step| !step.secret))
            .then(|| action(kit, "Undo").quiet());
        let undo =
            undo.and_then(|undo| desk.offer(undo, Message::Undo(entry.id)));
        Row::new()
            .push(words)
            .push(undo)
            .spacing(kit.px(space::SMALL))
            .align_y(Alignment::Center)
            .into()
    });
    Column::new()
        .push(title)
        .extend(lines)
        .spacing(kit.px(space::TINY))
        .into()
}
