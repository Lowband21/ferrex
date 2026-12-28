//! The bar below the picks: how many there are, and what happens to them.
use super::super::{included_ids, journal::SaveDraft};
use super::{Message, choice_title, hides_save, is_showing, step};
use crate::{common::messages::DomainMessage, state::State};
use ferrex_core::api::types::semantic_discovery::DiscoveryComparisonProfile;
use ferrex_model::MediaID;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type,
    action::Action,
    height, label,
    paint::{Paint, Side},
    scroll, setting, space, surface, tone,
};
use iced::{
    Alignment, Element, Length, Padding,
    widget::{Column, Row, column, container, row},
};

/// The bar, and above it the titles that were locked or removed. The form for
/// a collection has actions of its own, so that the bar only leads back to it
/// when it was pushed shut.
pub fn shelf(state: &State, scale: f32) -> Option<Element<'_, DomainMessage>> {
    let kit = &Kit::new(scale);
    let decides = decides(state, kit)?;
    let aside = decided(state, kit).map(|titles| {
        let titles = scroll(kit, titles)
            .id("exploration-context-scroll")
            .height(Length::Shrink);
        let titles = container(titles).max_height(kit.px(100.0));
        surface(Paint::fill(tone::panel()), titles)
            .width(Length::Fill)
            .padding(Padding::ZERO.top(1.0))
            .edge(Side::Top, tone::seam_strong())
    });
    Some(column![Column::new().push(aside), decides].into())
}

/// The same in a room that is too low for all of it. It scrolls as a whole,
/// so that the text keeps its size.
pub fn shelf_bounded(
    state: &State,
    scale: f32,
    height: f32,
) -> Option<Element<'_, DomainMessage>> {
    let kit = &Kit::new(scale);
    let decides = decides(state, kit)?;
    let content = column![Column::new().push(decided(state, kit)), decides];
    let content = scroll(kit, content)
        .id("exploration-context-scroll")
        .height(Length::Shrink);
    let content = surface(Paint::fill(tone::panel()), content)
        .width(Length::Fill)
        .padding(Padding::ZERO.top(1.0))
        .edge(Side::Top, tone::seam_strong());
    Some(container(content).max_height(height).into())
}

/// A change of the picks that is only shown yet, to be taken or left.
///
/// The desktop asks at the bottom of the page. The remote starts at the top,
/// so the television asks there.
pub(super) fn preview<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Element<'a, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    if e.preview.is_none() || e.pending().is_some() || !is_showing(state) {
        return None;
    }
    let leave = step(kit, "Cancel", Message::Cancel, true);
    let take = step(kit, "Apply", Message::Apply, true).lead();
    let words = "Apply these picks to update the draft.";
    let asks = setting::decision(kit, words, [leave, take]);
    Some(asks.summary("Updated picks").into())
}

/// How many picks there are, and what can be done with all of them.
fn decides<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Element<'a, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    let journal = e.journal.as_ref()?;
    if !is_showing(state) {
        return None;
    }
    if let Some(save) = &journal.save {
        return hides_save(state).then(|| waits(state, kit, save));
    }
    if e.preview.is_some() {
        let couch = state.interface_mode.is_tenfoot();
        return preview(state, kit).filter(|_| !couch);
    }
    let count = included_ids(e).count();
    let added = journal.additions.iter().filter(|id| !e.is_excluded(**id));
    let words = [
        (journal.keeps.len(), "locked"),
        (added.count(), "added"),
        (removed(state).len(), "removed"),
    ];
    let words = words.iter().filter(|(count, _)| *count > 0);
    let words: Vec<_> = words
        .map(|(count, word)| format!("{count} {word}"))
        .collect();

    let mut ways: Vec<Action<'a, DomainMessage>> = Vec::new();
    if e.profiles.iter().any(|profile| profile.id == "local") {
        let ready = e.comparison_ready(DiscoveryComparisonProfile::Local);
        ways.push(step(kit, "Compare Local", Message::CompareLocal, ready));
    }
    let edits = e.can_edit();
    if e.has_more_to_review() {
        ways.push(step(kit, "Review more titles", Message::Continue, edits));
    }
    let couch = state.interface_mode.is_tenfoot();
    let refine = if couch {
        step(kit, "Refine picks", Message::Refine(None), edits)
    } else {
        step(kit, "Refine", Message::Refine(None), edits)
            .icon(Icon::SlidersHorizontal)
            .explained("Refine the draft")
    };
    ways.push(refine);
    let saves = edits && count > 0;
    let save = if couch {
        step(kit, "Review & save", Message::ReviewSave, saves)
    } else {
        review(kit, saves)
    };
    // A change that is being written leads to its own preview, and one that
    // stopped to another try.
    let save = if journal.draft.is_none() && !e.failed_leads() {
        save.lead()
    } else {
        save
    };
    ways.push(save);
    let summary = if count == 0 {
        "No picks left".to_owned()
    } else {
        format!("{count} in draft")
    };
    let bar = setting::decision(kit, words.join(" · "), ways);
    Some(bar.summary(summary).into())
}

