//! What has to be said about a draft before its picks: how far the builder
//! is, what stopped it and how it goes on, and what was saved.
use super::{
    Command, FAILED_INPUT, Message, discovery_label, input, is_showing,
    message, progress, said, shelf, slot, step,
};
use crate::{
    common::messages::DomainMessage, domains::ui::shell_ui::UiShellMessage,
    state::State,
};
use ferrex_core::api::types::semantic_discovery::{
    DiscoveryFailure, DiscoveryFailureStage, DiscoveryPipelineProfile,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action,
    action::Action,
    attention, done, icon, label,
    paint::{Mark, Paint, Side},
    prose, space, surface, tone,
};
use iced::{
    Element, Length, Padding,
    widget::{Column, Row, column, container, row},
};
use serde::Serialize;
use std::fmt::Display;

/// Everything that has to be said. Nothing when all is well.
pub fn status(state: &State, scale: f32) -> Option<Element<'_, DomainMessage>> {
    let kit = &Kit::new(scale);
    let e = &state.domains.ui.state.exploration;
    // A draft that could not be opened says nothing else about itself.
    let opened = e.quarantined.is_none() && !e.blocked;
    let rests = opened && e.pending().is_none();
    // The desktop asks in the bar below the picks.
    let asks = opened && state.interface_mode.is_tenfoot();
    let next = || stopped(state, kit).or_else(|| left(state, kit));
    let parts = [
        problem(state, kit),
        rests.then(next).flatten(),
        asks.then(|| shelf::preview(state, kit)).flatten(),
        opened.then(|| progress::view(state, kit)).flatten(),
        saved(state, kit),
    ];
    if parts.iter().all(Option::is_none) {
        return None;
    }
    let gap = kit.px(space::GAP);
    let mut lines = Column::new();
    let mut first = true;
    for part in parts {
        let above = if first { 0.0 } else { gap };
        first &= part.is_none();
        lines = lines.push(slot(part, Padding::ZERO.top(above)));
    }
    Some(lines.into())
}

/// What did not work, and what can be done about it.
fn problem<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Element<'a, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    if e.quarantined.is_some() || e.blocked {
        let error = e.error.as_deref();
        let (title, detail) = said(error.unwrap_or("This draft did not open"));
        let again = if e.quarantined.is_some() {
            ("Check saved request status", Message::CheckStatus)
        } else {
            ("Try restoring again", Message::RetryRestore)
        };
        let again = step(kit, again.0, again.1, true).bare().busy(e.loading);
        return Some(attention(kit, title, detail).action(again).into());
    }
    let Some(pending) = e.pending().filter(|_| !e.busy) else {
        let (title, detail) = said(e.error.as_deref()?);
        return Some(attention(kit, title, detail).into());
    };
    // Nobody knows what became of the request. The error says that its
    // status can be checked, so that comes first.
    let detail = e.error.as_deref().unwrap_or_default();
    let way = |word: &'static str, sends| step(kit, word, sends, true).bare();
    let check = way("Check status", Message::CheckStatus);
    let again = way("Retry request", Message::Retry);
    let stop = way("Cancel", Message::Cancel);
    let row = attention(kit, "Request needs attention", detail)
        .action(check)
        .action((!pending.cancel_requested).then_some(again))
        .action(progress::can_stop(pending).then_some(stop));
    Some(row.into())
}

