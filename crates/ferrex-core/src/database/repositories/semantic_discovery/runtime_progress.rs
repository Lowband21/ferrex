//! Owner/request/run-bound runtime readback from the existing durable event log.
use super::*;
use sqlx::Row;

impl SemanticDiscoveryRepository {
    pub(super) async fn runtime_progress(
        &self,
        corpus: &AuthorizedCorpus,
        proposal_id: Uuid,
        request_id: Uuid,
        run_id: Uuid,
    ) -> Result<Option<DiscoveryProgressReadback>> {
        // The latest snapshot is bounded independently of event history. Keep
        // all authority fences here even though operation_for_proposal has
        // already authorized the record. No caller chooses a different run.
        let row = sqlx::query(
            r#"SELECT e.sequence, e.payload->'discovery_progress_v1' AS snapshot,
                      d.status, r.finished_at,
                      r.metadata->'discovery_interrupted_at_epoch_ms' AS interrupted_at,
                      cancel.requested_at, clock_timestamp() AS read_at
               FROM semantic_discovery_runs d
               JOIN intelligence_runs r ON r.id=d.run_id AND r.user_id=d.owner_id
               JOIN LATERAL (
                   SELECT sequence, payload FROM intelligence_run_events
                   WHERE run_id=d.run_id AND payload ? 'discovery_progress_v1'
                   ORDER BY sequence DESC LIMIT 1
               ) e ON true
               LEFT JOIN LATERAL (
                   SELECT created_at AS requested_at FROM intelligence_run_events
                   WHERE run_id=d.run_id AND event_kind='cancel_requested'
                   ORDER BY sequence LIMIT 1
               ) cancel ON true
               WHERE d.id=$1 AND d.owner_id=$2 AND d.server_id=$3
                 AND d.request_id=$4 AND d.run_id=$5"#,
        )
        .bind(proposal_id)
        .bind(corpus.account_id())
        .bind(corpus.server_id())
        .bind(request_id)
        .bind(run_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else { return Ok(None) };
        let value: serde_json::Value = row.try_get("snapshot")?;
        let Ok(mut snapshot) =
            serde_json::from_value::<DiscoveryRuntimeProgress>(value)
        else {
            return Ok(None);
        };
        if !valid_binding(&snapshot, request_id, run_id) {
            return Ok(None);
        }
        let requested_at: Option<chrono::DateTime<chrono::Utc>> =
            row.try_get("requested_at")?;
        snapshot.cancel_requested_at_epoch_ms =
            requested_at.map(|t| t.timestamp_millis());
        let interrupted_at: Option<serde_json::Value> =
            row.try_get("interrupted_at")?;
        let finished_at: Option<chrono::DateTime<chrono::Utc>> =
            row.try_get("finished_at")?;
        reconcile_terminal(
            &mut snapshot,
            row.try_get("status")?,
            finished_at.map(|t| t.timestamp_millis()),
            interrupted_at.as_ref().and_then(serde_json::Value::as_i64),
        );
        Ok(Some(DiscoveryProgressReadback {
            sequence: row.try_get("sequence")?,
            server_observed_at_epoch_ms: Some(
                row.try_get::<chrono::DateTime<chrono::Utc>, _>("read_at")?
                    .timestamp_millis(),
            ),
            snapshot,
        }))
    }
}

fn valid_binding(
    snapshot: &DiscoveryRuntimeProgress,
    request_id: Uuid,
    run_id: Uuid,
) -> bool {
    let mut stages = std::collections::HashSet::new();
    let mut activities = std::collections::HashSet::new();
    snapshot.schema_version == 1
        && snapshot.request_id == request_id
        && snapshot.run_id == run_id
        && snapshot.stages.len() <= 3
        && snapshot
            .stages
            .iter()
            .map(|s| s.active.len())
            .sum::<usize>()
            <= 32
        && snapshot.stages.iter().all(|s| {
            stages.insert(s.stage)
                && s.active.iter().all(|a| activities.insert(a.activity_id))
        })
}

/// A terminal row survives a crash between operation publication and event
/// append. Recover run truth without inventing missing stage completion or
/// active duration. In particular downtime is never charged to a stage.
fn reconcile_terminal(
    snapshot: &mut DiscoveryRuntimeProgress,
    status: &str,
    finished_at: Option<i64>,
    interrupted_at: Option<i64>,
) {
    if snapshot.state.is_terminal() {
        return;
    }
    let state = if interrupted_at.is_some() {
        DiscoveryProgressState::Interrupted
    } else {
        match status {
            "succeeded" => DiscoveryProgressState::Finished,
            "failed" => DiscoveryProgressState::Failed,
            "cancelled" => DiscoveryProgressState::Cancelled,
            _ => return,
        }
    };
    let ended_at = interrupted_at.or(finished_at);
    if let Some(ended_at) = ended_at {
        snapshot.elapsed_ms = snapshot
            .elapsed_ms
            .max(ended_at.saturating_sub(snapshot.queued_at_epoch_ms).max(0)
                as u64);
        snapshot.observed_at_epoch_ms = ended_at;
    }
    snapshot.ended_at_epoch_ms = ended_at;
    snapshot.state = state;
    snapshot.timing_complete = false;
    for stage in &mut snapshot.stages {
        if !stage.active.is_empty() {
            stage.interrupted_activities = stage
                .interrupted_activities
                .saturating_add(stage.active.len() as u32);
            stage.last_outcome = Some(DiscoveryProgressOutcome::Interrupted);
            stage.active.clear();
            stage.ended_at_epoch_ms = None;
            stage.timing_complete = false;
        }
    }
}

#[cfg(test)]
#[path = "runtime_progress_tests.rs"]
mod tests;
