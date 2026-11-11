//! Advisory v1 measurements; operation readback remains result authority.
use super::RunBinding;
use ferrex_core::api::types::semantic_discovery::{
    DiscoveryProgressReadback, DiscoveryProgressStage, DiscoveryProgressState,
    DiscoveryRuntimeProgress, DiscoveryStageProgress,
};
use std::{collections::HashSet, time::Instant};

#[derive(Debug)]
pub struct ProgressObservation {
    pub sequence: i32,
    pub snapshot: DiscoveryRuntimeProgress,
    // Display-only age from two server clocks, anchored at local receipt.
    anchor: Option<(Instant, u64)>,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::domains::ui::exploration::presentation::{
        SessionBinding, activity::ActivityState,
    };
    use ferrex_core::api::types::{lab::ProposalStatus, semantic_discovery::*};
    use std::time::Duration;
    use uuid::Uuid;

    fn binding() -> RunBinding {
        RunBinding {
            session: SessionBinding {
                epoch: Uuid::new_v4(),
                session_id: Uuid::new_v4(),
                authority: DiscoveryAuthority {
                    owner_id: Uuid::new_v4(),
                    server_id: Uuid::new_v4(),
                    policy_revision: 1,
                    corpus_revision: 1,
                },
                session_epoch: 1,
                server_url: "fixture".into(),
            },
            request_id: Uuid::new_v4(),
            proposal_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
        }
    }

    pub(crate) fn readback(binding: &RunBinding) -> DiscoveryProgressReadback {
        DiscoveryProgressReadback {
            sequence: 4,
            server_observed_at_epoch_ms: Some(12_000),
            snapshot: DiscoveryRuntimeProgress {
                schema_version: 1,
                request_id: binding.request_id,
                run_id: binding.run_id,
                execution: DiscoveryProgressExecution::Continued,
                state: DiscoveryProgressState::Running,
                queued_at_epoch_ms: 9_000,
                started_at_epoch_ms: Some(9_500),
                ended_at_epoch_ms: None,
                observed_at_epoch_ms: 10_000,
                elapsed_ms: 1_000,
                timing_complete: true,
                cancel_requested_at_epoch_ms: None,
                stages: vec![DiscoveryStageProgress {
                    stage: DiscoveryProgressStage::Evidence,
                    started_at_epoch_ms: 9_500,
                    ended_at_epoch_ms: None,
                    elapsed_ms: 500,
                    timing_complete: true,
                    visits: 3,
                    reported_retries: 1,
                    finished_activities: 1,
                    failed_activities: 1,
                    cancelled_activities: 0,
                    interrupted_activities: 0,
                    last_outcome: Some(DiscoveryProgressOutcome::Failed),
                    active: vec![DiscoveryProgressActiveActivity {
                        activity_id: Uuid::new_v4(),
                        activity: DiscoveryProgressActivity::ProviderRequest,
                        started_at_epoch_ms: 10_000,
                        retry: Some(DiscoveryProgressRetry::OutputRecovery),
                        waiting_for_provider: true,
                    }],
                }],
            },
        }
    }

    #[test]
    fn discovery_progress_clock_uses_server_age_local_monotonic_and_stage_union()
     {
        let binding = binding();
        let readback = readback(&binding);
        let now = Instant::now();
        let observation =
            ProgressObservation::admit(&binding, &readback, now, true).unwrap();
        let later = now + Duration::from_secs(3);
        assert_eq!(observation.elapsed_ms(later), 6_000);
        let stage =
            observation.stage(DiscoveryProgressStage::Evidence).unwrap();
        assert_eq!(observation.stage_elapsed_ms(stage, later), 5_500);
        assert!(
            observation
                .stage(DiscoveryProgressStage::Interpretation)
                .is_none()
        );
        assert!(observation.stage(DiscoveryProgressStage::Picks).is_none());
        assert_eq!(stage.failed_activities, 1);
        assert_eq!(stage.reported_retries, 1);
        let mut overlap = readback.clone();
        let mut second = overlap.snapshot.stages[0].clone();
        second.stage = DiscoveryProgressStage::Picks;
        second.active[0].activity_id = Uuid::new_v4();
        overlap.snapshot.stages.push(second);
        let observation =
            ProgressObservation::admit(&binding, &overlap, now, true).unwrap();
        assert_eq!(
            observation.elapsed_ms(later),
            6_000,
            "total is not sum of overlapping stages"
        );
        assert_eq!(
            observation.snapshot.elapsed_ms, 1_000,
            "measurement stays intact"
        );
    }

