//! One numerical job, one coalesced request per material target, one pending
//! candidate recipe and one result slot. Every full-size allocation has a lease.
use super::{
    Budget, DEFAULT_SEED, Pair, Source,
    store::{Commit, Hue, Preview, Publication, Restored, Store},
};
use ferrex_design::background::{
    self as kernel, CanonicalSource, MaterialJob, MaterialRecipe, Progress,
    StructureJob, StructureRecipe,
};
use iced::Subscription;
use std::{
    hash::{Hash, Hasher},
    num::NonZeroU16,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Selected,
    Candidate,
}
impl Target {
    fn index(self) -> usize {
        match self {
            Self::Selected => 0,
            Self::Candidate => 1,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fence {
    pub scope: Uuid,
    pub selection: u64,
    pub pattern: u64,
    pub hue: u64,
    pub structure: String,
    pub material: String,
}
#[derive(Debug, Clone)]
pub struct MaterialRequest {
    pub target: Target,
    pub fence: Fence,
    pub source: Arc<Source>,
    pub material: MaterialRecipe,
}
#[derive(Debug, Clone)]
pub struct PatternRequest {
    pub target: Target,
    pub fence: Fence,
    pub recipe: StructureRecipe,
    pub expected: Option<String>,
}
#[derive(Debug, Clone)]
pub enum Event {
    Restored {
        scope: Uuid,
        selection: Option<super::store::Selection>,
        source: Option<Arc<Source>>,
        pair: Option<Arc<Pair>>,
        hue: Hue,
        pending: Option<Commit>,
    },
    Source {
        target: Target,
        fence: Fence,
        source: Arc<Source>,
    },
    Material {
        target: Target,
        fence: Fence,
        pair: Arc<Pair>,
        cache_error: Option<String>,
    },
    Failed {
        target: Target,
        fence: Fence,
        error: String,
        structure_only: bool,
    },
    StartupFailed {
        scope: Uuid,
        error: String,
    },
    HueSaved {
        scope: Uuid,
        revision: u64,
        error: Option<String>,
    },
    Published {
        scope: Uuid,
        operation: Uuid,
        outcome: Publication,
    },
}
impl Event {
    pub fn scope(&self) -> Uuid {
        match self {
            Self::Source { fence, .. }
            | Self::Material { fence, .. }
            | Self::Failed { fence, .. } => fence.scope,
            Self::Restored { scope, .. }
            | Self::StartupFailed { scope, .. }
            | Self::HueSaved { scope, .. }
            | Self::Published { scope, .. } => *scope,
        }
    }
}
#[derive(Debug, Default)]
struct Pending {
    restore: bool,
    hue: Option<Hue>,
    commit: Option<(Commit, Preview)>,
    materials: [Option<MaterialRequest>; 2],
    desired: [Option<Fence>; 2],
    pattern: Option<PatternRequest>,
    recovery: Option<PatternRequest>,
}
#[derive(Debug, Default)]
pub struct Metrics {
    pub structure_starts: AtomicU64,
    pub material_starts: AtomicU64,
    pub cancelled: AtomicU64,
    pub completed: AtomicU64,
}
#[derive(Debug)]
struct Shared {
    pending: Mutex<Pending>,
    wake: Condvar,
    stop: AtomicBool,
    awaiting_ui: AtomicBool,
    scope: Uuid,
    budget: Budget,
    metrics: Arc<Metrics>,
    #[cfg(any(test, feature = "iced_tester"))]
    test_fault: Mutex<Option<super::store::Fault>>,
    #[cfg(any(test, feature = "iced_tester"))]
    hold_commits: AtomicBool,
}
#[derive(Debug)]
struct Lifetime(Arc<Shared>);
impl Drop for Lifetime {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Release);
        self.0.wake.notify_all();
    }
}
#[derive(Debug, Clone)]
pub struct Worker {
    lifetime: Arc<Lifetime>,
    receiver: Arc<tokio::sync::Mutex<mpsc::Receiver<Event>>>,
}
impl Worker {
    pub fn start(root: PathBuf, scope: Uuid) -> Self {
        let budget = Budget::default();
        let shared = Arc::new(Shared {
            pending: Mutex::new(Pending {
                restore: true,
                ..Pending::default()
            }),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
            awaiting_ui: AtomicBool::new(false),
            scope,
            budget: budget.clone(),
            metrics: Arc::new(Metrics::default()),
            #[cfg(any(test, feature = "iced_tester"))]
            test_fault: Mutex::new(None),
            #[cfg(any(test, feature = "iced_tester"))]
            hold_commits: AtomicBool::new(false),
        });
        let (sender, receiver) = mpsc::channel(1);
        let thread_shared = shared.clone();
        std::thread::Builder::new()
            .name("ferrex-background".into())
            .spawn(move || run(thread_shared, Store::new(root, budget), sender))
            .expect("background worker thread");
        Self {
            lifetime: Arc::new(Lifetime(shared)),
            receiver: Arc::new(tokio::sync::Mutex::new(receiver)),
        }
    }
    pub fn acknowledge(&self) {
        self.lifetime.0.awaiting_ui.store(false, Ordering::Release);
        self.lifetime.0.wake.notify_one();
    }
    pub fn budget(&self) -> &Budget {
        &self.lifetime.0.budget
    }
    pub fn metrics(&self) -> &Metrics {
        &self.lifetime.0.metrics
    }
    pub fn material(&self, request: MaterialRequest) {
        let mut pending = self.lifetime.0.pending.lock().unwrap();
        let index = request.target.index();
        pending.desired[index] = Some(request.fence.clone());
        pending.materials[index] = Some(request);
        self.lifetime.0.wake.notify_one();
    }
    pub fn pattern(&self, request: PatternRequest) {
        let mut pending = self.lifetime.0.pending.lock().unwrap();
        let index = request.target.index();
        pending.desired[index] = Some(request.fence.clone());
        pending.materials[index] = None;
        match request.target {
            Target::Candidate => pending.pattern = Some(request),
            Target::Selected => pending.recovery = Some(request),
        }
        self.lifetime.0.wake.notify_one();
    }
    pub fn cancel_candidate(&self) {
        let mut pending = self.lifetime.0.pending.lock().unwrap();
        pending.desired[1] = None;
        pending.materials[1] = None;
        pending.pattern = None;
        self.lifetime.0.wake.notify_one();
    }
    pub fn hue(&self, hue: Hue) {
        self.lifetime.0.pending.lock().unwrap().hue = Some(hue);
        self.lifetime.0.wake.notify_one();
    }
    pub fn commit(&self, commit: Commit, preview: Preview) {
        self.lifetime.0.pending.lock().unwrap().commit =
            Some((commit, preview));
        self.lifetime.0.wake.notify_one();
    }
    /// Controlled storage fault/dispatch gate for actual native filesystem trials.
    /// The feature is absent from the ordinary player package.
    #[cfg(any(test, feature = "iced_tester"))]
    pub fn testing_publication(
        &self,
        fault: Option<super::store::Fault>,
        hold: bool,
    ) {
        *self.lifetime.0.test_fault.lock().unwrap() = fault;
        self.lifetime.0.hold_commits.store(hold, Ordering::Release);
        self.lifetime.0.wake.notify_all();
    }
    pub fn subscription(&self) -> Subscription<Event> {
        #[derive(Clone)]
        struct Data {
            id: Uuid,
            receiver: Arc<tokio::sync::Mutex<mpsc::Receiver<Event>>>,
        }
        impl Hash for Data {
            fn hash<H: Hasher>(&self, state: &mut H) {
                self.id.hash(state);
            }
        }
        Subscription::run_with(
            Data {
                id: self.lifetime.0.scope,
                receiver: self.receiver.clone(),
            },
            |data| {
                futures::stream::unfold(
                    data.receiver.clone(),
                    |receiver| async move {
                        let event = receiver.lock().await.recv().await?;
                        Some((event, receiver))
                    },
                )
            },
        )
    }
    #[cfg(test)]
    pub(crate) async fn receive_without_ack(&self) -> Option<Event> {
        self.receiver.lock().await.recv().await
    }
    #[cfg(test)]
    pub async fn receive(&self) -> Option<Event> {
        let event = self.receiver.lock().await.recv().await;
        self.acknowledge();
        event
    }
}

enum Work {
    Restore,
    Hue(Hue),
    Commit((Commit, Preview)),
    Material(MaterialRequest),
    Pattern(PatternRequest),
}
fn run(shared: Arc<Shared>, mut store: Store, sender: mpsc::Sender<Event>) {
    loop {
        let work = {
            let mut pending = shared.pending.lock().unwrap();
            loop {
                if shared.stop.load(Ordering::Acquire) {
                    return;
                }
                if shared.awaiting_ui.load(Ordering::Acquire) {
                    pending = shared.wake.wait(pending).unwrap();
                    continue;
                }
                let next = if pending.restore {
                    pending.restore = false;
                    Some(Work::Restore)
                } else if let Some(commit) = pending.commit.take() {
                    Some(Work::Commit(commit))
                } else if let Some(hue) = pending.hue.take() {
                    Some(Work::Hue(hue))
                } else if let Some(material) = pending.materials[0].take() {
                    Some(Work::Material(material))
                } else if let Some(material) = pending.materials[1].take() {
                    Some(Work::Material(material))
                } else if let Some(recovery) = pending.recovery.take() {
                    Some(Work::Pattern(recovery))
                } else {
                    pending.pattern.take().map(Work::Pattern)
                };
                if let Some(next) = next {
                    break next;
                }
                pending = shared.wake.wait(pending).unwrap();
            }
        };
        let event = match work {
            Work::Restore => match restore(&shared, &store) {
                Ok(restored) => {
                    let Restored {
                        selection,
                        source,
                        pair,
                        hue,
                        pending: attempt,
                    } = restored;
                    if let Some(record) = &selection {
                        if source.is_none()
                            && record.structure.validate().is_ok()
                            && record.material.validate().is_ok()
                        {
                            let fence = Fence {
                                scope: shared.scope,
                                selection: record.revision,
                                pattern: 0,
                                hue: hue.revision,
                                structure: record
                                    .structure
                                    .identity_sha256()
                                    .unwrap(),
                                material: MaterialRecipe::new(hue.turn)
                                    .identity_sha256()
                                    .unwrap(),
                            };
                            let mut pending = shared.pending.lock().unwrap();
                            pending.desired[0] = Some(fence.clone());
                            pending.recovery = Some(PatternRequest {
                                target: Target::Selected,
                                fence,
                                recipe: record.structure.clone(),
                                expected: Some(record.transported.clone()),
                            });
                        }
                    }
                    Some(Event::Restored {
                        scope: shared.scope,
                        selection,
                        source,
                        pair,
                        hue,
                        pending: attempt,
                    })
                }
                Err(error) => Some(Event::StartupFailed {
                    scope: shared.scope,
                    error,
                }),
            },
            Work::Hue(hue) => Some(Event::HueSaved {
                scope: shared.scope,
                revision: hue.revision,
                error: store.save_hue(hue).err(),
            }),
            Work::Commit((intent, preview)) => {
                #[cfg(any(test, feature = "iced_tester"))]
                {
                    let mut pending = shared.pending.lock().unwrap();
                    while shared.hold_commits.load(Ordering::Acquire)
                        && !shared.stop.load(Ordering::Acquire)
                    {
                        pending = shared.wake.wait(pending).unwrap();
                    }
                    store.fault = *shared.test_fault.lock().unwrap();
                }
                Some(Event::Published {
                    scope: shared.scope,
                    operation: intent.operation,
                    outcome: store.commit_preview(&intent, &preview),
                })
            }
            Work::Material(request) => match material(&shared, &request) {
                Ok(Some(pair)) => {
                    let cache_error = if request.target == Target::Selected {
                        store
                            .cache(
                                request.fence.selection,
                                &request.source,
                                &pair,
                            )
                            .err()
                    } else {
                        None
                    };
                    shared.metrics.completed.fetch_add(1, Ordering::Relaxed);
                    Some(Event::Material {
                        target: request.target,
                        fence: request.fence,
                        pair,
                        cache_error,
                    })
                }
                Ok(None) => None,
                Err(error) => Some(Event::Failed {
                    target: request.target,
                    fence: request.fence,
                    error,
                    structure_only: false,
                }),
            },
            Work::Pattern(request) => match structure(&shared, &request) {
                Ok(Some(source)) => Some(Event::Source {
                    target: request.target,
                    fence: request.fence,
                    source,
                }),
                Ok(None) => None,
                Err(error) => Some(Event::Failed {
                    target: request.target,
                    fence: request.fence,
                    error,
                    structure_only: true,
                }),
            },
        };
        if let Some(event) = event {
            if matches!(event, Event::Source { .. } | Event::Material { .. }) {
                shared.awaiting_ui.store(true, Ordering::Release);
            }
            if !deliver(&shared, &sender, event) {
                return;
            }
        }
    }
}
fn deliver(
    shared: &Shared,
    sender: &mpsc::Sender<Event>,
    mut event: Event,
) -> bool {
    loop {
        if shared.stop.load(Ordering::Acquire) {
            return false;
        }
        match sender.try_send(event) {
            Ok(()) => return true,
            Err(mpsc::error::TrySendError::Full(value)) => {
                event = value;
                std::thread::park_timeout(Duration::from_millis(2));
            }
            Err(mpsc::error::TrySendError::Closed(_)) => return false,
        }
    }
}
fn restore(shared: &Shared, store: &Store) -> Result<Restored, String> {
    let mut restored = store.restore()?;
    if restored.selection.is_none() {
        restored.pair = Some(Pair::decode_default(&shared.budget)?);
        let recipe = StructureRecipe::new(DEFAULT_SEED);
        let lease = shared.budget.reserve(10 * 1024 * 1024)?;
        let mut job = StructureJob::new(&recipe, CanonicalSource::bundled())
            .map_err(|e| e.to_string())?;
        let started = Instant::now();
        loop {
            if shared.stop.load(Ordering::Acquire) {
                return Err("Background restore stopped".into());
            }
            if started.elapsed() > Duration::from_secs(20) {
                return Err("Background restore took too long".into());
            }
            if job
                .advance(NonZeroU16::new(1).unwrap())
                .map_err(|e| e.to_string())?
                == Progress::Complete
            {
                break;
            }
        }
        let pixels = job.finish().map_err(|e| e.to_string())?;
        let expected: serde_json::Value =
            serde_json::from_str(super::DEFAULT_MANIFEST)
                .map_err(|e| e.to_string())?;
        if expected["transported_sha256"].as_str() != Some(pixels.sha256()) {
            return Err("Default pattern digest mismatch".into());
        }
        let mut lease = lease;
        lease.shrink(kernel::RGBA_BYTES);
        restored.source = Some(Arc::new(Source {
            pixels,
            _lease: lease,
        }));
    }
    Ok(restored)
}
fn current(
    shared: &Shared,
    target: Target,
    fence: &Fence,
    structure_only: bool,
) -> bool {
    if shared.stop.load(Ordering::Acquire) {
        return false;
    }
    let pending = shared.pending.lock().unwrap();
    pending.desired[target.index()]
        .as_ref()
        .is_some_and(|desired| {
            desired.scope == fence.scope
                && desired.selection == fence.selection
                && desired.pattern == fence.pattern
                && desired.structure == fence.structure
                && (structure_only
                    || (desired.hue == fence.hue
                        && desired.material == fence.material))
        })
}
fn structure(
    shared: &Shared,
    request: &PatternRequest,
) -> Result<Option<Arc<Source>>, String> {
    if !current(shared, request.target, &request.fence, true) {
        return Ok(None);
    }
    let mut lease = shared.budget.reserve(10 * 1024 * 1024)?;
    let mut job =
        StructureJob::new(&request.recipe, CanonicalSource::bundled())
            .map_err(|e| e.to_string())?;
    shared
        .metrics
        .structure_starts
        .fetch_add(1, Ordering::Relaxed);
    let started = Instant::now();
    loop {
        if !current(shared, request.target, &request.fence, true) {
            shared.metrics.cancelled.fetch_add(1, Ordering::Relaxed);
            return Ok(None);
        }
        let interrupt = {
            let pending = shared.pending.lock().unwrap();
            pending.hue.is_some()
                || pending.commit.is_some()
                || pending.materials.iter().any(Option::is_some)
        };
        if interrupt {
            let mut pending = shared.pending.lock().unwrap();
            let slot = match request.target {
                Target::Selected => &mut pending.recovery,
                Target::Candidate => &mut pending.pattern,
            };
            if slot.is_none() {
                *slot = Some(request.clone());
            }
            shared.metrics.cancelled.fetch_add(1, Ordering::Relaxed);
            return Ok(None);
        }
        if started.elapsed() > Duration::from_secs(20) {
            return Err("Pattern generation took too long. Try again.".into());
        }
        if job
            .advance(NonZeroU16::new(1).unwrap())
            .map_err(|e| e.to_string())?
            == Progress::Complete
        {
            break;
        }
    }
    let pixels = job.finish().map_err(|e| e.to_string())?;
    if request
        .expected
        .as_ref()
        .is_some_and(|expected| expected != pixels.sha256())
    {
        return Err("Recovered pattern does not match the saved digest. Saved files were preserved.".into());
    }
    lease.shrink(kernel::RGBA_BYTES);
    Ok(Some(Arc::new(Source {
        pixels,
        _lease: lease,
    })))
}
fn material(
    shared: &Shared,
    request: &MaterialRequest,
) -> Result<Option<Arc<Pair>>, String> {
    if !current(shared, request.target, &request.fence, false) {
        return Ok(None);
    }
    let lease = shared.budget.reserve(2 * kernel::RGBA_BYTES)?;
    let mut job = MaterialJob::new(&request.source.pixels, &request.material)
        .map_err(|e| e.to_string())?;
    shared
        .metrics
        .material_starts
        .fetch_add(1, Ordering::Relaxed);
    let started = Instant::now();
    loop {
        if !current(shared, request.target, &request.fence, false) {
            shared.metrics.cancelled.fetch_add(1, Ordering::Relaxed);
            return Ok(None);
        }
        if started.elapsed() > Duration::from_secs(20) {
            return Err("Color update took too long. Try again.".into());
        }
        if job
            .advance(NonZeroU16::new(1).unwrap())
            .map_err(|e| e.to_string())?
            == Progress::Complete
        {
            break;
        }
    }
    let rendered = job.finish().map_err(|e| e.to_string())?;
    let (normal, reduced) = rendered.into_rgba();
    Pair::from_pixels(normal, reduced, request.material.clone(), lease)
        .map(Some)
}
