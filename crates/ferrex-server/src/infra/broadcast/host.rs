//! One supervisor accepts reviewed changes between recording cycles. Readers
//! hold the current generation for the whole request, including authorisation.
use super::{
    Service, Settings, catalogue, disk::Disk, tuner::Engine, wire::Status,
};
use crate::infra::{
    app_state::AppState,
    demo_mode,
    errors::{AppError, AppResult},
};
use chrono::Utc;
use std::sync::{Arc, OnceLock};
use tokio::{
    sync::{RwLock, RwLockReadGuard, mpsc, oneshot},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub(crate) struct Host {
    current: RwLock<Option<Arc<Service>>>,
    control: OnceLock<Control>,
}

struct Control {
    requests: mpsc::Sender<Activation>,
    stop: CancellationToken,
}

pub(super) struct Activation {
    revision: String,
    answer: oneshot::Sender<AppResult<()>>,
}

fn unavailable() -> AppError {
    AppError::conflict(
        "The recorder is busy. Refresh Live TV settings and try again.",
    )
}

fn active_recording() -> AppError {
    AppError::conflict(
        "A recording is active or starts within four minutes. Apply changes after it finishes.",
    )
}

impl Host {
    pub(crate) async fn get(&self) -> Option<RwLockReadGuard<'_, Service>> {
        RwLockReadGuard::try_map(self.current.read().await, Option::as_deref)
            .ok()
    }
    pub(crate) async fn activate(&self, revision: String) -> AppResult<()> {
        let (answer, result) = oneshot::channel();
        self.control
            .get()
            .filter(|c| !c.stop.is_cancelled())
            .ok_or_else(unavailable)?
            .requests
            .try_send(Activation { revision, answer })
            .map_err(|_| unavailable())?;
        result.await.map_err(|_| unavailable())?
    }

    /// The server reset removes the entire recording ledger. Drain outstanding
    /// HTTP requests, then fence the capture clock, cleanup and guide writers
    /// across that transaction. A refused reset keeps the old recorder alive.
    pub(crate) async fn during_reset(
        &self,
        empty: impl Future<Output = anyhow::Result<()>>,
    ) -> anyhow::Result<()> {
        let mut current = self.current.write().await;
        let schedule = match current.as_ref() {
            Some(live) => Some(live.schedule.lock().await),
            None => None,
        };
        empty.await?;
        if let Some(control) = self.control.get() {
            control.stop.cancel();
        }
        drop(schedule);
        current.take();
        Ok(())
    }
}

pub(super) struct Supervisor {
    state: AppState,
    stop: CancellationToken,
    pub(super) changes: mpsc::Receiver<Activation>,
}

pub async fn start(
    state: &AppState,
    stop: CancellationToken,
) -> Option<JoinHandle<()>> {
    if demo_mode::is_demo_mode(state) {
        return None;
    }
    let mut current = state.broadcast.current.write().await;
    let (sender, changes) = mpsc::channel(1);
    // Keep a child so a successful database reset can stop just the
    // recorder while the server finishes its other shutdown work.
    let stop = stop.child_token();
    state
        .broadcast
        .control
        .set(Control {
            requests: sender,
            stop: stop.clone(),
        })
        .ok()?;
    let host = Supervisor {
        state: state.clone(),
        stop,
        changes,
    };
    let first = match Settings::load(state.settings_store().home()) {
        Ok(Some(config)) => host.open(config, None).await.ok(),
        Ok(None) => None,
        Err(_) => {
            tracing::error!("Check live-tv.toml. Broadcasts are disabled.");
            None
        }
    };
    if first.is_none() {
        host.close_libraries().await;
    }
    *current = first;
    drop(current);
    Some(tokio::spawn(host.run()))
}

impl Supervisor {
    async fn close_libraries(&self) {
        if let Err(e) =
            catalogue::configure(self.state.postgres().pool(), None).await
        {
            tracing::error!(error=?e,"Could not close managed recording library access");
        }
    }

    async fn run(mut self) {
        while !self.stop.is_cancelled() {
            let live = self.state.broadcast.current.read().await.clone();
            if let Some(live) = live {
                live.run(&mut self).await;
            } else {
                tokio::select! {
                    _=self.stop.cancelled()=>break,
                    Some(change)=self.changes.recv()=>{self.apply(change,false).await;}
                }
            }
        }
        self.state.broadcast.current.write().await.take();
    }

    pub(super) async fn apply(&self, change: Activation, busy: bool) -> bool {
        if change.answer.is_closed() {
            return false;
        }
        let result = if busy {
            Err(active_recording())
        } else {
            self.install(change.revision).await
        };
        let replaced = matches!(result, Ok(true));
        let _ = change.answer.send(result.map(|_| ()));
        replaced
    }

