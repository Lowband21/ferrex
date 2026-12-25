//! Evidence projection and ephemeral pointer/keyboard state, without view layout.
use super::{RunBinding, SessionBinding};
use crate::state::State;
use ferrex_core::api::types::semantic_discovery::DiscoverySelectionRationale;
use ferrex_model::MediaID;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayBinding {
    interface: crate::state::InterfaceMode,
    pub run: RunBinding,
    pub proposal_revision: String,
    pub evidence_revision: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhyTarget {
    pub binding: DisplayBinding,
    pub media_id: MediaID,
}
#[derive(Debug, Clone, Copy)]
pub enum WhySurface {
    Trigger,
    Popover,
}
#[derive(Debug, Clone, Copy)]
pub enum WhyAction {
    Pointer { surface: WhySurface, inside: bool },
    Focus { surface: WhySurface, inside: bool },
    TogglePinned,
    Close,
}
#[derive(Debug, Default)]
pub struct WhyState {
    target: Option<WhyTarget>,
    pointer: [bool; 2],
    focus: [bool; 2],
    pinned: bool,
    generation: u64,
    focus_return: Option<WhyTarget>,
    suppressed: Option<WhyTarget>,
}
impl WhyState {
    pub fn target(&self) -> Option<&WhyTarget> {
        self.target.as_ref()
    }
    pub fn pinned(&self) -> bool {
        self.pinned
    }
    /// The eventual view glue consumes this to focus the exact opening control.
    pub fn take_focus_return(&mut self) -> Option<WhyTarget> {
        self.focus_return.take()
    }
    pub(super) fn has_stale_target(&self, state: &State) -> bool {
        self.target
            .iter()
            .chain(self.focus_return.iter())
            .chain(self.suppressed.iter())
            .any(|target| !target_is_current(state, target))
    }
    pub(crate) fn clear(&mut self) {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            ..Default::default()
        };
    }
    fn occupied(&self) -> bool {
        self.pinned
            || self.pointer.contains(&true)
            || self.focus.contains(&true)
    }
    pub(super) fn interact(
        &mut self,
        target: WhyTarget,
        action: WhyAction,
    ) -> Option<u64> {
        if matches!(
            action,
            WhyAction::Focus {
                surface: WhySurface::Trigger,
                inside: false
            }
        ) && self.suppressed.as_ref() == Some(&target)
        {
            self.suppressed = None;
        }
        let entering = matches!(
            action,
            WhyAction::Pointer { inside: true, .. }
                | WhyAction::Focus { inside: true, .. }
                | WhyAction::TogglePinned
        );
        if self.target.as_ref() != Some(&target) {
            if !entering
                || (self.pinned && !matches!(action, WhyAction::TogglePinned))
            {
                return None;
            }
            if self.suppressed.as_ref() == Some(&target)
                && matches!(action, WhyAction::Focus { .. })
            {
                return None;
            }
            self.target = Some(target.clone());
            self.pointer = [false; 2];
            self.focus = [false; 2];
            self.pinned = false;
            self.focus_return = None;
        }
        self.generation = self.generation.wrapping_add(1);
        match action {
            WhyAction::Pointer { surface, inside } => {
                self.pointer[surface as usize] = inside;
                if inside {
                    self.suppressed = None;
                }
            }
            WhyAction::Focus { surface, inside } => {
                self.focus[surface as usize] = inside
            }
            WhyAction::TogglePinned => {
                self.pinned = !self.pinned;
                self.suppressed = None;
            }
            WhyAction::Close => {
                self.focus_return = Some(target.clone());
                self.suppressed = Some(target);
                self.target = None;
                self.pointer = [false; 2];
                self.focus = [false; 2];
                self.pinned = false;
                return None;
            }
        }
        (!self.occupied()).then_some(self.generation)
    }
    pub(super) fn dismiss(&mut self, target: &WhyTarget, generation: u64) {
        if self.target.as_ref() == Some(target)
            && self.generation == generation
            && !self.occupied()
        {
            self.target = None;
        }
    }
}

pub(super) fn displayed_binding(state: &State) -> Option<DisplayBinding> {
    let e = &state.domains.ui.state.exploration;
    let operation = e.displayed()?;
    let proposal = operation.record.proposal.as_ref()?;
    let shown = state.domains.search.state.discovery.as_ref()?;
    let session = SessionBinding::capture(state)?;
    if !super::super::reviewable_operation(operation)
        || !super::super::view::is_showing(state)
        || shown.id != proposal.id
        || shown.run_id != proposal.run_id
        || shown.evaluation.as_ref().map(|s| &s.revision)
            != proposal.evaluation.as_ref().map(|s| &s.revision)
    {
        return None;
    }
    Some(DisplayBinding {
        interface: state.interface_mode,
        run: RunBinding::new(session, operation)?,
        proposal_revision: operation.proposal_revision.clone()?,
        evidence_revision: proposal
            .evaluation
            .as_ref()
            .map(|s| s.revision.clone()),
    })
}

