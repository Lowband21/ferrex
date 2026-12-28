//! How a request was understood, and the input for what should change about
//! its picks.
use super::super::presentation::{
    self,
    interpretation::{self as disclosure, Detail},
    why::DisplayBinding,
};
use super::{
    Message, REFINEMENT_INPUT, editor, helper, input, is_showing, message,
    progress, step,
};
use crate::domains::ui::views::components::metadata::{
    explanation, fact, facts,
};
use crate::{
    common::messages::DomainMessage, domains::ui::search_sessions::view::sheet,
    state::State,
};
use ferrex_core::{
    api::types::semantic_discovery::DiscoveryQueryPlan,
    query::discovery_logic::DiscoveryPlanExpression as Expression,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action,
    action::Action,
    ends, height, joined, label,
    paint::{Paint, Side},
    prose, space, surface, tone,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, column, container, responsive, row},
};
use std::borrow::Cow;

/// The plan of the draft that is shown, if this app can read it.
fn plan(state: &State) -> Option<&DiscoveryQueryPlan> {
    let e = &state.domains.ui.state.exploration;
    let proposal = e.displayed()?.record.proposal.as_ref()?;
    let plan = proposal.query_plan.as_ref()?;
    matches!(plan.version, 1..=4).then_some(plan)
}

/// How the request was understood, with a way to change it.
pub fn interpretation(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    let words = meaning(state, &Kit::new(scale), true)?;
    Some(sheet(words))
}

/// The same above the picks, and beside it the input for what should change.
/// Only the desktop has it. The television opens a form for that.
pub fn inline_review(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    if state.interface_mode.is_tenfoot() || !is_showing(state) {
        return None;
    }
    let e = &state.domains.ui.state.exploration;
    let saves = e.journal.as_ref()?.save.is_some();
    if saves || (plan(state).is_none() && !e.can_edit()) {
        return None;
    }
    let kit = Kit::new(scale);
    let review = responsive(move |room| {
        let parts = (meaning(state, &kit, false), change(state, &kit));
        let (meaning, change) = match parts {
            (Some(meaning), Some(change)) => (meaning, change),
            (one, other) => return Column::new().push(one).push(other).into(),
        };
        if room.width >= kit.px(1100.0) {
            joined([meaning, change]).line(tone::seam()).even().into()
        } else {
            let change = surface(Paint::none(), change)
                .width(Length::Fill)
                .padding([1.0, 0.0])
                .edge(Side::Top, tone::seam());
            column![meaning, change].into()
        }
    });
    let review = sheet(review.height(Length::Shrink));
    Some(container(review).id("discovery-inline-review").into())
}

/// Words with a margin, as wide as one can read them.
fn part<'a>(
    kit: &Kit,
    content: impl Into<Element<'a, DomainMessage>>,
) -> Element<'a, DomainMessage> {
    let content = container(content)
        .width(Length::Fill)
        .max_width(kit.px(900.0));
    surface(Paint::none(), content)
        .width(Length::Fill)
        .padding(kit.pad(14.0, space::EDGE))
        .into()
}