    #[test]
    fn discovery_progress_replay_absent_clock_incomplete_and_terminal_stay_measured()
     {
        let binding = binding();
        let mut readback = readback(&binding);
        let now = Instant::now();
        let later = now + Duration::from_secs(600);
        readback.server_observed_at_epoch_ms = None;
        assert_eq!(
            ProgressObservation::admit(&binding, &readback, now, true)
                .unwrap()
                .elapsed_ms(later),
            1_000
        );
        readback.server_observed_at_epoch_ms = Some(1); // Server clock may move backwards.
        assert_eq!(
            ProgressObservation::admit(&binding, &readback, now, true)
                .unwrap()
                .elapsed_ms(now),
            1_000
        );
        readback.snapshot.timing_complete = false;
        assert_eq!(
            ProgressObservation::admit(&binding, &readback, now, true)
                .unwrap()
                .elapsed_ms(later),
            1_000
        );
        readback.snapshot.state = DiscoveryProgressState::Interrupted;
        readback.snapshot.stages[0].active.clear();
        let observation =
            ProgressObservation::admit(&binding, &readback, now, true).unwrap();
        assert!(!observation.interpolating());
        assert_eq!(observation.elapsed_ms(later), 1_000);
        assert_eq!(
            observation
                .stage_elapsed_ms(&observation.snapshot.stages[0], later),
            500
        );
    }

    #[test]
    fn discovery_progress_readback_at_equal_cursor_overlays_recovery_and_resets_on_rebinding()
     {
        let binding = binding();
        let mut readback = readback(&binding);
        let mut activity = ActivityState::default();
        activity.observe_operation(
            binding.clone(),
            ProposalStatus::Running,
            Some(&readback),
        );
        assert!(activity.progress.as_ref().unwrap().interpolating());
        readback.snapshot.cancel_requested_at_epoch_ms = Some(12_000);
        activity.observe_operation(
            binding.clone(),
            ProposalStatus::Running,
            Some(&readback),
        );
        assert_eq!(
            activity
                .progress
                .as_ref()
                .unwrap()
                .snapshot
                .cancel_requested_at_epoch_ms,
            Some(12_000)
        );
        readback.snapshot.state = DiscoveryProgressState::Interrupted;
        readback.snapshot.timing_complete = false;
        readback.snapshot.stages[0].active.clear();
        readback.snapshot.stages[0].interrupted_activities = 1;
        activity.observe_operation(
            binding.clone(),
            ProposalStatus::Failed,
            Some(&readback),
        );
        assert_eq!(
            activity.progress.as_ref().unwrap().snapshot.state,
            DiscoveryProgressState::Interrupted
        );
        assert!(!activity.progress.as_ref().unwrap().interpolating());
        let mut older = readback.clone();
        older.sequence -= 1;
        older.snapshot.elapsed_ms = 0;
        activity.observe_operation(
            binding.clone(),
            ProposalStatus::Failed,
            Some(&older),
        );
        assert_eq!(
            activity.progress.as_ref().unwrap().snapshot.elapsed_ms,
            1_000
        );
        let mut next = binding;
        next.run_id = Uuid::new_v4();
        activity.observe_operation(
            next,
            ProposalStatus::Running,
            Some(&readback),
        );
        assert!(
            activity.progress.is_none(),
            "old run cannot seed replacement clock"
        );
    }

    #[test]
    fn discovery_progress_replay_does_not_age_old_events_or_complete_operation()
    {
        use ferrex_core::api::types::intelligence::{
            IntelligenceRunEvent, IntelligenceRunEventKind as Kind,
        };
        use ferrex_player_api::discovery_events::{
            DiscoveryEventReplay, ReplayEnd,
        };
        let binding = binding();
        let readback = readback(&binding);
        let mut activity = ActivityState::default();
        activity.observe_operation(
            binding.clone(),
            ProposalStatus::Running,
            None,
        );
        let mut event = IntelligenceRunEvent {
            event_id: Uuid::new_v4(),
            run_id: binding.run_id,
            sequence: 4,
            event_kind: Kind::StatusChanged,
            status: None,
            tool_call_id: None,
            artifact_id: None,
            message: None,
            payload: serde_json::json!({"discovery_progress_v1":readback.snapshot}),
            error: None,
            created_at_epoch_seconds: None,
        };
        let replay = |event: IntelligenceRunEvent| DiscoveryEventReplay {
            run_id: binding.run_id,
            last_sequence: Some(event.sequence),
            events: vec![event],
            end: ReplayEnd::StreamClosed,
        };
        assert!(activity.admit(&binding, None, Ok(replay(event.clone()))));
        assert_eq!(
            activity.progress.as_ref().unwrap().snapshot.elapsed_ms,
            1_000
        );
        assert!(
            !activity.progress.as_ref().unwrap().interpolating(),
            "replay lacks current server time"
        );
        assert_eq!(activity.confirmed_status, Some(ProposalStatus::Running));
        activity.observe_operation(
            binding.clone(),
            ProposalStatus::Running,
            Some(&readback),
        );
        assert!(
            activity.progress.as_ref().unwrap().interpolating(),
            "same cursor readback supplies age"
        );
        event.sequence = 5;
        event.payload["discovery_progress_v1"]["schema_version"] = 99.into();
        assert!(activity.admit(&binding, Some(4), Ok(replay(event))));
        assert!(
            activity.progress.is_none(),
            "unsupported progress stays unreported"
        );
        assert_eq!(activity.confirmed_status, Some(ProposalStatus::Running));
    }

