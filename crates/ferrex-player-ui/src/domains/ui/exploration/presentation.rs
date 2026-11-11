//! Ephemeral Discovery presentation. This module owns no journal or requests.
pub mod activity;
pub mod interpretation;
pub mod progress;
pub mod why;

use super::{ExplorationState, Message as ExplorationMessage, authority};
use crate::{common::messages::DomainMessage, state::State};
use ferrex_core::api::types::semantic_discovery::{
    DiscoveryAuthority, DiscoveryOperation,
};
use ferrex_player_api::discovery_events::DiscoveryEventReplay;
use iced::Task;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionBinding {
    pub epoch: Uuid,
    pub session_id: Uuid,
    pub authority: DiscoveryAuthority,
    /// The connection lifecycle's session epoch.
    session_epoch: u64,
    server_url: String,
}
impl SessionBinding {
    pub(super) fn capture(state: &State) -> Option<Self> {
        let (scope, authority) = authority(state)?;
        Some(Self {
            epoch: state.domains.ui.state.exploration.epoch,
            session_id: state.domains.ui.state.search_sessions.active,
            authority,
            session_epoch: scope.authority.epoch,
            server_url: scope.server_url,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunBinding {
    pub session: SessionBinding,
    pub request_id: Uuid,
    pub proposal_id: Uuid,
    pub run_id: Uuid,
}
impl RunBinding {
    pub(super) fn new(
        session: SessionBinding,
        operation: &DiscoveryOperation,
    ) -> Option<Self> {
        (operation.authority == session.authority
            && !operation.request_id.is_nil()
            && !operation.record.proposal_id.is_nil()
            && !operation.record.run_id.is_nil())
        .then_some(Self {
            session,
            request_id: operation.request_id,
            proposal_id: operation.record.proposal_id,
            run_id: operation.record.run_id,
        })
    }
}

#[derive(Debug, Default)]
pub struct PresentationState {
    pub activity: activity::ActivityState,
    pub interpretation: interpretation::InterpretationState,
    pub why: why::WhyState,
}
impl PresentationState {
    pub(super) fn clear(&mut self) {
        self.activity = Default::default();
        self.interpretation = Default::default();
        // Preserve the timer generation fence even when the same run is restored.
        self.why.clear();
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Interpretation {
        binding: why::DisplayBinding,
        detail: interpretation::Detail,
        open: bool,
    },
    StopDisplayClock {
        binding: RunBinding,
    },
    StartDisplayClock {
        binding: RunBinding,
    },
    DisplayClock {
        binding: RunBinding,
        generation: Uuid,
    },
    ActivityLoaded {
        binding: RunBinding,
        after: Option<i32>,
        result: Result<DiscoveryEventReplay, ()>,
    },
    Why {
        target: why::WhyTarget,
        action: why::WhyAction,
    },
    DismissWhy {
        target: why::WhyTarget,
        generation: u64,
    },
}

pub(super) fn update(
    state: &mut State,
    message: Message,
) -> Task<DomainMessage> {
    match message {
        Message::Interpretation {
            binding,
            detail,
            open,
        } => {
            if interpretation::binding(state).as_ref() == Some(&binding) {
                state
                    .domains
                    .ui
                    .state
                    .exploration
                    .presentation
                    .interpretation
                    .set(binding, detail, open);
            }
        }
        Message::StopDisplayClock { binding } => {
            let activity =
                &mut state.domains.ui.state.exploration.presentation.activity;
            if activity.binding.as_ref() == Some(&binding) {
                activity.clock_generation = None;
            }
        }
        Message::StartDisplayClock { binding } => {
            if clock_current(state, &binding)
                && state
                    .domains
                    .ui
                    .state
                    .exploration
                    .presentation
                    .activity
                    .clock_generation
                    .is_none()
            {
                let generation = Uuid::new_v4();
                state
                    .domains
                    .ui
                    .state
                    .exploration
                    .presentation
                    .activity
                    .clock_generation = Some(generation);
                return clock_task(state, binding, generation);
            }
        }
        Message::DisplayClock {
            binding,
            generation,
        } => {
            if clock_current(state, &binding)
                && state
                    .domains
                    .ui
                    .state
                    .exploration
                    .presentation
                    .activity
                    .clock_generation
                    == Some(generation)
            {
                return clock_task(state, binding, generation);
            }
            if state
                .domains
                .ui
                .state
                .exploration
                .presentation
                .activity
                .clock_generation
                == Some(generation)
            {
                state
                    .domains
                    .ui
                    .state
                    .exploration
                    .presentation
                    .activity
                    .clock_generation = None;
            }
        }
        Message::ActivityLoaded {
            binding,
            after,
            result,
        } => {
            if SessionBinding::capture(state).as_ref() != Some(&binding.session)
                || state
                    .domains
                    .ui
                    .state
                    .exploration
                    .pending()
                    .is_none_or(|p| p.command.id() != binding.request_id)
            {
                return Task::none();
            }
            state
                .domains
                .ui
                .state
                .exploration
                .presentation
                .activity
                .admit(&binding, after, result);
        }
        Message::Why { target, action } => {
            if !why::target_is_current(state, &target) {
                reconcile_why(state);
                return Task::none();
            }
            let effect = state
                .domains
                .ui
                .state
                .exploration
                .presentation
                .why
                .interact(target.clone(), action);
            if matches!(action, why::WhyAction::Close) {
                let session = target.binding.run.session.session_id;
                return crate::common::input_focus::search(
                    state,
                    super::view::why::trigger_id(&target),
                )
                .map(move |m| {
                    crate::domains::ui::search_sessions::bind(session, m)
                });
            }
            if let Some(generation) = effect {
                let (scope, _) = authority(state).unwrap();
                let session = target.binding.run.session.session_id;
                return Task::perform(
                    async move {
                        tokio::time::sleep(std::time::Duration::from_millis(
                            120,
                        ))
                        .await;
                        Message::DismissWhy { target, generation }
                    },
                    move |message| {
                        super::scoped(
                            scope.clone(),
                            ExplorationMessage::Presentation(message),
                        )
                    },
                )
                .map(move |m| {
                    crate::domains::ui::search_sessions::bind(session, m)
                });
            }
        }
        Message::DismissWhy { target, generation } => {
            if why::target_is_current(state, &target) {
                state
                    .domains
                    .ui
                    .state
                    .exploration
                    .presentation
                    .why
                    .dismiss(&target, generation);
            } else {
                reconcile_why(state);
            }
        }
    }
    Task::none()
}

fn clock_current(state: &State, binding: &RunBinding) -> bool {
    let e = &state.domains.ui.state.exploration;
    super::view::progress_visible(state)
        && e.activity(state).is_some_and(|a| {
            a.binding.as_ref() == Some(binding)
                && a.progress
                    .as_ref()
                    .is_some_and(progress::ProgressObservation::interpolating)
        })
}

fn clock_task(
    state: &State,
    binding: RunBinding,
    generation: Uuid,
) -> Task<DomainMessage> {
    let Some((scope, _)) = authority(state) else {
        return Task::none();
    };
    let session = binding.session.session_id;
    Task::perform(
        async move {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            Message::DisplayClock {
                binding,
                generation,
            }
        },
        move |message| {
            super::scoped(
                scope.clone(),
                ExplorationMessage::Presentation(message),
            )
        },
    )
    .map(move |m| crate::domains::ui::search_sessions::bind(session, m))
}

pub(super) fn reconcile_why(state: &mut State) {
    if state
        .domains
        .ui
        .state
        .exploration
        .presentation
        .why
        .has_stale_target(state)
    {
        state.domains.ui.state.exploration.presentation.why.clear();
    }
}

impl ExplorationState {
    /// Consumers cannot display a detached or revoked run's retained facts.
    pub fn activity(&self, state: &State) -> Option<&activity::ActivityState> {
        let binding = self.presentation.activity.binding.as_ref()?;
        (SessionBinding::capture(state).as_ref() == Some(&binding.session)
            && (self
                .pending()
                .is_some_and(|p| p.command.id() == binding.request_id)
                || self
                    .displayed()
                    .or(self.failed_operation.as_ref())
                    .is_some_and(|op| {
                        op.request_id == binding.request_id
                            && op.record.proposal_id == binding.proposal_id
                            && op.record.run_id == binding.run_id
                    })))
        .then_some(&self.presentation.activity)
    }
}
