//! How far the builder is with a request, on the desktop and on the
//! television alike.
use super::super::{
    journal::Pending,
    presentation::{self, progress::ProgressObservation},
};
use super::{Command, Message, message, progress_visible, step};
use crate::{
    common::messages::DomainMessage, domains::ui::search_sessions::view::sheet,
    state::State,
};
use ferrex_client_core::collections::progress::BuilderStage;
use ferrex_core::api::types::semantic_discovery::{
    DiscoveryComparisonProfile, DiscoveryProgressOutcome as Ended,
    DiscoveryProgressStage as Stage,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, bar, icon, joined, label,
    notice::working,
    paint::{Mark, Paint, Side},
    prose, space, surface, tone,
};
use iced::{
    Element, Length,
    widget::{Column, column, container, responsive, row, sensor},
};
use std::time::Instant;

/// What the request on its way does.
fn heading(pending: &Pending) -> &'static str {
    if pending.cancel_requested {
        return "Cancelling…";
    }
    match &pending.command {
        Command::Discover(_) => "Building your draft…",
        Command::Refine(request) if request.continue_evaluation => {
            "Reviewing more titles…"
        }
        Command::Refine(_) => "Refining…",
        Command::Compare(request) => match request.profile {
            DiscoveryComparisonProfile::Local => "Comparing Local…",
            DiscoveryComparisonProfile::Hosted => "Comparing configured model…",
        },
        Command::Create(_) => "Saving collection…",
    }
}

/// Whether it can still be called off.
pub(super) fn can_stop(pending: &Pending) -> bool {
    !pending.cancel_requested && !matches!(pending.command, Command::Create(_))
}

/// The request on its way, and the steps of it that the server reported. They
/// stay after a request that stopped, because they tell where it did.
pub(super) fn view<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Element<'a, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    let pending = e.pending();
    if pending.is_none() && e.failed_attempt().is_none() {
        return None;
    }
    let head = pending.filter(|_| e.busy).map(|pending| {
        let stop = step(kit, "Cancel", Message::Cancel, true);
        bar(kit, heading(pending))
            .trail(working(kit))
            .action(can_stop(pending).then_some(stop))
    });
    let saves = pending
        .is_some_and(|pending| matches!(pending.command, Command::Create(_)));
    let known = pending.is_some() || observed(state).is_some();
    let steps =
        (progress_visible(state) && !saves && known).then(|| steps(state, kit));
    if head.is_none() && steps.is_none() {
        return None;
    }
    // The way to stop it keeps the keyboard while the steps come and go.
    let panel = column![Column::new().push(head)].push(steps);
    Some(container(sheet(panel)).id("discovery-progress").into())
}

fn observed(state: &State) -> Option<&ProgressObservation> {
    let e = &state.domains.ui.state.exploration;
    e.activity(state)?.progress.as_ref()
}

/// How the last try of a step ended. The steps stand in the order in which
/// the server goes through them.
fn ended(state: &State, at: usize) -> Option<Ended> {
    let steps = [Stage::Interpretation, Stage::Evidence, Stage::Picks];
    observed(state)?.stage(*steps.get(at)?)?.last_outcome
}

/// The three steps, and what there is to say about them. While it is seen,
/// the time that they take goes on.
fn steps<'a>(state: &'a State, kit: &Kit) -> Element<'a, DomainMessage> {
    let kit = *kit;
    let cells = responsive(move |room| {
        let beside = room.width >= kit.px(640.0);
        let steps =
            ProgressObservation::stages(observed(state), Instant::now());
        let cells = steps.into_iter().enumerate().map(|(at, step)| {
            cell(&kit, step, ended(state, at), beside, at == 0)
        });
        if beside {
            joined(cells).line(tone::seam()).even().into()
        } else {
            Column::with_children(cells).into()
        }
    });
    let mut lines = Column::new().spacing(kit.px(space::TINY));
    for (words, ink) in notes(state) {
        lines = lines.push(prose(&kit, words, Type::Small, ink));
    }
    let notes = surface(Paint::none(), lines)
        .width(Length::Fill)
        .padding(kit.pad(10.0, space::EDGE))
        .edge(Side::Top, tone::seam());
    let steps = column![cells.height(Length::Shrink), notes];

    let activity = state.domains.ui.state.exploration.activity(state);
    let binding = activity.and_then(|activity| activity.binding.as_ref());
    let ticks = observed(state).is_some_and(ProgressObservation::interpolating);
    let Some(binding) = binding.filter(|_| ticks) else {
        return steps.into();
    };
    let clock = |tick| message(Message::Presentation(tick));
    let stops = presentation::Message::StopDisplayClock {
        binding: binding.clone(),
    };
    let starts = presentation::Message::StartDisplayClock {
        binding: binding.clone(),
    };
    let starts = clock(starts);
    sensor(steps)
        .key(binding.clone())
        .on_hide(clock(stops))
        .on_show(move |_| starts.clone())
        .into()
}