/// What the builder looked for. What it means in detail opens below it.
fn meaning<'a>(
    state: &'a State,
    kit: &Kit,
    editable: bool,
) -> Option<Element<'a, DomainMessage>> {
    let plan = plan(state)?;
    let e = &state.domains.ui.state.exploration;
    let shown = e.displayed()?;
    let proposal = shown.record.proposal.as_ref()?;
    let binding = disclosure::binding(state);
    // An older result cannot be told apart from others, so that nothing can
    // be opened. It shows all that there is to read.
    let is_open = |detail| {
        let details = &e.presentation.interpretation;
        binding
            .as_ref()
            .is_none_or(|one| details.is_open(one, detail))
    };
    let line = |words: Cow<'a, str>, size, ink| prose(kit, words, size, ink);
    let mut lines = Column::new().spacing(kit.px(space::SMALL));
    let summary = plan.assumptions.iter().find(|one| one.id == "summary");
    if let Some(summary) = summary {
        let words = summary.interpretation.as_str();
        lines = lines.push(explanation(kit, words));
    }
    if let Some(last) = shown.rule.steering.last() {
        let words = format!("Last change · {}", last.instruction);
        lines = lines.push(line(words.into(), Type::Body, Ink::Soft));
    }
    let filters = ferrex_player_search::types::describe_discovery_filters(
        &plan.hard_filters,
    );
    if !filters.is_empty() {
        let words = filters.join(" · ");
        lines = lines.push(line(words.into(), Type::Body, Ink::Live));
    }
    for conflict in &plan.conflicts {
        let words = conflict.as_str();
        lines = lines.push(line(words.into(), Type::Body, Ink::Attention));
    }

    let mut ways = Row::new()
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center);
    let (criteria, evaluation) =
        (is_open(Detail::Criteria), is_open(Detail::Evaluation));
    if let Some(binding) = &binding {
        ways = ways
            .push(disclose(kit, binding, Detail::Criteria, criteria))
            .push(disclose(kit, binding, Detail::Evaluation, evaluation));
    } else {
        let words = label(kit, "Working interpretation");
        ways = ways.push(words.size(Type::Small).ink(Ink::Dim));
    }
    if editable {
        let sends = Message::EditInterpretation;
        let edit = e.can_edit();
        ways = ways.push(helper(kit, Icon::Pencil, "Edit", sends, edit));
    }
    let partial = !proposal.coverage.complete
        || proposal
            .evaluation
            .as_ref()
            .is_some_and(|one| !one.complete);
    if binding.is_some() && partial {
        let words = label(kit, "Partial results").size(Type::Small);
        ways = ways.push(words.medium().ink(Ink::Attention));
    }
    lines = lines.push(ways.wrap());

    let mut told: Vec<(Cow<'a, str>, Ink)> = Vec::new();
    if criteria {
        if let Some(matched) = &plan.logic {
            let words = logic(&matched.expression, plan);
            told.push((format!("Match logic: {words}").into(), Ink::Text));
        }
        let questions = plan.semantic_criteria.iter();
        let questions = questions.map(|one| one.question.as_str());
        let others = plan.assumptions.iter().filter(|a| a.id != "summary");
        let others = others.map(|one| one.interpretation.as_str());
        for words in questions.chain(others) {
            told.push((words.into(), Ink::Soft));
        }
    }
    lines = lines.push(well(kit, told));
    let mut told: Vec<(Cow<'a, str>, Ink)> = Vec::new();
    if evaluation {
        let seen = &proposal.coverage;
        if binding.is_some() {
            let words = format!(
                "{} scanned · {} eligible · {} considered",
                seen.scanned_works, seen.eligible_works, seen.candidate_works,
            );
            told.push((words.into(), Ink::Soft));
        }
        if let Some(done) = &proposal.evaluation {
            let words = format!(
                "{} evaluated · {} classified · {} inspected for picks",
                done.evaluated_count,
                done.classified_count,
                done.inspected_count,
            );
            told.push((words.into(), Ink::Soft));
            if !done.complete {
                let why = done.partial_reason.as_deref();
                let why = why.unwrap_or("Evaluation is incomplete.");
                told.push((why.into(), Ink::Attention));
            }
        }
        if let Some(words) = progress::taken(state) {
            told.push((words.into(), Ink::Dim));
        }
    }
    lines = lines.push(well(kit, told));
    let words = container(lines).id("discovery-working-interpretation");
    Some(part(kit, words))
}

/// What was opened, cut into the sheet.
fn well<'a>(
    kit: &Kit,
    told: Vec<(Cow<'a, str>, Ink)>,
) -> Option<Element<'a, DomainMessage>> {
    if told.is_empty() {
        return None;
    }
    let mut lines = Column::new().spacing(kit.px(6.0));
    for (words, ink) in told {
        lines = lines.push(prose(kit, words, Type::Small, ink));
    }
    let well = surface(Paint::well(), lines)
        .width(Length::Fill)
        .padding(kit.px(space::GAP));
    Some(well.into())
}

/// Opens a part of the words, or closes it.
fn disclose<'a>(
    kit: &Kit,
    binding: &DisplayBinding,
    detail: Detail,
    open: bool,
) -> Action<'a, DomainMessage> {
    let word = match (detail, open) {
        (Detail::Criteria, false) => "Selection criteria",
        (Detail::Criteria, true) => "Hide criteria",
        (Detail::Evaluation, false) => "Evaluation details",
        (Detail::Evaluation, true) => "Hide evaluation details",
    };
    let id = match detail {
        Detail::Criteria => "exploration:interpretation-criteria",
        Detail::Evaluation => "exploration:interpretation-evaluation",
    };
    let sign = if open {
        Icon::ChevronUp
    } else {
        Icon::ChevronDown
    };
    let sends = presentation::Message::Interpretation {
        binding: binding.clone(),
        detail,
        open: !open,
    };
    action(kit, word)
        .bare()
        .icon(sign)
        .id(id)
        .on_press(message(Message::Presentation(sends)))
}

