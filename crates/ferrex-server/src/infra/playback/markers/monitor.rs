//! Single-worker telemetry. Do not keep a viewer, path or title here.
//! A database lease on its own is not evidence that work is still running.
use super::{MarkerJob, MarkerStage, MarkerWorker};
use ferrex_core::database::repositories::playback_markers::MarkerActivity;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::sync::Notify;

#[derive(Debug, Default)]
pub(crate) struct Monitor {
    state: Mutex<Option<Observation>>,
    pub(crate) wake: Notify,
}

struct Observation {
    seen: Instant,
    worker: MarkerWorker,
    current: Option<(Instant, MarkerActivity)>,
}

impl std::fmt::Debug for Observation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Observation")
            .field("worker", &self.worker)
            .finish_non_exhaustive()
    }
}

impl Monitor {
    fn update(&self, change: impl FnOnce(&mut Option<Observation>)) {
        change(&mut self.state.lock().unwrap_or_else(|e| e.into_inner()));
    }

    pub(super) fn waiting(&self, worker: MarkerWorker) {
        self.update(|slot| {
            *slot = Some(Observation {
                worker,
                seen: Instant::now(),
                current: None,
            })
        });
    }

    pub(super) fn start(&self, job: &MarkerJob) {
        let now = Instant::now();
        self.update(|slot| {
            *slot = Some(Observation {
                worker: MarkerWorker::Ready,
                seen: now,
                current: Some((
                    now,
                    MarkerActivity {
                        library: job.library,
                        file: job.file,
                        token: job.token(),
                        stage: MarkerStage::Reading,
                        elapsed_secs: 0,
                    },
                )),
            })
        });
    }

    pub(super) fn advance(&self, stage: Option<MarkerStage>) {
        self.update(|slot| {
            if let Some(obs) = slot {
                obs.seen = Instant::now();
                if let Some((_, a)) = &mut obs.current
                    && let Some(next) = stage
                {
                    a.stage = next;
                }
            }
        });
    }

    pub(crate) fn snapshot(&self) -> (MarkerWorker, Option<MarkerActivity>) {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // The worker wakes every 5–10s. One lease renewal can take 30s.
        let Some(obs) = guard
            .as_ref()
            .filter(|o| o.seen.elapsed() < Duration::from_secs(60))
        else {
            return (MarkerWorker::Offline, None);
        };
        (
            obs.worker,
            obs.current.map(|(start, mut current)| {
                current.elapsed_secs = start.elapsed().as_secs();
                current
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_dead_worker_cannot_retain_a_live_status() {
        let monitor = Monitor::default();
        assert_eq!(monitor.snapshot().0, MarkerWorker::Offline);
        monitor.waiting(MarkerWorker::Playback);
        assert_eq!(monitor.snapshot().0, MarkerWorker::Playback);
        monitor.update(|state| {
            state.as_mut().unwrap().seen -= Duration::from_secs(61)
        });
        assert_eq!(monitor.snapshot().0, MarkerWorker::Offline);
        monitor.waiting(MarkerWorker::Ready);
        assert_eq!(monitor.snapshot().0, MarkerWorker::Ready);
    }
}