fn cell<'a>(
    kit: &Kit,
    step: BuilderStage,
    ended: Option<Ended>,
    beside: bool,
    first: bool,
) -> Element<'a, DomainMessage> {
    // A step that stopped does not look like one that has not begun.
    let (sign, tint, ink) = match ended {
        _ if step.active => (Icon::CircleDot, Ink::Live, Ink::Soft),
        Some(Ended::Finished) => (Icon::Check, Ink::Good, Ink::Dim),
        Some(Ended::Failed | Ended::Interrupted) => {
            (Icon::CircleX, Ink::Attention, Ink::Soft)
        }
        Some(Ended::Cancelled) => (Icon::CircleX, Ink::Dim, Ink::Soft),
        None => (Icon::Circle, Ink::Dim, Ink::Dim),
    };
    let name = label(kit, step.title).fill();
    let name = if step.active {
        name.strong()
    } else if step.reported {
        name
    } else {
        name.ink(Ink::Dim)
    };
    let small = |words: String, ink| prose(kit, words, Type::Small, ink);
    let words = column![name, small(step.status, ink)]
        .push(step.details.map(|words| small(words, Ink::Soft)))
        .width(Length::Fill);
    let line = row![icon(kit, sign).ink(tint), words].spacing(kit.px(10.0));
    let side = if beside { Side::Top } else { Side::Left };
    let mark = Mark::new(side, kit.px(2.0), kit.mark());
    let paint = Paint::none().mark(step.active.then_some(mark));
    let cell = surface(paint, line)
        .width(Length::Fill)
        .padding(kit.pad(space::GAP, space::EDGE));
    if beside || first {
        cell.into()
    } else {
        cell.edge(Side::Top, tone::seam()).into()
    }
}

/// How long it took so far, and how far that can be trusted.
fn notes(state: &State) -> Vec<(String, Ink)> {
    let e = &state.domains.ui.state.exploration;
    let mut notes = Vec::new();
    let observed = observed(state);
    if let Some(observed) = observed {
        let limits = if !observed.snapshot.timing_complete {
            "This may include time when the server was off."
        } else if observed.interpolating() {
            "This includes time in the queue and waiting for the provider."
        } else {
            "As the server last reported it."
        };
        let total = observed.total(Instant::now());
        notes.push((format!("{total}. {limits}"), Ink::Soft));
        let snapshot = &observed.snapshot;
        if snapshot.cancel_requested_at_epoch_ms.is_some()
            && !snapshot.state.is_terminal()
        {
            let words = "The server has not confirmed yet that it stopped.";
            notes.push((words.into(), Ink::Dim));
        }
    } else {
        notes
            .push(("The server has not reported a step yet.".into(), Ink::Dim));
    }
    if let Some(activity) = e.activity(state) {
        if activity.connection_uncertain {
            let words = "The connection is uncertain. This is the last that \
                         was reported.";
            notes.push((words.into(), Ink::Attention));
        } else if activity.replay_unavailable {
            let words = "Single steps cannot be followed right now. This is \
                         the latest status.";
            notes.push((words.into(), Ink::Dim));
        }
    }
    if e.pending().is_some() && e.current.is_some() {
        let words = "Your current picks and locked titles stay as they are.";
        notes.push((words.into(), Ink::Dim));
    }
    notes
}

/// How long a draft took that is there, with a line for every step.
pub(super) fn taken(state: &State) -> Option<String> {
    let observed = observed(state)?;
    let now = Instant::now();
    let mut lines = vec![observed.total(now)];
    let steps = ProgressObservation::stages(Some(observed), now);
    let steps = steps.into_iter().filter(|step| step.reported);
    lines.extend(steps.map(|step| format!("{}: {}", step.title, step.status)));
    Some(lines.join("\n"))
}