/// What should change about the picks, in a sentence, or the whole form when
/// it is about one title or about some of them.
fn change<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Element<'a, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    if !e.can_edit() {
        return None;
    }
    let current = e.current.as_ref()?;
    if current.rule.steering.len() >= 8 {
        let words = "Start a new draft to make more changes.";
        return Some(part(kit, prose(kit, words, Type::Body, Ink::Soft)));
    }
    let draft = e.journal.as_ref()?.draft.as_ref();
    if draft.is_some_and(|draft| !draft.is_follow_up()) {
        return editor::inline(state, kit).map(|form| part(kit, form));
    }
    let request_id = current.request_id;
    let words = draft.map_or("", |draft| draft.instruction.as_str());
    let ready = !words.trim().is_empty();
    let sends = ready.then(|| message(Message::SubmitRefinement));
    let field = input(
        state,
        kit,
        REFINEMENT_INPUT,
        words,
        "What should change?",
        move |instruction| {
            message(Message::FollowUp {
                request_id,
                instruction,
            })
        },
        sends.clone(),
    );
    let preview = action(kit, "Preview picks")
        .only_icon(Icon::ArrowRight)
        .explained("Preview picks · Enter")
        .id("exploration-preview")
        .on_press_maybe(sends);
    // The same change that stopped is tried again above.
    let preview = if ready && !e.failed_leads() {
        preview.lead()
    } else {
        preview
    };
    let clear = draft.map(|_| {
        step(kit, "Clear change", Message::CloseRefine, true)
            .only_icon(Icon::X)
            .quiet()
    });
    let tools = Row::new()
        .push(clear)
        .push(preview)
        .spacing(kit.px(space::TINY));
    let line = ends(field, tools)
        .gap(kit.px(space::SMALL))
        .keep(kit.px(120.0));
    // The input stays where it is when the first letter turns the hint into
    // what else can be done.
    let below: Element<'a, DomainMessage> = if draft.is_some() {
        let words =
            facts(kit, [fact(Icon::Lock, "Locked picks stay in the draft.")]);
        let some = Message::SelectionScope(true);
        let some = step(kit, "Select titles", some, true);
        row![words, some.bare()]
            .spacing(kit.px(space::SMALL))
            .align_y(Alignment::Center)
            .wrap()
            .into()
    } else {
        facts(
            kit,
            [fact(Icon::Lock, "Locked picks stay when you refine.")],
        )
    };
    let below = surface(Paint::none(), below)
        .width(Length::Fill)
        .at_least(kit.px(height::CONTROL))
        .align_y(Alignment::Center);
    let form = column![line, below].spacing(kit.px(space::TINY));
    Some(part(kit, form))
}

/// The conditions of a plan as one line of words.
fn logic(expression: &Expression, plan: &DiscoveryQueryPlan) -> String {
    match expression {
        Expression::All { expressions } | Expression::Any { expressions } => {
            let separator = if matches!(expression, Expression::All { .. }) {
                " AND "
            } else {
                " OR "
            };
            format!(
                "({})",
                expressions
                    .iter()
                    .map(|expression| logic(expression, plan))
                    .collect::<Vec<_>>()
                    .join(separator)
            )
        }
        Expression::Not { expression } => {
            format!("NOT ({})", logic(expression, plan))
        }
        Expression::Criterion { id } => plan
            .semantic_criteria
            .iter()
            .find(|criterion| &criterion.id == id)
            .map(|criterion| criterion.question.clone())
            .unwrap_or_else(|| "Title requirement".into()),
        Expression::Filter { id } => plan
            .logic
            .as_ref()
            .and_then(|logic| {
                logic
                    .clause_mappings
                    .iter()
                    .find(|mapping| mapping.filter_ids.contains(id))
            })
            .map(|mapping| format!("Catalog: {}", mapping.clause))
            .unwrap_or_else(|| "Catalog condition".into()),
    }
}
