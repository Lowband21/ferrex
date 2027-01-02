//! Compact, permission-scoped scan observations. Queue counts come from
//! PostgreSQL. Only a matching, unexpired token can add a local file name.
use super::*;
use crate::api::types::playback::markers::{
    MarkerActive, MarkerFailure, MarkerJobInfo, MarkerJobState, MarkerKind,
    MarkerRun, MarkerScope, MarkerStage, MarkerStatus, MarkerWorker,
};

/// Internal only. A lease token never crosses the admin API.
#[derive(Clone, Copy)]
pub struct MarkerActivity {
    pub library: Uuid,
    pub file: Uuid,
    pub token: Uuid,
    pub stage: MarkerStage,
    pub elapsed_secs: u64,
}

impl std::fmt::Debug for MarkerActivity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarkerActivity")
            .field("stage", &self.stage)
            .field("elapsed_secs", &self.elapsed_secs)
            .finish_non_exhaustive()
    }
}

fn kind(value: &str) -> Result<MarkerKind> {
    match value {
        "import" => Ok(MarkerKind::Import),
        "analyze" => Ok(MarkerKind::Analyze),
        "match" => Ok(MarkerKind::Match),
        "chapters" => Ok(MarkerKind::Chapters),
        _ => Err(invalid()),
    }
}

fn failure(reason: Option<&str>) -> Option<MarkerFailure> {
    match reason {
        None | Some("yielded" | "indexing") => None,
        Some(s) => Some(
            serde_json::from_value(Value::String(s.to_owned()))
                .unwrap_or(MarkerFailure::Unavailable),
        ),
    }
}

impl PlaybackMarkers {
    pub async fn status(
        &self,
        account: Uuid,
        library_id: Uuid,
        visible: &[Uuid],
        worker: MarkerWorker,
        activity: Option<MarkerActivity>,
    ) -> Result<MarkerStatus> {
        if visible.len() > 50 {
            return Err(invalid());
        }
        let rows = sqlx::query_file!(
            "src/database/repositories/playback_markers/status.sql",
            account,
            library_id
        )
        .fetch_all(&self.pool)
        .await?;
        let first = rows.first().ok_or_else(missing)?;
        let mut status = MarkerStatus {
            library_id,
            policy: policy(first.policy.clone())?,
            worker,
            active: None,
            opens_in_secs: first.opens_in.map(|v| v.max(0) as u64),
            waiting: 0,
            leased: 0,
            retrying: 0,
            indexing: 0,
            failed: 0,
            next_retry_secs: None,
            oldest_secs: None,
            example_issue: None,
            runs: Vec::new(),
            jobs: Vec::new(),
        };
        let mut transient = None;
        for r in rows {
            status.waiting += r.waiting as u64;
            status.leased += r.leased as u64;
            status.retrying += r.retrying as u64;
            status.indexing += r.indexing as u64;
            status.failed += r.failed as u64;
            if r.failed > 0 {
                status.example_issue = failure(r.terminal_issue.as_deref())
                    .or(Some(MarkerFailure::Interrupted));
            }
            if let Some(seconds) = r.retry_in {
                let delay = seconds.max(0) as u64;
                if status.next_retry_secs.is_none_or(|old| delay < old) {
                    status.next_retry_secs = Some(delay);
                    transient = failure(r.transient_issue.as_deref());
                }
            }
            if let Some(age) = r.age {
                status.oldest_secs = Some(
                    status.oldest_secs.unwrap_or(0).max(age.max(0) as u64),
                );
            }
            if let Some(work) = r.kind {
                status.runs.push(MarkerRun {
                    requested_at_us: r.requested_at_us.unwrap_or_default(),
                    scope: match r.priority {
                        1 => MarkerScope::Library,
                        2 => MarkerScope::Season,
                        3 => MarkerScope::File,
                        _ => return Err(invalid()),
                    },
                    kind: kind(&work)?,
                    total: r.total.unwrap_or_default() as u64,
                    completed: r.completed.unwrap_or_default() as u64,
                    pending: r.run_pending as u64,
                    failed: r.run_failed as u64,
                    elapsed_secs: r.run_age.unwrap_or_default().max(0) as u64,
                    carried_over: r.carried_over.unwrap_or_default(),
                });
            }
        }
        status.example_issue = status.example_issue.or(transient);
        let current = activity.filter(|a| a.library == library_id);
        if activity.is_some() && current.is_none() {
            status.worker = MarkerWorker::OtherWork;
        }
        let mut files = visible.to_vec();
        if let Some(a) = current {
            files.push(a.file);
        }
        if files.is_empty() || status.pending() + status.failed == 0 {
            return Ok(status);
        }
        let rows = sqlx::query_file!(
            "src/database/repositories/playback_markers/status_files.sql",
            account,
            library_id,
            &files,
            current.map(|a| a.token)
        )
        .fetch_all(&self.pool)
        .await?;
        for item in rows {
            if let Some(a) = current.filter(|a| a.file == item.file_id)
                && let Some(name) = item.working
            {
                status.active = Some(MarkerActive {
                    file_id: item.file_id,
                    name,
                    stage: a.stage,
                    elapsed_secs: a.elapsed_secs,
                });
            }
            let state = match item.state.as_str() {
                "waiting" => MarkerJobState::Waiting,
                "leased" => MarkerJobState::Leased,
                "retrying" => MarkerJobState::Retrying,
                "indexing" => MarkerJobState::Indexing,
                "failed" => MarkerJobState::Failed,
                _ => return Err(invalid()),
            };
            status.jobs.push(MarkerJobInfo {
                file_id: item.file_id,
                kind: kind(&item.kind)?,
                state,
                attempts: item.attempts.clamp(0, 4) as u8,
                issue: failure(item.failure.as_deref()).or_else(|| {
                    (state == MarkerJobState::Failed)
                        .then_some(MarkerFailure::Interrupted)
                }),
                delay_secs: item.delay as u64,
            });
        }
        Ok(status)
    }
}
