//! Small discovery-specific recorder, persisted through existing run events.
use super::*;
use tokio::sync::Mutex as AsyncMutex;

const MAX_ACTIVE_ACTIVITIES: usize = 32;

#[derive(Debug, Clone)]
struct ProgressClock {
    snapshot: DiscoveryRuntimeProgress,
    origin: Instant,
    observed: Instant,
}

impl ProgressClock {
    fn new(
        request_id: Uuid,
        run_id: Uuid,
        execution: DiscoveryProgressExecution,
        now: Instant,
        epoch_ms: i64,
    ) -> Self {
        Self {
            snapshot: DiscoveryRuntimeProgress {
                schema_version: 1,
                request_id,
                run_id,
                execution,
                state: DiscoveryProgressState::Queued,
                queued_at_epoch_ms: epoch_ms,
                started_at_epoch_ms: None,
                ended_at_epoch_ms: None,
                observed_at_epoch_ms: epoch_ms,
                elapsed_ms: 0,
                timing_complete: true,
                cancel_requested_at_epoch_ms: None,
                stages: Vec::new(),
            },
            origin: now,
            observed: now,
        }
    }

    fn observe(&mut self, now: Instant, epoch_ms: i64) {
        if self.snapshot.state.is_terminal() {
            return;
        }
        let delta = millis(now.saturating_duration_since(self.observed));
        self.snapshot.elapsed_ms =
            millis(now.saturating_duration_since(self.origin));
        for stage in &mut self.snapshot.stages {
            if !stage.active.is_empty() {
                stage.elapsed_ms = stage.elapsed_ms.saturating_add(delta);
            }
        }
        self.observed = now;
        self.snapshot.observed_at_epoch_ms = epoch_ms;
    }

    fn begin(
        &mut self,
        stage: DiscoveryProgressStage,
        activity: DiscoveryProgressActivity,
        retry: Option<DiscoveryProgressRetry>,
        waiting_for_provider: bool,
    ) -> Result<Uuid> {
        if self.snapshot.state != DiscoveryProgressState::Running {
            return Err(invalid("Discovery progress is not running"));
        }
        if self
            .snapshot
            .stages
            .iter()
            .map(|s| s.active.len())
            .sum::<usize>()
            >= MAX_ACTIVE_ACTIVITIES
        {
            return Err(invalid("Discovery progress activity bound exceeded"));
        }
        let epoch_ms = self.snapshot.observed_at_epoch_ms;
        let index =
            match self.snapshot.stages.iter().position(|s| s.stage == stage) {
                Some(index) => index,
                None => {
                    self.snapshot.stages.push(DiscoveryStageProgress {
                        stage,
                        started_at_epoch_ms: epoch_ms,
                        ended_at_epoch_ms: None,
                        elapsed_ms: 0,
                        timing_complete: true,
                        visits: 0,
                        reported_retries: 0,
                        finished_activities: 0,
                        failed_activities: 0,
                        cancelled_activities: 0,
                        interrupted_activities: 0,
                        last_outcome: None,
                        active: Vec::new(),
                    });
                    self.snapshot.stages.len() - 1
                }
            };
        let summary = &mut self.snapshot.stages[index];
        summary.visits = summary.visits.saturating_add(1);
        summary.reported_retries = summary
            .reported_retries
            .saturating_add(u32::from(retry.is_some()));
        summary.ended_at_epoch_ms = None;
        let activity_id = Uuid::now_v7();
        summary.active.push(DiscoveryProgressActiveActivity {
            activity_id,
            activity,
            started_at_epoch_ms: epoch_ms,
            retry,
            waiting_for_provider,
        });
        Ok(activity_id)
    }

    fn end(
        &mut self,
        activity_id: Uuid,
        outcome: DiscoveryProgressOutcome,
    ) -> Result<()> {
        let stage = self
            .snapshot
            .stages
            .iter_mut()
            .find(|stage| {
                stage.active.iter().any(|a| a.activity_id == activity_id)
            })
            .ok_or_else(|| {
                invalid("Discovery progress activity is not active")
            })?;
        stage.active.retain(|a| a.activity_id != activity_id);
        record_outcome(stage, outcome, 1);
        if stage.active.is_empty() {
            stage.ended_at_epoch_ms = Some(self.snapshot.observed_at_epoch_ms);
        }
        Ok(())
    }

    fn finish(&mut self, state: DiscoveryProgressState) -> Result<()> {
        let outcome = match state {
            DiscoveryProgressState::Finished => {
                DiscoveryProgressOutcome::Finished
            }
            DiscoveryProgressState::Failed => DiscoveryProgressOutcome::Failed,
            DiscoveryProgressState::Cancelled => {
                DiscoveryProgressOutcome::Cancelled
            }
            DiscoveryProgressState::Interrupted => {
                DiscoveryProgressOutcome::Interrupted
            }
            _ => {
                return Err(invalid(
                    "Discovery progress requires a terminal state",
                ));
            }
        };
        for stage in &mut self.snapshot.stages {
            if !stage.active.is_empty() {
                let count = stage.active.len() as u32;
                record_outcome(stage, outcome, count);
                stage.active.clear();
                stage.ended_at_epoch_ms =
                    Some(self.snapshot.observed_at_epoch_ms);
            }
        }
        self.snapshot.state = state;
        self.snapshot.ended_at_epoch_ms =
            Some(self.snapshot.observed_at_epoch_ms);
        Ok(())
    }
}

fn millis(duration: Duration) -> u64 {
    duration.as_millis().min(u128::from(u64::MAX)) as u64
}