    async fn install(&self, revision: String) -> AppResult<bool> {
        // Do not let an operator request stall the capture clock behind an
        // in-flight decoder or slow connection.
        let mut active = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            self.state.broadcast.current.write(),
        )
        .await
        .map_err(|_| unavailable())?;
        let home = self.state.settings_store().home().to_owned();
        let config = tokio::task::spawn_blocking(move || Settings::load(&home))
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
            .filter(|c| c.revision == revision)
            .ok_or_else(|| {
                AppError::conflict(
                    "The settings changed. Refresh before applying them.",
                )
            })?;
        if self.stop.is_cancelled() {
            return Err(unavailable());
        }
        let live = if let Some(old) = active.as_ref() {
            if old.config.revision == revision {
                return Ok(false);
            }
            let state = old.schedule.lock().await;
            // The longest initial directory refresh can last 210 seconds.
            // Guard viable reservations. A conflict may be precisely what
            // the operator is fixing, e.g. the reserve exceeds disk space.
            let now = Utc::now().timestamp();
            if state.ledger.jobs.values().any(|j| {
                matches!(
                    j.detail.status,
                    Status::Recording | Status::Finalizing
                ) || (j.detail.status == Status::Upcoming
                    && old.source(j.source).is_some_and(|s| !s.recordings_only)
                    && j.detail.start <= now + 240
                    && j.detail.end > now)
            }) {
                return Err(active_recording());
            }
            let disk = old.engine.disk.clone();
            let policy = config.storage.clone();
            let disk = tokio::task::spawn_blocking(move || disk.with_policy(policy))
                .await
                .ok()
                .flatten()
                .ok_or_else(|| {
                    AppError::conflict(
                        "Check the mount and ownership marker. Restart the server to change disks.",
                    )
                })?;
            let next = self.open(config, Some(disk)).await?;
            // Freeze reconciliation until the old refreshers can see cancellation.
            old.engine.stop.cancel();
            next
        } else {
            match self.open(config, None).await {
                Ok(next) => next,
                Err(e) => {
                    self.close_libraries().await;
                    return Err(e);
                }
            }
        };
        *active = Some(live);
        Ok(true)
    }

    async fn open(
        &self,
        config: Settings,
        disk: Option<Disk>,
    ) -> AppResult<Arc<Service>> {
        Service::init(&self.state, config, disk, self.stop.child_token())
            .await
            .map_err(|e| {
                tracing::error!(error = ?e, "The recorder could not start");
                AppError::bad_request(
                    "Check the recording folder, permissions, free space and server log.",
                )
            })
    }
}

impl Service {
    async fn init(
        state: &AppState,
        config: Settings,
        mounted: Option<Disk>,
        stop: CancellationToken,
    ) -> anyhow::Result<Arc<Service>> {
        let pool = state.postgres().pool().clone();
        let work = state.unit_of_work();
        let ffmpeg = state.config().ffmpeg.ffmpeg_path.clone().into();
        let inspector = state.inspector().clone();
        let accounts = super::xtream::accounts(state);
        let mut snapshot = catalogue::configure(&pool, Some(&config)).await?;
        let disk = if let Some(disk) = mounted {
            disk
        } else {
            let server = catalogue::server_id(&pool).await?;
            let policy = config.storage.clone();
            let paths = work
                .libraries
                .list_libraries()
                .await?
                .into_iter()
                .flat_map(|library| library.paths);
            let has_files = snapshot
                .ledger
                .jobs
                .values()
                .any(|job| job.detail.bytes > 0)
                || !snapshot.ledger.pending_purge.is_empty();
            let disk = tokio::task::spawn_blocking(move || {
                Disk::mount(policy, server, paths, has_files)
            })
            .await??;
            let mut resumed = snapshot.ledger.clone();
            resumed.recover(Utc::now().timestamp());
            catalogue::commit(&pool, &disk, &mut snapshot, resumed, None)
                .await?;
            disk
        };
        let engine = Arc::new(Engine {
            disk,
            accounts,
            ffmpeg,
            stop,
        });
        Ok(Arc::new(Self {
            config,
            pool,
            work,
            engine,
            inspector,
            playbacks: state.playbacks().clone(),
            schedule: tokio::sync::Mutex::new(snapshot),
            lineups: Default::default(),
            status: Default::default(),
            screens: Default::default(),
            positions: Default::default(),
            growing: Default::default(),
            hub: Default::default(),
            requests: Default::default(),
            wake: Default::default(),
            searches: Arc::new(tokio::sync::Semaphore::new(2)),
            imports: Arc::new(tokio::sync::Semaphore::new(2)),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn refused_reset_resumes_control_and_committed_reset_fences_it() {
        let host = Host::default();
        let outer = CancellationToken::new();
        let stop = outer.child_token();
        let (requests, mut calls) = mpsc::channel(1);
        assert!(
            host.control
                .set(Control {
                    requests,
                    stop: stop.clone()
                })
                .is_ok()
        );
        let read = host.current.read().await;
        let mut reached = false;
        let reset = host.during_reset(async {
            reached = true;
            Ok(())
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(50), reset)
                .await
                .is_err()
        );
        assert!(!reached);
        drop(read);
        assert!(
            host.during_reset(async { anyhow::bail!("database refused") })
                .await
                .is_err()
        );
        assert!(!stop.is_cancelled());
        let (result, ()) = tokio::join!(host.activate("abc".into()), async {
            let request = calls.recv().await.unwrap();
            assert_eq!(request.revision, "abc");
            assert!(request.answer.send(Ok(())).is_ok());
        });
        result.unwrap();
        host.during_reset(async { Ok(()) }).await.unwrap();
        assert!(stop.is_cancelled());
        assert!(!outer.is_cancelled());
        assert!(
            tokio::time::timeout(
                Duration::from_secs(1),
                host.activate("def".into())
            )
            .await
            .unwrap()
            .is_err()
        );
        assert!(calls.try_recv().is_err());
    }
}
