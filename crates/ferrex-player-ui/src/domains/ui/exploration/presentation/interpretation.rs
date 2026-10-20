//! Local couch disclosure state; it owns no plan, journal or request.
use super::why::{self, DisplayBinding};
use crate::state::State;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    Criteria,
    Evaluation,
}

#[derive(Debug, Default)]
pub struct InterpretationState {
    binding: Option<DisplayBinding>,
    criteria_open: bool,
    evaluation_open: bool,
}

impl InterpretationState {
    pub fn is_open(&self, binding: &DisplayBinding, detail: Detail) -> bool {
        self.binding.as_ref() == Some(binding)
            && match detail {
                Detail::Criteria => self.criteria_open,
                Detail::Evaluation => self.evaluation_open,
            }
    }

    pub(super) fn set(
        &mut self,
        binding: DisplayBinding,
        detail: Detail,
        open: bool,
    ) {
        if self.binding.as_ref() != Some(&binding) {
            *self = Self {
                binding: Some(binding),
                ..Self::default()
            };
        }
        match detail {
            Detail::Criteria => self.criteria_open = open,
            Detail::Evaluation => self.evaluation_open = open,
        }
    }
}

/// Reuse the current displayed proposal/evidence fence used by its Why controls.
pub fn binding(state: &State) -> Option<DisplayBinding> {
    state
        .interface_mode
        .is_tenfoot()
        .then(|| why::displayed_binding(state))
        .flatten()
}