/// A build that ended without a draft: why, and the ways to go on.
fn stopped<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Element<'a, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    let failed = e.failed_attempt()?;
    let operation = e.failed_operation.as_ref();
    let failure = operation.and_then(|op| op.record.failure.as_ref());
    let request = match &failed.command {
        Command::Discover(request) => Some(request),
        _ => None,
    };
    let title = if request.is_some() {
        "Build stopped"
    } else {
        "Update stopped"
    };
    let title = label(kit, title).size(Type::Heading).strong().fill();
    let reason = failure
        .map_or("The server did not provide a detailed reason.", |failure| {
            failure.message.as_str()
        });
    let reason = prose(kit, reason, Type::Body, Ink::Text);
    let reason = container(reason).id("exploration-failure-reason");
    let small = |words: String| prose(kit, words, Type::Small, Ink::Soft);
    let safe = e.current.is_some().then(|| {
        small("Your previous results and decisions are still available.".into())
    });
    let asked =
        request.map(|request| small(format!("Request: {}", request.prompt)));
    let words = column![title, reason]
        .push(safe)
        .push(asked)
        .spacing(kit.px(6.0));
    let details = operation.filter(|_| e.failure_details_open);
    let details = details.map(|operation| {
        let cause = failure.map(|failure| {
            container(small(diagnosis(failure)))
                .id("exploration-failure-diagnostic")
        });
        let run = small(format!("Run: {}", operation.record.run_id));
        let lines = Column::new().push(cause).push(run);
        surface(Paint::well(), lines.spacing(kit.px(6.0)))
            .width(Length::Fill)
            .padding(kit.px(space::GAP))
            .outline(tone::warm_seam())
    });
    let body = column![words, ways(state, kit)]
        .push(editor(state, kit))
        .push(details)
        .width(Length::Fill)
        .spacing(kit.px(space::GAP));
    let sign = icon(kit, Icon::TriangleAlert).ink(Ink::Attention);
    // In the middle of the title.
    let sign = container(sign).padding(Padding::ZERO.top(kit.px(3.0)));
    let line = row![sign, body].spacing(kit.px(14.0));
    let mark = Mark::new(Side::Left, kit.px(3.0), kit.ink(Ink::Attention));
    let paint = Paint::fill(tone::warm()).mark(Some(mark));
    let card = surface(paint, line)
        .width(Length::Fill)
        .padding(Padding {
            top: kit.px(14.0),
            right: kit.px(space::EDGE),
            bottom: kit.px(16.0),
            left: kit.px(22.0),
        })
        .edge(Side::Top, tone::warm_seam())
        .edge(Side::Right, tone::warm_seam())
        .edge(Side::Bottom, tone::warm_seam());
    Some(card.into())
}

/// The ways to go on after a build that stopped. The first one leads, until
/// the request is being edited or a form does. They stay while its status is
/// being read, so that the keyboard does not lose its place.
fn ways<'a>(state: &'a State, kit: &Kit) -> Element<'a, DomainMessage> {
    let e = &state.domains.ui.state.exploration;
    let failed = e.failed_attempt();
    let ready = e.failed_actions_ready();
    let editing = failed.is_some_and(|failed| failed.edited_prompt.is_some());
    let own = |word: &'static str, id: &'static str, sends, usable: bool| {
        action(kit, word)
            .id(id)
            .on_press_maybe(usable.then(|| message(sends)))
    };
    let mut ways: Vec<Action<'a, DomainMessage>> = Vec::new();
    if e.failed_offers_retry() {
        let id = "exploration-retry-failed";
        ways.push(own("Try again", id, Message::RetryFailed, ready));
    }
    if e.failed_offers_primary_retry() {
        let word = match e.failed_primary_profile() {
            Some(DiscoveryPipelineProfile::Hosted) => {
                "Try with configured model"
            }
            Some(DiscoveryPipelineProfile::Super) => "Try with Super",
            _ => "Try again",
        };
        let id = "exploration-retry-failed-primary";
        ways.push(own(word, id, Message::RetryFailedWithPrimary, ready));
    }
    if e.failed_can_change() {
        let id = "exploration-edit-failed";
        ways.push(own("Edit request", id, Message::EditFailed, ready));
    }
    if !editing
        && e.failed_leads()
        && let Some(first) = ways.first_mut()
    {
        *first = first.clone().lead();
    }
    let id = "exploration-check-failed";
    let check = own("Check status", id, Message::CheckFailed, ready);
    ways.push(check.bare().busy(e.loading));
    if e.failed_operation.is_some() {
        let word = if e.failure_details_open {
            "Hide details"
        } else {
            "Details"
        };
        let id = "exploration-failure-details";
        let details = own(word, id, Message::FailureDetails, true);
        ways.push(details.bare());
    }
    let mut line = Row::new().spacing(kit.px(space::SMALL));
    for way in ways {
        line = line.push(way);
    }
    line.wrap().into()
}

/// The request that stopped, to be changed before it is sent again.
fn editor<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Element<'a, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    let failed = e.failed_attempt()?;
    let prompt = failed.edited_prompt.as_ref()?;
    let request = match &failed.command {
        Command::Discover(request) => Some(request),
        _ => None,
    };
    let changed = request.is_some_and(|request| {
        !prompt.trim().is_empty() && prompt.trim() != request.prompt.trim()
    });
    let same = e.failed_command_available(&failed.command);
    let model = if same {
        request.map(|request| request.pipeline.selector_profile)
    } else {
        e.failed_primary_profile()
    };
    let ready = e.failed_actions_ready();
    let usable =
        changed && ready && (same || e.failed_primary_profile().is_some());
    let send = usable.then(|| message(Message::SubmitEditedFailed));
    // The remote uses this key to open the keyboard on the screen.
    let enter = send.clone().filter(|_| !state.interface_mode.is_tenfoot());
    let field = input(
        state,
        kit,
        FAILED_INPUT,
        prompt,
        "Describe what you want to watch",
        |words| message(Message::FailedPrompt(words)),
        enter,
    );
    let with = discovery_label(model).to_lowercase();
    let couch = state.interface_mode.is_tenfoot();
    let build = action(kit, if couch { "Build draft" } else { "Build" })
        .lead()
        .explained(format!("Builds with the {with}"))
        .id("exploration:submit-edited-failed")
        .on_press_maybe(send);
    let leave = step(kit, "Cancel edit", Message::CancelFailedEdit, ready);
    let form = if couch {
        let ways = row![build, leave].spacing(kit.px(space::SMALL));
        column![field, ways.wrap()].spacing(kit.px(space::SMALL))
    } else {
        let tools = row![leave.only_icon(Icon::X).quiet(), build]
            .spacing(kit.px(space::TINY));
        column![
            ferrex_player_kit::ends(field, tools)
                .keep(kit.px(165.))
                .gap(kit.px(space::SMALL))
                .wraps()
        ]
    };
    Some(container(form).id("exploration-failed-editor").into())
}