fn record_outcome(
    stage: &mut DiscoveryStageProgress,
    outcome: DiscoveryProgressOutcome,
    count: u32,
) {
    let counter = match outcome {
        DiscoveryProgressOutcome::Finished => &mut stage.finished_activities,
        DiscoveryProgressOutcome::Failed => &mut stage.failed_activities,
        DiscoveryProgressOutcome::Cancelled => &mut stage.cancelled_activities,
        DiscoveryProgressOutcome::Interrupted => {
            &mut stage.interrupted_activities
        }
    };
    *counter = counter.saturating_add(count);
    stage.last_outcome = Some(outcome);
}

#[derive(Debug)]
pub(super) struct DiscoveryProgressRecorder {
    clock: AsyncMutex<ProgressClock>,
}

impl DiscoveryProgressRecorder {
    pub(super) fn new(
        request_id: Uuid,
        run_id: Uuid,
        execution: DiscoveryProgressExecution,
    ) -> Self {
        Self {
            clock: AsyncMutex::new(ProgressClock::new(
                request_id,
                run_id,
                execution,
                Instant::now(),
                Utc::now().timestamp_millis(),
            )),
        }
    }

    /// Serialize mutation and persistence together. A failed append does not
    /// advance the recorder and concurrent futures cannot publish stale state.
    async fn update<T>(
        &self,
        manager: &IntelligenceRunManager,
        mutate: impl FnOnce(&mut ProgressClock) -> Result<T>,
    ) -> Result<T> {
        let mut current = self.clock.lock().await;
        let mut next = current.clone();
        next.observe(Instant::now(), Utc::now().timestamp_millis());
        let result = mutate(&mut next)?;
        manager
            .append_event(
                next.snapshot.run_id,
                IntelligenceRunEventKind::StatusChanged,
                None,
                None,
                None,
                None,
                json!({"discovery_progress_v1":next.snapshot}),
                None,
            )
            .await?;
        *current = next;
        Ok(result)
    }

    pub(super) async fn queued(
        &self,
        manager: &IntelligenceRunManager,
    ) -> Result<()> {
        self.update(manager, |_| Ok(())).await
    }

    pub(super) async fn started(
        &self,
        manager: &IntelligenceRunManager,
    ) -> Result<()> {
        self.update(manager, |clock| {
            if clock.snapshot.state != DiscoveryProgressState::Queued {
                return Err(invalid("Discovery progress has already started"));
            }
            clock.snapshot.state = DiscoveryProgressState::Running;
            clock.snapshot.started_at_epoch_ms =
                Some(clock.snapshot.observed_at_epoch_ms);
            Ok(())
        })
        .await
    }

    pub(super) async fn begin(
        &self,
        manager: &IntelligenceRunManager,
        stage: DiscoveryProgressStage,
        activity: DiscoveryProgressActivity,
    ) -> Result<Uuid> {
        self.update(manager, |clock| clock.begin(stage, activity, None, false))
            .await
    }

    pub(super) async fn provider(
        &self,
        manager: &IntelligenceRunManager,
        stage: DiscoveryProgressStage,
        retry: Option<DiscoveryProgressRetry>,
    ) -> Result<Uuid> {
        self.update(manager, |clock| {
            clock.begin(
                stage,
                DiscoveryProgressActivity::ProviderRequest,
                retry,
                true,
            )
        })
        .await
    }

    pub(super) async fn end(
        &self,
        manager: &IntelligenceRunManager,
        activity_id: Uuid,
        outcome: DiscoveryProgressOutcome,
    ) -> Result<()> {
        self.update(manager, |clock| clock.end(activity_id, outcome))
            .await
    }

    /// A dispatched provider's result and usage receipt take precedence over
    /// this advisory append. Retain the measured closure locally if persistence
    /// fails so the next snapshot cannot keep charging a completed provider.
    /// Pre-dispatch progress/admission writes remain fallible gates.
    pub(super) async fn provider_finished(
        &self,
        manager: &IntelligenceRunManager,
        activity_id: Uuid,
        outcome: DiscoveryProgressOutcome,
    ) {
        let mut clock = self.clock.lock().await;
        clock.observe(Instant::now(), Utc::now().timestamp_millis());
        if clock.end(activity_id, outcome).is_err() {
            tracing::warn!(run_id = %clock.snapshot.run_id, "Discovery provider completion progress is not active");
            return;
        }
        if manager
            .append_event(
                clock.snapshot.run_id,
                IntelligenceRunEventKind::StatusChanged,
                None,
                None,
                None,
                None,
                json!({"discovery_progress_v1":clock.snapshot}),
                None,
            )
            .await
            .is_err()
        {
            tracing::warn!(run_id = %clock.snapshot.run_id, "Discovery provider completion progress unavailable; measured closure retained");
        }
    }

    /// Terminal snapshot joins the existing completed/failed/cancelled event.
    /// Operation readback also reconciles terminal DB facts if that append fails.
    pub(super) async fn terminal(
        &self,
        state: DiscoveryProgressState,
    ) -> Result<DiscoveryRuntimeProgress> {
        let mut clock = self.clock.lock().await;
        clock.observe(Instant::now(), Utc::now().timestamp_millis());
        clock.finish(state)?;
        Ok(clock.snapshot.clone())
    }
}

pub(super) fn outcome<T>(result: &Result<T>) -> DiscoveryProgressOutcome {
    match result {
        Ok(_) => DiscoveryProgressOutcome::Finished,
        Err(MediaError::Cancelled(_)) => DiscoveryProgressOutcome::Cancelled,
        Err(_) => DiscoveryProgressOutcome::Failed,
    }
}

#[cfg(test)]
#[path = "runtime_progress_tests.rs"]
mod tests;
