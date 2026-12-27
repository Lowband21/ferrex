//! How the next draft is built: with how many titles, and by which model.
use super::super::journal::Journal;
use super::{Message, discovery_label, message, slot, step, turn};
use crate::{
    common::messages::DomainMessage, domains::ui::search_sessions::view::sheet,
    state::State,
};
use ferrex_core::api::types::semantic_discovery::{
    DiscoveryComparisonProfile, DiscoveryPipelineProfile,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, attention, ends, field, label, paint::Paint, prose,
    row::Ruled, ruled, space, surface, switch,
};
use iced::{
    Element, Length, Padding,
    widget::{Column, Row, column, container},
};

/// The options, closed or open. A draft that is there or on its way hides
/// them, because they apply to the next one.
pub fn controls(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    let journal = e.journal.as_ref()?;
    if e.pending().is_some()
        || e.preview.is_some()
        || journal.save.is_some()
        || journal.draft.is_some()
    {
        return None;
    }
    let kit = &Kit::new(scale);
    let open = e.build_options_open;
    let below: Option<Element<'_, DomainMessage>> = if open {
        Some(options(state, journal, kit))
    } else if e.unavailable() {
        let notice = if e.capabilities_loading {
            "Checking builder availability…"
        } else if e.capabilities_error.is_some() {
            "Couldn’t check builder availability"
        } else {
            "This server has no collection builder available"
        };
        let again = step(kit, "Check again", Message::RefreshModels, true)
            .bare()
            .busy(e.capabilities_loading);
        Some(attention(kit, notice, "").action(again).into())
    } else {
        None
    };
    let label = match (state.interface_mode.is_tenfoot(), open) {
        (true, true) => "Hide build options",
        (true, false) => "Build options",
        (false, _) => "Options",
    };
    let word = match (open, journal.requested_count.as_str()) {
        (true, _) | (_, "") => label.to_owned(),
        (_, "1") => format!("{label} · 1 title"),
        (_, count) => format!("{label} · {count} titles"),
    };
    let sign = if open {
        Icon::ChevronUp
    } else {
        Icon::ChevronDown
    };
    let toggle = step(kit, word, Message::BuildOptions, true).icon(sign);
    let options = column![toggle].push(below).spacing(kit.px(space::SMALL));
    Some(container(options).id("discovery-pipeline-controls").into())
}

/// What can be chosen, a line for each.
fn options<'a>(
    state: &'a State,
    journal: &'a Journal,
    kit: &Kit,
) -> Element<'a, DomainMessage> {
    let e = &state.domains.ui.state.exploration;
    let usable = !e.loading && !e.blocked;
    let count = field::number(kit, &journal.requested_count, "")
        .placeholder("12")
        .id("discovery-requested-count")
        .width(kit.px(96.0));
    let count = if usable {
        count.on_input(|count| message(Message::RequestedCount(count)))
    } else {
        count
    };
    let checks = journal.pipeline.classifier_enabled;
    let checks = switch(kit, checks, |on| message(Message::Classifier(on)))
        .id("pipeline-classifier:exploration:classifier")
        .disabled(!usable);
    let mut lines: Vec<Element<'a, DomainMessage>> = vec![
        line(kit, "Titles", count).first().into(),
        line(kit, "Check each title", checks).into(),
        line(kit, "Model", models(state, journal, kit)).into(),
    ];
    let more = |words: &'a str, ink| -> Element<'a, DomainMessage> {
        surface(Paint::none(), prose(kit, words, Type::Small, ink))
            .width(Length::Fill)
            .padding(kit.pad(space::SMALL, space::EDGE))
            .into()
    };
    if let Some(error) = &e.capabilities_error {
        lines.push(more(error, Ink::Attention));
    } else if e.primary_profile().is_none() {
        let words = "The builder is unavailable on this server. Refresh \
                     models to check again.";
        lines.push(more(words, Ink::Attention));
    }
    let words = "These settings apply to the next build.";
    lines.push(more(words, Ink::Dim));
    sheet(Column::with_children(lines))
}

/// A name, and what belongs to it at the right or, with little room, below.
fn line<'a>(
    kit: &Kit,
    name: &'static str,
    control: impl Into<Element<'a, DomainMessage>>,
) -> Ruled<'a, DomainMessage> {
    let line = ends(label(kit, name).fill(), control)
        .gap(kit.px(space::SMALL))
        .keep(kit.px(140.0))
        .wraps();
    ruled(kit, line).padding(kit.pad(space::SMALL, space::EDGE))
}

/// The model that builds, and another one that the picks can be compared
/// with.
fn models<'a>(
    state: &'a State,
    journal: &Journal,
    kit: &Kit,
) -> Element<'a, DomainMessage> {
    let e = &state.domains.ui.state.exploration;
    let primary = e.primary_profile();
    let usable = !e.loading && !e.blocked;
    let own = turn(
        kit,
        discovery_label(primary),
        primary == Some(journal.pipeline.selector_profile),
        Message::DiscoverPrimary,
        usable && primary.is_some(),
    );
    let configured = e.profiles.iter().find(|profile| profile.id == "luna");
    let hosted = DiscoveryComparisonProfile::Hosted;
    let compares =
        e.hosted_comparison_relevant() && e.comparison_available(hosted);
    let compare = compares.then(|| {
        let model = configured.map(|profile| profile.model.as_str());
        let model = model.unwrap_or("configured model");
        let word = format!("Compare · {model}");
        let ready = e.comparison_ready(hosted);
        step(kit, word, Message::CompareHosted, ready).into()
    });
    let refresh = step(kit, "Refresh models", Message::RefreshModels, usable)
        .bare()
        .icon(Icon::RefreshCw)
        .busy(e.capabilities_loading);
    // The one in the middle comes and goes, and its gap with it.
    let gap = Padding::ZERO.right(kit.px(space::SMALL));
    let choices = Row::new()
        .push(slot(Some(own.into()), gap))
        .push(slot(compare, gap))
        .push(refresh)
        .wrap()
        .vertical_spacing(kit.px(space::SMALL));
    let named = configured
        .filter(|_| primary == Some(DiscoveryPipelineProfile::Hosted))
        .map(|profile| {
            prose(kit, profile.model.as_str(), Type::Small, Ink::Dim)
        });
    Column::new()
        .push(choices)
        .push(named)
        .spacing(kit.px(space::TINY))
        .into()
}