/// The way back to a draft that is there but not on the page.
fn left<'a>(state: &'a State, kit: &Kit) -> Option<Element<'a, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    if is_showing(state) || e.current.is_none() {
        return None;
    }
    let word = if e.preview.is_some() {
        "Review refinement"
    } else {
        "Resume draft"
    };
    Some(step(kit, word, Message::Resume, true).into())
}

/// What came of a draft, and the way to it.
fn saved<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Element<'a, DomainMessage>> {
    let receipt = state.domains.ui.state.exploration.receipt.as_ref()?;
    if !receipt.collection_available {
        let words = "Collection was saved and is no longer available";
        return Some(prose(kit, words, Type::Body, Ink::Soft).into());
    }
    let id = receipt.collection_id;
    let opens = UiShellMessage::ViewCollection(id);
    let open = action(kit, "Open collection")
        .id(format!("exploration-open-collection:{id}"))
        .on_press(DomainMessage::Ui(opens.into()));
    Some(done(kit, "Live collection saved").action(open).into())
}

fn failure_phase(stage: DiscoveryFailureStage) -> &'static str {
    match stage {
        DiscoveryFailureStage::Planning => "Interpreting your request",
        DiscoveryFailureStage::Research => "Researching candidate titles",
        DiscoveryFailureStage::Classification => "Checking candidate evidence",
        DiscoveryFailureStage::Selection => "Choosing titles",
        DiscoveryFailureStage::Execution => "Building the draft",
    }
}

/// What the server recorded about a build that stopped, for somebody who
/// looks for the cause.
fn diagnosis(failure: &DiscoveryFailure) -> String {
    let details = &failure.details;
    let phase = format!("Phase: {}", failure_phase(failure.stage));
    let reason = failure.reason.and_then(code);
    let provider = details.provider_failure.as_ref();
    // The attempts of a provider that failed are told beside its name.
    let attempts = details.attempts.filter(|_| provider.is_none());
    let provider = provider.and_then(|failed| {
        let name = code(failed.provider)?;
        let category = code(failed.category)?;
        let attempts = failed.attempts;
        Some(format!(
            "Provider: {name} · {category} · Attempts: {attempts}"
        ))
    });
    let limit = details.max_output_tokens;
    let lines = [
        vec![Some(phase)],
        vec![counted("Reason", reason)],
        vec![provider],
        vec![
            counted("Validation repairs", details.validation_repairs),
            counted("Model calls", details.model_dispatches),
        ],
        vec![
            counted("Unmapped conditions", details.missing_clause_mappings),
            counted("Unused conditions", details.unused_predicates),
            counted("Undefined conditions", details.unknown_predicates),
        ],
        vec![
            counted("Unverified identities", details.unresolved_entities),
            counted("Unverified filters", details.unbound_filters),
        ],
        vec![
            counted("Response limit in tokens", limit),
            counted("Provider attempts", attempts),
        ],
        vec![
            counted("Prompt tokens", details.prompt_tokens),
            counted("Response tokens", details.completion_tokens),
        ],
    ];
    let lines = lines.into_iter().map(|facts| {
        let facts: Vec<_> = facts.into_iter().flatten().collect();
        facts.join(" · ")
    });
    let lines: Vec<_> = lines.filter(|line| !line.is_empty()).collect();
    lines.join("\n")
}

fn counted(name: &str, value: Option<impl Display>) -> Option<String> {
    value.map(|value| format!("{name}: {value}"))
}

/// The code of one of the server's own terms. Nothing that a provider wrote
/// gets in here.
fn code(term: impl Serialize) -> Option<String> {
    match serde_json::to_value(term) {
        Ok(serde_json::Value::String(code)) => Some(code),
        _ => None,
    }
}
