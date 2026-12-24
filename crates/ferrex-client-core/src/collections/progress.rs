//! The collection builder shows observations, never a predicted pipeline.
//! Desktop can advance a verified observation with monotonic time since
//! receipt. Polling clients project at receipt, using the same server age.
use crate::feature::id;
use ferrex_api_types::api::types::semantic_discovery::{
    DiscoveryProgressOutcome as Outcome, DiscoveryProgressReadback,
    DiscoveryProgressStage as Stage, DiscoveryProgressState as State,
    DiscoveryRuntimeProgress, DiscoveryStageProgress,
};
use std::collections::HashSet;
use uuid::Uuid;

/// A single row in the three-stage progress strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuilderStage {
    /// Label in display order.
    pub title: String,
    /// Activity or outcome with its own measured duration.
    pub status: String,
    /// Retries and abnormal activity counts, when observed.
    pub details: Option<String>,
    /// False if this stage has never been reported.
    pub reported: bool,
    /// May be true for multiple stages at the same time.
    pub active: bool,
    /// Last recorded outcome was successful, with no activity remaining.
    pub finished: bool,
}

/// Display only. This cannot settle a run or authorize a write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuilderProgress {
    /// Monotonic within one request. Equal cursors may carry corrections.
    pub sequence: i32,
    /// Overall progress status, independent of whether the result is ready.
    pub state: String,
    /// Wall time, including queued time. Never a sum of stage times.
    pub total: String,
    /// Three ordered slots. An unreported stage has no duration.
    pub stages: Vec<BuilderStage>,
    /// A request to cancel is still awaiting confirmation.
    pub cancelling: bool,
}

fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    if ms > 0 && seconds == 0 {
        "<1s".into()
    } else if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    }
}

/// Validated measurements. The caller owns session and cursor checks.
#[derive(Debug)]
pub struct BuilderObservation {
    /// Durable event sequence.
    pub sequence: i32,
    /// Original measurement, unaffected by display interpolation.
    pub snapshot: DiscoveryRuntimeProgress,
    server_age_ms: Option<u64>,
}

impl BuilderObservation {
    /// Reject the entire advisory observation on mismatched identity, version,
    /// duplicate stages/activities, or contradictory terminal activity.
    pub fn admit(
        request: Uuid,
        run: Uuid,
        readback: &DiscoveryProgressReadback,
        running: bool,
    ) -> Option<Self> {
        let snapshot = &readback.snapshot;
        let mut stages = HashSet::new();
        let mut activities = HashSet::new();
        if request.is_nil()
            || run.is_nil()
            || readback.sequence < 0
            || snapshot.schema_version != 1
            || snapshot.request_id != request
            || snapshot.run_id != run
            || snapshot.stages.len() > 3
            || snapshot.stages.iter().any(|s| {
                !stages.insert(s.stage)
                    || (snapshot.state.is_terminal() && !s.active.is_empty())
                    || s.active.len() > 32
                    || s.active.iter().any(|a| {
                        a.activity_id.is_nil()
                            || !activities.insert(a.activity_id)
                    })
            })
            || activities.len() > 32
        {
            return None;
        }
        let server_age_ms = readback
            .server_observed_at_epoch_ms
            .filter(|_| {
                running
                    && snapshot.state == State::Running
                    && snapshot.timing_complete
            })
            .map(|server| {
                server.saturating_sub(snapshot.observed_at_epoch_ms).max(0)
                    as u64
            });
        Some(Self {
            sequence: readback.sequence,
            snapshot: snapshot.clone(),
            server_age_ms,
        })
    }

    /// Stop interpolation on loss of authority or connection.
    pub fn freeze(&mut self) {
        self.server_age_ms = None;
    }

    /// True only for a complete, running sample with an observed server clock.
    pub fn interpolating(&self) -> bool {
        self.server_age_ms.is_some()
    }

    fn age_ms(&self, since_receipt_ms: u64) -> u64 {
        self.server_age_ms
            .map_or(0, |age| age.saturating_add(since_receipt_ms))
    }

    /// Measured time plus any permitted display age.
    pub fn elapsed_ms(&self, since_receipt_ms: u64) -> u64 {
        self.snapshot
            .elapsed_ms
            .saturating_add(self.age_ms(since_receipt_ms))
    }

    /// Absent stages stay unreported.
    pub fn stage(&self, stage: Stage) -> Option<&DiscoveryStageProgress> {
        self.snapshot.stages.iter().find(|s| s.stage == stage)
    }