    #[test]
    fn discovery_progress_refuses_malformed_identity_version_and_duplicate_observations()
     {
        let binding = binding();
        let valid = readback(&binding);
        let now = Instant::now();
        let mut cases = vec![];
        let mut value = valid.clone();
        value.snapshot.run_id = Uuid::new_v4();
        cases.push(value);
        let mut value = valid.clone();
        value.snapshot.request_id = Uuid::new_v4();
        cases.push(value);
        let mut value = valid.clone();
        value.snapshot.schema_version = 2;
        cases.push(value);
        let mut value = valid.clone();
        value.sequence = -1;
        cases.push(value);
        let mut value = valid.clone();
        value.snapshot.stages.push(value.snapshot.stages[0].clone());
        cases.push(value);
        let mut value = valid.clone();
        let duplicate = value.snapshot.stages[0].active[0].clone();
        value.snapshot.stages[0].active.push(duplicate);
        cases.push(value);
        let mut value = valid;
        value.snapshot.state = DiscoveryProgressState::Finished;
        cases.push(value);
        for value in cases {
            assert!(
                ProgressObservation::admit(&binding, &value, now, true)
                    .is_none()
            );
        }
    }
}

impl ProgressObservation {
    pub(super) fn admit(
        binding: &RunBinding,
        readback: &DiscoveryProgressReadback,
        now: Instant,
        allow_clock: bool,
    ) -> Option<Self> {
        let snapshot = &readback.snapshot;
        let mut stages = HashSet::new();
        let mut activities = HashSet::new();
        if readback.sequence < 0
            || snapshot.schema_version != 1
            || snapshot.request_id != binding.request_id
            || snapshot.run_id != binding.run_id
            || snapshot.stages.len() > 3
            || snapshot.stages.iter().any(|stage| {
                !stages.insert(stage.stage)
                    || stage.active.iter().any(|activity| {
                        activity.activity_id.is_nil()
                            || !activities.insert(activity.activity_id)
                    })
            })
            || activities.len() > 32
            || (snapshot.state.is_terminal()
                && snapshot.stages.iter().any(|s| !s.active.is_empty()))
        {
            return None;
        }
        let anchor = (allow_clock
            && snapshot.state == DiscoveryProgressState::Running
            && snapshot.timing_complete)
            .then(|| {
                readback.server_observed_at_epoch_ms.map(|server_now| {
                    let age = server_now
                        .saturating_sub(snapshot.observed_at_epoch_ms)
                        .max(0) as u64;
                    (now, age)
                })
            })
            .flatten();
        Some(Self {
            sequence: readback.sequence,
            snapshot: snapshot.clone(),
            anchor,
        })
    }

    pub(super) fn freeze(&mut self) {
        self.anchor = None;
    }

    pub fn interpolating(&self) -> bool {
        self.anchor.is_some()
    }

    fn age_ms(&self, now: Instant) -> u64 {
        self.anchor.map_or(0, |(receipt, server_age)| {
            server_age.saturating_add(
                now.saturating_duration_since(receipt)
                    .as_millis()
                    .min(u64::MAX as u128) as u64,
            )
        })
    }

    pub fn elapsed_ms(&self, now: Instant) -> u64 {
        self.snapshot.elapsed_ms.saturating_add(self.age_ms(now))
    }

    pub fn stage(
        &self,
        stage: DiscoveryProgressStage,
    ) -> Option<&DiscoveryStageProgress> {
        self.snapshot.stages.iter().find(|s| s.stage == stage)
    }

    pub fn stage_elapsed_ms(
        &self,
        stage: &DiscoveryStageProgress,
        now: Instant,
    ) -> u64 {
        stage.elapsed_ms.saturating_add(
            if stage.active.is_empty() || !stage.timing_complete {
                0
            } else {
                self.age_ms(now)
            },
        )
    }
}