fn review<'a>(kit: &Kit, enabled: bool) -> Action<'a, DomainMessage> {
    step(kit, "Review", Message::ReviewSave, enabled)
        .icon(Icon::ChevronRight)
        .explained("Review titles before saving")
}

/// The way back to the form for a collection, which somebody pushed shut.
fn waits<'a>(
    state: &State,
    kit: &Kit,
    save: &SaveDraft,
) -> Element<'a, DomainMessage> {
    let count = included_ids(&state.domains.ui.state.exploration).count();
    let words = match save.reviewed.len() {
        0 => "None included in save".to_owned(),
        count => format!("{count} included in save"),
    };
    let back = review(kit, true).lead();
    let bar = setting::decision(kit, words, [back]);
    bar.summary(format!("{count} in draft")).into()
}

/// The titles that were removed and can come back.
fn removed(state: &State) -> Vec<MediaID> {
    let e = &state.domains.ui.state.exploration;
    let Some(journal) = &e.journal else {
        return Vec::new();
    };
    let picks = e
        .current
        .as_ref()
        .and_then(|op| op.record.proposal.as_ref());
    let excluded = journal.excluded.iter().copied();
    excluded
        .filter(|id| {
            let picked = picks.is_some_and(|picks| {
                picks.choices.iter().any(|choice| choice.media_id == *id)
            });
            picked || journal.additions.contains(id)
        })
        .collect()
}

/// What was decided about single titles, and the way to take it back.
fn decided<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Column<'a, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    let journal = e.journal.as_ref()?;
    if e.preview.is_some() || journal.save.is_some() {
        return None;
    }
    let removed = removed(state);
    if journal.keeps.is_empty() && removed.is_empty() {
        return None;
    }
    let edits = e.can_edit();
    let locked = journal.keeps.iter().map(|id| {
        let title = choice_title(state, *id);
        let name = format!("Unlock {title}");
        step(kit, title, Message::Keep(*id), edits)
            .icon(Icon::Lock)
            .named(name)
            .explained("Unlock")
            .id(format!("exploration-kept-summary:{id}"))
    });
    let removed = removed.into_iter().map(|id| {
        let title = choice_title(state, id);
        let name = format!("Restore {title}");
        step(kit, title, Message::Exclude(id), edits)
            .icon(Icon::Undo2)
            .named(name)
            .explained("Restore")
    });
    let lines = Column::new()
        .push(titles(kit, "Locked", locked.collect()))
        .push(titles(kit, "Removed", removed.collect()));
    Some(lines.width(Length::Fill).padding(kit.pad(4.0, space::EDGE)))
}

/// Titles that share a fate, each with a press that ends it.
fn titles<'a>(
    kit: &Kit,
    name: &'static str,
    titles: Vec<Action<'a, DomainMessage>>,
) -> Option<Element<'a, DomainMessage>> {
    if titles.is_empty() {
        return None;
    }
    let name = label(kit, name)
        .size(Type::Small)
        .ink(Ink::Dim)
        .width(kit.px(64.0));
    let name = container(name)
        .height(kit.px(height::CONTROL))
        .align_y(Alignment::Center);
    let mut line = Row::new();
    for title in titles {
        line = line.push(title.bare());
    }
    Some(row![name, line.wrap()].into())
}