    /// Active intervals in one stage count once, including concurrent work.
    pub fn stage_elapsed_ms(
        &self,
        stage: &DiscoveryStageProgress,
        since_receipt_ms: u64,
    ) -> u64 {
        stage.elapsed_ms.saturating_add(
            if stage.active.is_empty() || !stage.timing_complete {
                0
            } else {
                self.age_ms(since_receipt_ms)
            },
        )
    }

    /// Format the three slots even while a server is silent.
    pub fn stages(
        sample: Option<&Self>,
        since_receipt_ms: u64,
    ) -> Vec<BuilderStage> {
        [
            (Stage::Interpretation, "Your idea"),
            (Stage::Evidence, "Library review"),
            (Stage::Picks, "Title selection"),
        ]
        .into_iter()
        .map(|(kind, title)| {
            let mut row = BuilderStage {
                title: title.into(),
                status: "Not reported".into(),
                details: None,
                reported: false,
                active: false,
                finished: false,
            };
            let Some((progress, stage)) =
                sample.and_then(|p| Some((p, p.stage(kind)?)))
            else {
                return row;
            };
            row.reported = true;
            row.active = !stage.active.is_empty();
            row.finished =
                !row.active && stage.last_outcome == Some(Outcome::Finished);
            let status = if row.active {
                if stage.active.iter().any(|a| a.waiting_for_provider) {
                    "Waiting for provider"
                } else {
                    "Active"
                }
            } else {
                match stage.last_outcome {
                    Some(Outcome::Finished) => "Finished",
                    Some(Outcome::Cancelled) => "Cancelled",
                    Some(Outcome::Interrupted) => "Interrupted",
                    Some(Outcome::Failed) => "Failed",
                    None => "Reported",
                }
            };
            row.status = format!(
                "{status} · {}{}",
                duration(progress.stage_elapsed_ms(stage, since_receipt_ms)),
                if stage.timing_complete {
                    ""
                } else {
                    " · incomplete"
                }
            );
            let mut facts = Vec::new();
            if stage.reported_retries > 0 {
                facts.push(format!("Retries: {}", stage.reported_retries));
            }
            if stage.failed_activities > 0 {
                facts.push(format!("Failed: {}", stage.failed_activities));
            }
            if stage.cancelled_activities > 0
                && stage.last_outcome != Some(Outcome::Cancelled)
            {
                facts
                    .push(format!("Cancelled: {}", stage.cancelled_activities));
            }
            if stage.interrupted_activities > 0
                && stage.last_outcome != Some(Outcome::Interrupted)
            {
                facts.push(format!(
                    "Interrupted: {}",
                    stage.interrupted_activities
                ));
            }
            row.details = (!facts.is_empty()).then(|| facts.join(" · "));
            row
        })
        .collect()
    }

    /// Overall time and its precision.
    pub fn total(&self, since_receipt_ms: u64) -> String {
        let qualifier = if !self.snapshot.timing_complete {
            " · incomplete"
        } else if self.interpolating() {
            " elapsed"
        } else {
            " measured"
        };
        format!(
            "Total {}{qualifier}",
            duration(self.elapsed_ms(since_receipt_ms))
        )
    }

    /// Project at receipt. A subsequent poll supplies a fresh clock reading.
    pub fn at_receipt(&self) -> BuilderProgress {
        BuilderProgress {
            sequence: self.sequence,
            state: match self.snapshot.state {
                State::Queued => "Queued",
                State::Running => "Building collection",
                State::Finished => "Finished",
                State::Cancelled => "Cancelled",
                State::Failed => "Failed",
                State::Interrupted => "Interrupted",
            }
            .into(),
            total: self.total(0),
            stages: Self::stages(Some(self), 0),
            cancelling: self.snapshot.cancel_requested_at_epoch_ms.is_some()
                && !self.snapshot.state.is_terminal(),
        }
    }
}

/// For hosts with their own operation decoder. Accept only the optional
/// progress object. Failure never invalidates an otherwise usable operation.
pub fn decode_builder_progress(
    request_id: &str,
    run_id: &str,
    running: bool,
    body: &[u8],
) -> Option<BuilderProgress> {
    if body.len() > 64 * 1024 {
        return None;
    }
    let readback = serde_json::from_slice(body).ok()?;
    Some(
        BuilderObservation::admit(
            id(request_id).ok()?,
            id(run_id).ok()?,
            &readback,
            running,
        )?
        .at_receipt(),
    )
}
