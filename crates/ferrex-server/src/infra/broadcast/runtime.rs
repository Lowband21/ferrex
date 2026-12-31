//! One server-owned recorder. Guide refreshes, tuning and final remuxing are
//! independent tasks, so a slow provider cannot hold another channel's clock.
use super::{
    Directory, Problem, Service, Source,
    capture::{Capture, Finished, finalize},
    catalogue::{self, Change},
    host::Supervisor,
    schedule::Job,
    service::{permitted, used},
    wire::Status,
};
use anyhow::Context;
use chrono::Utc;
use ferrex_core::domain::users::rbac::permissions::{
    LIBRARIES_UPDATE, MEDIA_STREAM,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::task::JoinHandle;
use uuid::Uuid;

#[derive(Default)]
struct Tasks {
    active: HashMap<Uuid, Capture>,
    finishing: HashMap<Uuid, JoinHandle<super::Result<Finished>>>,
    cleanup: Arc<tokio::sync::Notify>,
    checked: HashMap<Uuid, Instant>,
    retry_forecast: Option<Instant>,
}

impl Service {
    async fn read_source(&self, source: &Source) -> super::Result<Directory> {
        use tokio::time::{sleep, timeout};
        let accounts = &self.engine.accounts;
        let limit = Duration::from_secs(210);
        let list = timeout(limit, source.stations(accounts))
            .await
            .map_err(|_| Problem::Access)??;
        let listings = source.expects_guide(&list);
        let cold = listings && !self.lineups.read().contains_key(&source.id);
        let preview = cold.then(|| list.clone());
        let load = async {
            let permit = if listings {
                Some(
                    self.imports
                        .clone()
                        .acquire_owned()
                        .await
                        .map_err(|_| Problem::Access)?,
                )
            } else {
                None
            };
            timeout(limit, source.with_listings(list, accounts, permit))
                .await
                .map_err(|_| Problem::Access)?
        };
        tokio::pin!(load);
        if let Some(preview) = preview {
            // Cold start: a slow guide must not block an existing booking.
            // During later refreshes keep the last complete directory visible.
            tokio::select! {
                biased;
                directory=&mut load=>return directory,
                _=sleep(Duration::from_secs(1))=>{}
            }
            let ready = source.without_listings(preview).await?;
            self.status
                .write()
                .insert(source.id, (None, Some(Problem::LoadingGuide)));
            self.lineups.write().insert(source.id, Arc::new(ready));
            self.wake.notify_one();
        }
        load.await
    }

    async fn refresh(self: Arc<Self>, source: Source) {
        let cancel = &self.engine.stop;
        loop {
            let result = tokio::select! {
                _=cancel.cancelled()=>return,
                result=self.read_source(&source)=>result,
            };
            let now = Utc::now().timestamp();
            let mut individual = false;
            let interval = match result {
                Ok(mut directory) => {
                    let problem = directory.guide_problem;
                    if problem.is_some()
                        && let Some(old) = self.lineups.read().get(&source.id)
                    {
                        carry_over(&mut directory, old, now);
                    }
                    {
                        // Commands and the worker read the directory under this
                        // same schedule lock, so nothing can expand stale slots.
                        let mut state = self.schedule.lock().await;
                        if cancel.is_cancelled() {
                            return;
                        }
                        let mut next = state.ledger.clone();
                        next.reconcile(&directory, now);
                        if let Err(e) = catalogue::commit(
                            &self.pool,
                            &self.engine.disk,
                            &mut state,
                            next,
                            None,
                        )
                        .await
                        {
                            tracing::error!(error=?e,"Could not update the recording schedule from the guide");
                            self.status
                                .write()
                                .entry(source.id)
                                .or_default()
                                .1 = Some(Problem::Storage);
                            drop(state);
                            tokio::select! {
                                _ = cancel.cancelled() => return,
                                _ = tokio::time::sleep(Duration::from_secs(5)) => continue,
                            }
                        }
                        self.lineups
                            .write()
                            .insert(source.id, Arc::new(directory));
                    }
                    self.status.write().insert(source.id, (Some(now), problem));
                    individual = problem == Some(Problem::StationGuide);
                    if problem.is_some() && !individual {
                        60
                    } else {
                        source.refresh_seconds
                    }
                }
                Err(problem) => {
                    self.status.write().entry(source.id).or_default().1 =
                        Some(problem);
                    60
                }
            };
            self.wake.notify_one();
            if individual {
                self.individual_listings(
                    source.id,
                    Duration::from_secs(interval as u64),
                )
                .await;
                continue;
            }
            tokio::select! {
                _=cancel.cancelled()=>return,
                _=tokio::time::sleep(Duration::from_secs(interval as u64))=>{}
            }
        }
    }

    /// A long recording can leave tens of thousands of links to release.
    /// Never walk those directories on the scheduling task. No new growing
    /// player can be admitted after publication under the schedule lock.
    async fn release_journals(&self, wake: Arc<tokio::sync::Notify>) {
        let disk = &self.engine.disk;
        loop {
            let mut retry = false;
            match disk.journals().await {
                Ok(ids) => {
                    for id in ids {
                        let (bytes, permanent) = {
                            let state = self.schedule.lock().await;
                            let Some(job) =
                                state.ledger.jobs.get(&id).filter(|job| {
                                    job.finished()
                                        || job.recover_media.is_some()
                                })
                            else {
                                continue;
                            };
                            (job.detail.bytes, job.detail.permanent)
                        };
                        if self.screens.using(id)
                            || disk
                                .release_journal(id, bytes, permanent)
                                .await
                                .is_err()
                        {
                            retry = true;
                        }
                    }
                }
                Err(_) => retry = true,
            }
            tokio::select! {
                _ = wake.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(10)), if retry => {}
            }
        }
    }

    pub(super) async fn run(self: Arc<Self>, supervisor: &mut Supervisor) {
        let mut tasks = Tasks::default();
        let service = self.clone();
        let cleanup = tasks.cleanup.clone();
        let mut refresh = vec![tokio::spawn(async move {
            tokio::select! {
                _ = service.engine.stop.cancelled() => {}
                _ = service.release_journals(cleanup) => {}
                _ = service.save_positions() => {}
            }
        })];
        for source in self.config.sources.iter().filter(|s| !s.recordings_only)
        {
            refresh.push(tokio::spawn(self.clone().refresh(source.clone())));
        }
        let mut clock = tokio::time::interval(Duration::from_secs(1));
        clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut planned = None;
        loop {
            let dirty = tokio::select! {
                _ = self.engine.stop.cancelled() => break,
                Some(change) = supervisor.changes.recv() => {
                    let busy = !tasks.active.is_empty() || !tasks.finishing.is_empty();
                    if supervisor.apply(change, busy).await {
                        break;
                    }
                    continue;
                }
                _ = self.wake.notified() => true,
                _ = clock.tick() => false,
            };
            let now = Utc::now().timestamp();
            let plan = dirty
                || tasks.retry_forecast.is_some_and(|at| Instant::now() >= at)
                || planned
                    .is_none_or(|last: i64| !(0..30).contains(&(now - last)));
            self.screens.expire();
            if let Err(e) = self.tick(&mut tasks, plan, now).await {
                tracing::error!(error=?e,"Recording cycle failed. The next tick retries.");
            } else if plan {
                planned = Some(now);
            }
        }
        self.screens.clear();
        for (_, task) in tasks.finishing {
            task.abort();
        }
        for task in refresh {
            let _ = task.await;
        }
    }

    pub(super) async fn can_record(&self, id: Uuid, owner: Uuid) -> bool {
        let Some(source) = self.source(id) else {
            return false;
        };
        source.can_record(owner)
            && self.may_tune(source, owner).await
            && !matches!(self.capacity(source, 0).await, Err(Problem::Login))
            && self
                .work
                .content_access
                .resolve_corpus(owner)
                .await
                .is_ok_and(|c| permitted(source, &c))
            && self
                .work
                .rbac
                .get_user_permissions(owner)
                .await
                .is_ok_and(|p| p.allows(MEDIA_STREAM))
    }

    async fn begin(
        &self,
        job: &Job,
        tasks: &mut Tasks,
        wanted: &HashSet<Uuid>,
    ) -> super::Result<()> {
        let id = job.detail.id;
        if tasks.active.contains_key(&id) {
            return Ok(());
        }
        if !self.can_record(job.source, job.owner).await {
            return Err(Problem::Login);
        }
        let source = self.source(job.source).ok_or(Problem::Gone)?;
        let directory = self
            .lineups
            .read()
            .get(&job.source)
            .cloned()
            .ok_or(Problem::Gone)?;
        let channel = directory
            .channels
            .iter()
            .find(|c| c.station.id == job.detail.channel)
            .ok_or(Problem::Gone)?;
        let capacity = self.capacity(source, directory.streams).await?;
        let tap = self.hub.switch(
            &self.engine,
            source,
            channel,
            capacity,
            super::tuner::Consumer {
                id,
                owner: job.owner,
            },
            super::tuner::Use::Recording(wanted),
        )?;
        let capture = Capture::begin(&self.engine.disk, id, tap).await?;
        self.growing.write().insert(id, capture.window.clone());
        tasks.active.insert(id, capture);
        tasks.checked.insert(id, Instant::now());
        Ok(())
    }

    async fn tick(
        &self,
        tasks: &mut Tasks,
        plan: bool,
        now: i64,
    ) -> anyhow::Result<()> {
        let disk = &self.engine.disk;
        let finished = tasks
            .finishing
            .iter()
            .filter(|(_, t)| t.is_finished())
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in finished {
            let result = tasks
                .finishing
                .remove(&id)
                .expect("finished job")
                .await
                .unwrap_or(Err(Problem::Converter));
            self.finish(id, result, tasks).await?;
        }
        let limits = if plan {
            self.availability().await
        } else {
            Default::default()
        };
        let mut snapshot = self.schedule.lock().await;
        if self.engine.stop.is_cancelled() {
            return Ok(());
        }
        if !plan
            && tasks.active.is_empty()
            && !snapshot.ledger.jobs.values().any(|j| {
                (j.scheduled() && j.detail.start <= now)
                    || j.detail.status == Status::Finalizing
            })
        {
            return Ok(());
        }
        let mut next = snapshot.ledger.clone();
        let storage = disk.status(used(&next));
        // Defer the chosen episode, without expiring an extra sibling in
        // its place. Growing screens and normal playback have separate leases.
        let idle = |job: &Job| {
            !self.screens.using(job.detail.id)
                && job.detail.media.or(job.recover_media).is_none_or(|media| {
                    !self.playbacks.watching_file(media.file)
                })
        };
        if plan {
            self.plan(&mut next, &self.lineups.read(), &limits, now);
            // A busy permissions store can leave a revoked booking in the
            // forecast. Retry imminent conflicts before a short airing ends.
            // Admission still checks every grant, including after a retry.
            tasks.retry_forecast = (limits.incomplete
                && next.has_imminent_conflict(now))
            .then(|| Instant::now() + Duration::from_secs(3));
            let online = disk.mounted();
            next.recovery_windows(online.then_some(&self.config), now);
            let pressure = disk.pressure();
            let until = now + i64::from(disk.policy.trash_hours) * 3600;
            for id in
                next.expired(&disk.policy, storage.used, pressure, now, |id| {
                    online && self.source(id).is_some()
                })
            {
                if let Some(job) = next.jobs.get_mut(&id)
                    && idle(job)
                {
                    let _ = job.trash(until);
                }
            }
        }
        let mut left = storage.available;
        // Collect the outgoing tuner's last closed part before admitting the
        // next back-to-back slot. Shared windows are never removed here.
        let active = tasks.active.keys().copied().collect::<Vec<_>>();
        let handover = next
            .jobs
            .values()
            .filter(|j| {
                j.detail.status == Status::Upcoming
                    && j.detail.start <= now
                    && j.detail.end > now
                    && self.source(j.source).is_some_and(|s| s.share)
            })
            .map(|j| j.detail.channel)
            .collect::<HashSet<_>>();
        for id in active {
            let Some(job) = next.jobs.get_mut(&id) else {
                tasks.active.remove(&id);
                continue;
            };
            let capture = tasks.active.get_mut(&id).expect("active job");
            let before = job.detail.bytes;
            let result = capture
                .collect(job.detail.start, job.detail.end, left, async {
                    let Some(source) = self.source(job.source) else {
                        return false;
                    };
                    self.may_tune(source, job.owner).await
                })
                .await;
            let issue = capture.issue();
            {
                let window = capture.window.read();
                job.detail.bytes = window.bytes;
                job.detail.duration_ms = window.duration_ms;
                job.interrupted |= window.interrupted;
            }
            snapshot.observe(job);
            left = left.saturating_sub(job.detail.bytes.saturating_sub(before));
            if let Some(problem) = issue {
                job.detail.problem = Some(problem.to_string());
                if job.detail.bytes > 0 {
                    job.interrupted = true;
                }
            }
            let mut abort = result.is_err() || left == 0;
            if abort {
                job.detail.problem = Some(match result {
                    Err(Problem::Login) => {
                        "Recording permission was withdrawn".into()
                    }
                    Err(problem) => problem.to_string(),
                    Ok(()) => Problem::Storage.to_string(),
                });
                job.interrupted = true;
                job.detail.status = Status::Finalizing;
            }
            if tasks
                .checked
                .get(&id)
                .is_none_or(|t| t.elapsed() > Duration::from_secs(30))
            {
                if !self.can_record(job.source, job.owner).await {
                    abort = true;
                    job.detail.status = Status::Finalizing;
                    job.interrupted = true;
                    job.detail.problem =
                        Some("Recording permission was withdrawn".into());
                }
                tasks.checked.insert(id, Instant::now());
            }
            if now >= job.detail.end || job.detail.status == Status::Finalizing
            {
                job.detail.status = Status::Finalizing;
                if !abort
                    && !capture.drained(
                        &self.hub,
                        job.detail.end,
                        handover.contains(&job.detail.channel),
                    )
                {
                    continue;
                }
                job.interrupted |= capture.window.read().interrupted;
                tasks.active.remove(&id);
                tasks.checked.remove(&id);
            }
        }
        let mut due = next
            .jobs
            .values()
            .filter(|j| j.scheduled() && j.detail.start <= now)
            .map(|job| {
                (
                    std::cmp::Reverse(job.options.priority),
                    job.detail.start,
                    job.detail.id,
                )
            })
            .collect::<Vec<_>>();
        due.sort_unstable();
        for (_, _, id) in due {
            let job = next.jobs.get_mut(&id).expect("scheduled job");
            if job.detail.end <= now {
                if job.detail.bytes > 0 {
                    job.interrupted = true;
                    job.detail.status = Status::Finalizing;
                } else {
                    job.fail(job.detail.problem.clone().unwrap_or_else(|| {
                        "Missed the recording window".into()
                    }));
                }
                continue;
            }
            if job.detail.status == Status::Conflict {
                continue;
            }
            if left == 0 {
                job.detail.status = Status::Conflict;
                job.detail.problem = Some(Problem::Storage.to_string());
                continue;
            }
            match self.begin(job, tasks, &handover).await {
                Ok(()) => {
                    job.detail.status = Status::Recording;
                    job.detail.problem = None;
                }
                Err(problem) => {
                    job.detail.problem = Some(problem.to_string());
                    // A transient viewer or an occupied tuner may release the
                    // slot before the airing ends. Keep trying while possible.
                    if matches!(problem, Problem::Login | Problem::Gone) {
                        job.detail.status = Status::Conflict;
                        // A last-minute revocation may free a slot for another
                        // owner. Do not wait for the next 30-second sweep.
                        if matches!(problem, Problem::Login) {
                            tasks.retry_forecast =
                                Some(Instant::now() + Duration::from_secs(1));
                        }
                    }
                }
            }
        }
        catalogue::commit(&self.pool, disk, &mut snapshot, next, None).await?;
        for job in snapshot
            .ledger
            .jobs
            .values()
            .filter(|j| j.detail.status == Status::Finalizing)
        {
            let id = job.detail.id;
            if tasks.active.contains_key(&id) {
                continue;
            }
            if tasks.finishing.len() >= 2 {
                break;
            }
            tasks.finishing.entry(id).or_insert_with(|| {
                let engine = self.engine.clone();
                let inspector = self.inspector.clone();
                tokio::spawn(async move {
                    let mut done =
                        finalize(&engine.disk, &engine.ffmpeg, id).await?;
                    // Probe the finished container outside the schedule lock.
                    // Publication can fall back to the capture journal if the
                    // inspector cannot read this particular stream.
                    if let Ok(facts) =
                        inspector.look(&engine.disk.final_path(id)).await
                    {
                        if let Some(seconds) = facts
                            .duration
                            .filter(|s| *s > 0.0 && *s <= 36.0 * 3600.0)
                        {
                            done.duration_ms =
                                (seconds * 1000.0).round() as u64;
                        }
                        done.inspection = Some(facts);
                    }
                    Ok(done)
                })
            });
        }
        if plan {
            let expired = snapshot
                .ledger
                .jobs
                .iter()
                .filter(|(_, j)| {
                    j.detail.status == Status::Deleted
                        && !j.detail.permanent
                        && j.detail.recover_until.is_some_and(|t| t <= now)
                        && idle(j)
                })
                .map(|(id, _)| *id)
                .take(32)
                .collect::<Vec<_>>();
            for id in expired {
                if !disk.reclaimable(id).await {
                    tracing::warn!(
                        %id,
                        "Recording ownership could not be verified. Check retained media and the recording volume."
                    );
                    continue;
                }
                let mut updated = snapshot.ledger.clone();
                updated.forget(id, now);
                updated.pending_purge.insert(id);
                catalogue::commit(
                    &self.pool,
                    disk,
                    &mut snapshot,
                    updated,
                    Some(Change::Expire(id)),
                )
                .await?;
            }
            let mut updated = snapshot.ledger.clone();
            for id in &snapshot.ledger.pending_purge {
                if !snapshot.ledger.jobs.contains_key(id)
                    && disk.purge(*id).await.is_ok()
                {
                    updated.pending_purge.remove(id);
                }
            }
            catalogue::commit(&self.pool, disk, &mut snapshot, updated, None)
                .await?;
        }
        Ok(())
    }

    async fn finish(
        &self,
        id: Uuid,
        result: super::Result<Finished>,
        tasks: &mut Tasks,
    ) -> anyhow::Result<()> {
        let mut snapshot = self.schedule.lock().await;
        if self.engine.stop.is_cancelled() {
            return Ok(());
        }
        let mut next = snapshot.ledger.clone();
        let job = next
            .jobs
            .get_mut(&id)
            .context("Unknown finalizing recording")?;
        let mut action = None;
        match &result {
            Ok(done) => {
                job.detail.bytes = done.bytes;
                job.detail.duration_ms = done.duration_ms;
                if let Some(reason) =
                    done.shortfall(job.detail.start, job.detail.end)
                {
                    job.interrupted = true;
                    job.detail.problem.get_or_insert_with(|| reason.to_owned());
                }
                if job.interrupted {
                    job.detail.status = Status::Partial;
                    job.detail.problem.get_or_insert_with(|| {
                        "Part of the broadcast was unavailable".into()
                    });
                } else {
                    job.detail.status = Status::Completed;
                    job.detail.problem = None;
                }
                if done.omitted_subtitles {
                    job.detail.problem.get_or_insert_with(|| {
                        "Subtitles could not be saved in this recording.".into()
                    });
                }
                if let Some(target) = job.options.destination {
                    let allowed = self
                        .work
                        .rbac
                        .get_user_permissions(job.owner)
                        .await
                        .is_ok_and(|p| {
                            p.allows(MEDIA_STREAM)
                                && self.source(job.source).is_some_and(|s| {
                                    s.may_file(
                                        job.owner,
                                        target,
                                        p.allows(LIBRARIES_UPDATE),
                                    )
                                })
                        });
                    if !allowed {
                        job.options.destination = None;
                        job.detail.protected = true;
                        job.detail.problem = Some(
                            "Filing permission changed. Protected in Recordings.".into(),
                        );
                    }
                }
                action = Some(Change::Finish(id, done.inspection.as_ref()));
            }
            Err(problem) => {
                let message = job
                    .detail
                    .problem
                    .clone()
                    .unwrap_or_else(|| problem.to_string());
                job.fail(message);
            }
        }
        let committed = catalogue::commit(
            &self.pool,
            &self.engine.disk,
            &mut snapshot,
            next,
            action,
        )
        .await;
        self.growing.write().remove(&id);
        if let Err(error) = committed {
            let mut retry = snapshot.ledger.clone();
            if let Some(job) = retry.jobs.get_mut(&id) {
                job.detail.protected = true;
                job.fail("Captured data was kept. Check library access and retry publishing.");
            }
            catalogue::commit(
                &self.pool,
                &self.engine.disk,
                &mut snapshot,
                retry,
                None,
            )
            .await?;
            return Err(error);
        }
        if action.is_some() {
            self.screens.follow(&snapshot.ledger);
            self.positions.wake.notify_one();
            tasks.cleanup.notify_one();
        }
        self.wake.notify_one();
        Ok(())
    }
}

fn carry_over(fresh: &mut Directory, old: &Directory, now: i64) {
    let by_id = old
        .channels
        .iter()
        .map(|c| (c.station.id, c))
        .collect::<HashMap<_, _>>();
    for c in &mut fresh.channels {
        if let Some(previous) = by_id.get(&c.station.id) {
            c.station.programmes = previous
                .programmes(now - 3600, now + 21 * 86400)
                .cloned()
                .collect();
            c.keys = previous.keys.clone();
        }
    }
}
