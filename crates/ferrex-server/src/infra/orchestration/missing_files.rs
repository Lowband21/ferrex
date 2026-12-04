//! Periodic settling of media files that a scan found missing.

use std::sync::Arc;

use chrono::Utc;
use ferrex_core::domain::scan::orchestration::missing::MissingMediaSettler;
use tokio::task::JoinHandle;
use tokio::time::{Duration, MissedTickBehavior, interval, timeout};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

#[derive(Debug)]
pub(super) struct MissingFileSettlerHandle {
    token: CancellationToken,
    task: JoinHandle<()>,
}

impl MissingFileSettlerHandle {
    pub(super) async fn shutdown(self) {
        self.token.cancel();
        match timeout(Duration::from_secs(5), self.task).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                warn!(error = %err, "missing file settler failed during shutdown")
            }
            Err(_) => warn!("missing file settler timed out during shutdown"),
        }
    }
}

pub(super) fn spawn_missing_file_settler(
    settler: Arc<MissingMediaSettler>,
    interval_ms: u64,
) -> MissingFileSettlerHandle {
    let token = CancellationToken::new();
    let cancelled = token.clone();
    let task = tokio::spawn(async move {
        let mut ticker =
            interval(Duration::from_millis(interval_ms.max(1_000)));
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = cancelled.cancelled() => break,
                _ = ticker.tick() => match settler.settle(Utc::now()).await {
                    Ok(settled) if settled.tombstoned + settled.returned > 0 => {
                        info!(
                            tombstoned = settled.tombstoned,
                            returned = settled.returned,
                            deferred = settled.deferred,
                            "settled missing media files"
                        );
                    }
                    Ok(settled) if settled.deferred > 0 => debug!(
                        deferred = settled.deferred,
                        "missing media files wait for an unreachable library root"
                    ),
                    Ok(_) => {}
                    Err(err) => {
                        warn!(error = %err, "settling missing media files failed")
                    }
                },
            }
        }
    });
    MissingFileSettlerHandle { token, task }
}
