//! Playback of an unfinished capture has no catalogue target yet. Only a
//! player observation can supply a position. Downloading a segment often
//! means prefetching it, and the length of the capture is still changing.
use super::{Service, catalogue, wire::Status};
use ferrex_core::{
    api::types::MarkSystemCollectionsStaleRequest,
    database::repositories::watch_status::PostgresWatchStatusRepository,
    domain::users::rbac::permissions::MEDIA_STREAM,
};
use parking_lot::Mutex;
use std::collections::HashMap;
use tokio::sync::Notify;
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Positions {
    pending: Mutex<HashMap<Uuid, u64>>,
    pub wake: Notify,
}

impl Positions {
    pub fn observe(&self, id: Uuid, at: u64, length: u64) {
        // Ignore initial and out-of-window clocks. A client clock can
        // differ from the segment sum by a fraction of a second.
        if at == 0 || length == 0 || at > length.saturating_add(1000) {
            return;
        }
        self.pending.lock().insert(id, at.min(length));
        self.wake.notify_one();
    }
}

#[derive(Clone, Copy)]
struct Report {
    id: Uuid,
    owner: Uuid,
    file: Uuid,
    position_ms: u64,
    duration_ms: u64,
    checkpointed: bool,
}

struct Handoff {
    last: u64,
    revision: Option<u64>,
    retries: u8,
}

impl Handoff {
    const NEW: Self = Self {
        last: 0,
        revision: Some(0),
        retries: 0,
    };
}

impl Service {
    /// Coalesce observations independently of tuner admission. Save a
    /// pending position alongside the unfinished recording so that a
    /// restart doesn't imply starting the programme again.
    async fn take_positions(
        &self,
        handed_off: &[Uuid],
    ) -> anyhow::Result<Vec<Report>> {
        let mut state = self.schedule.lock().await;
        let batch = self.positions.pending.lock().clone();
        let mut next = state.ledger.clone();
        // Keep the last on-air sample durable until the watch transaction
        // settles. Replaying after a crash is safe because the ordinary
        // revision has already advanced if that transaction committed.
        for id in handed_off {
            if let Some(job) = next.jobs.get_mut(id) {
                job.played_ms = None;
            }
        }
        for (&id, &at) in &batch {
            if let Some(job) = next.jobs.get_mut(&id)
                && matches!(
                    job.detail.status,
                    Status::Recording | Status::Finalizing
                )
            {
                job.played_ms = Some(at);
            }
        }
        let mut ready = Vec::new();
        for job in next.jobs.values() {
            if job.finished()
                && let Some(media) = job.detail.media
                && let Some(position_ms) =
                    batch.get(&job.detail.id).copied().or(job.played_ms)
            {
                ready.push(Report {
                    owner: job.owner,
                    id: job.detail.id,
                    file: media.file,
                    position_ms,
                    duration_ms: job.detail.duration_ms,
                    checkpointed: job.played_ms.is_some(),
                });
            }
        }
        catalogue::commit(
            &self.pool,
            &self.engine.disk,
            &mut state,
            next,
            None,
        )
        .await?;
        // A seek or a final close may have arrived during the write.
        self.positions
            .pending
            .lock()
            .retain(|id, ms| batch.get(id) != Some(ms));
        Ok(ready)
    }

    async fn resume_published(
        &self,
        report: Report,
        previous: u64,
    ) -> anyhow::Result<Option<u64>> {
        let Report {
            owner,
            file,
            position_ms,
            duration_ms,
            ..
        } = report;
        if !self
            .work
            .rbac
            .get_user_permissions(owner)
            .await?
            .allows(MEDIA_STREAM)
            || duration_ms == 0
        {
            return Ok(None);
        }
        let corpus = self.work.content_access.resolve_corpus(owner).await?;
        let written = PostgresWatchStatusRepository::new(self.pool.clone())
            .continue_recording(
                &corpus,
                file,
                position_ms.min(duration_ms),
                duration_ms,
                previous,
            )
            .await?;
        if written.is_some()
            && let Err(error) = self
                .work
                .collections
                .mark_system_collections_stale(
                    MarkSystemCollectionsStaleRequest::watch_state(owner, None),
                )
                .await
        {
            // The watch transaction already committed. Keep its revision
            // so that later reports from this screen can still advance it.
            tracing::warn!(
                ?error,
                "Could not invalidate collections after recording playback"
            );
        }
        Ok(written)
    }

    /// One writer per recorder. Never hold a schedule or screen lock
    /// across a watch update. A newer library viewing wins, even if the old
    /// player is still paused and sending renewals.
    pub(super) async fn save_positions(&self) {
        let mut written = HashMap::new();
        let mut handed_off = Vec::new();
        loop {
            let ready = match self.take_positions(&handed_off).await {
                Ok(batch) => batch,
                Err(error) => {
                    tracing::warn!(
                        ?error,
                        "Could not checkpoint growing playback"
                    );
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    continue;
                }
            };
            handed_off.clear();
            let mut retry = false;
            for report in ready {
                let handoff = written.entry(report.id).or_insert(Handoff::NEW);
                if handoff.last != report.position_ms
                    && let Some(previous) = handoff.revision
                {
                    match self.resume_published(report, previous).await {
                        Ok(next) => handoff.revision = next,
                        Err(error) if handoff.retries < 2 => {
                            // The player may already be closed. Keep the
                            // durable observation and retry the same revision
                            // unless a newer observation arrived meanwhile.
                            tracing::debug!(
                                ?error,
                                "Retrying recording playback update"
                            );
                            self.positions
                                .pending
                                .lock()
                                .entry(report.id)
                                .or_insert(report.position_ms);
                            handoff.retries += 1;
                            retry = true;
                            continue;
                        }
                        Err(error) => tracing::warn!(
                            ?error,
                            "Could not carry playback into the recording"
                        ),
                    }
                    handoff.last = report.position_ms;
                    handoff.retries = 0;
                }
                if report.checkpointed {
                    handed_off.push(report.id);
                }
            }
            written.retain(|id, _| {
                self.screens.using(*id)
                    || self.positions.pending.lock().contains_key(id)
            });
            if retry {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            } else if handed_off.is_empty() {
                self.positions.wake.notified().await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_rewind_wins_over_prefetch_and_impossible_decoder_times() {
        let p = Positions::default();
        let id = Uuid::new_v4();
        p.observe(id, 0, 1_000);
        p.observe(id, 1, 0);
        p.observe(id, u64::MAX, 1_000);
        assert!(p.pending.lock().is_empty());
        p.observe(id, 65_040, 65_000);
        assert_eq!(p.pending.lock()[&id], 65_000);
        p.observe(id, 34_000, 67_000);
        p.observe(id, 99_000, 72_000);
        assert_eq!(p.pending.lock()[&id], 34_000);
    }
}