fn considered(
    state: &State,
    media_id: MediaID,
) -> Option<
    &ferrex_core::api::types::semantic_discovery::DiscoveryConsideredCandidate,
> {
    let e = &state.domains.ui.state.exploration;
    let binding =
        super::super::ConsideredBinding::for_operation(e.displayed()?)?;
    if !binding.matches_page(e.displayed_considered_page()?) {
        return None;
    }
    e.displayed_considered_card(media_id)
        .filter(|card| card.media_id == media_id)
}

/// Use the same target for every event from a rendered trigger/popover pair.
pub fn target(state: &State, media_id: MediaID) -> Option<WhyTarget> {
    let binding = displayed_binding(state)?;
    let proposal = state
        .domains
        .ui
        .state
        .exploration
        .displayed()?
        .record
        .proposal
        .as_ref()?;
    (!media_id.as_uuid().is_nil()
        && (proposal
            .choices
            .iter()
            .any(|choice| choice.media_id == media_id)
            || considered(state, media_id).is_some()))
    .then_some(WhyTarget { binding, media_id })
}
pub(super) fn target_is_current(state: &State, expected: &WhyTarget) -> bool {
    target(state, expected.media_id).as_ref() == Some(expected)
}

#[derive(Debug)]
pub struct WhyEvidence<'a> {
    pub target: &'a WhyTarget,
    pub rationale: Option<&'a DiscoverySelectionRationale>,
    pub catalog_facts: &'a [String],
    /// Only primary choices need a badge. Alternatives have a fit line beside Add.
    pub primary_choice: bool,
    pub estimated_fit: Option<f64>,
    pub uncertain: Option<bool>,
}

/// No score or rationale is stored in the hover state or copied across results.
pub fn evidence(state: &State) -> Option<WhyEvidence<'_>> {
    let target = state
        .domains
        .ui
        .state
        .exploration
        .presentation
        .why
        .target()?;
    evidence_for_target(state, target)
}

/// The card and its overlay use the same qualified evidence projection.
pub fn evidence_for_target<'a>(
    state: &'a State,
    target: &'a WhyTarget,
) -> Option<WhyEvidence<'a>> {
    if !target_is_current(state, target) {
        return None;
    }
    let e = &state.domains.ui.state.exploration;
    let proposal = e.displayed()?.record.proposal.as_ref()?;
    let choice = proposal
        .choices
        .iter()
        .find(|choice| choice.media_id == target.media_id);
    let row =
        state.domains.search.state.results.iter().find(|row| {
            super::super::row_id(state, row) == Some(target.media_id)
        });
    let rationale = row
        .filter(|row| {
            state
                .domains
                .search
                .state
                .selection_rationale(row)
                .is_some()
        })
        .and_then(|row| row.discovery_selection_rationale.as_ref())
        .filter(|annotation| {
            choice.is_some_and(|choice| {
                choice.selection_rationale.as_ref() == Some(annotation)
            })
        });
    let candidate = considered(state, target.media_id);
    let estimated_fit = candidate
        .filter(|c| !c.deterministic_match)
        .and_then(|c| {
            let judgment = c.judgment.as_ref()?;
            (judgment.version == 1
                && judgment.media_id == target.media_id
                && judgment.match_probability == c.estimated_match_probability
                && judgment.evidence_hash == c.evidence_hash
                && proposal.query_plan.as_ref().is_some_and(|plan| {
                    plan.version == judgment.query_plan_version
                }))
            .then_some(c.estimated_match_probability)
            .flatten()
        })
        .filter(|p| p.is_finite() && (0.0..=1.0).contains(p));
    Some(WhyEvidence {
        target,
        rationale,
        catalog_facts: choice
            .map(|c| c.facts.as_slice())
            .or_else(|| candidate.map(|c| c.matched_filter_facts.as_slice()))
            .unwrap_or_default(),
        primary_choice: choice.is_some(),
        estimated_fit,
        uncertain: choice
            .and_then(|c| c.uncertain)
            .or_else(|| candidate.map(|c| c.uncertain)),
    })
}
