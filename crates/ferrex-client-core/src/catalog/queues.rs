//! Publish only confirmed playback. A queue can contain the same file more
//! than once. The clock belongs to one occurrence on one output, and
//! restoring on another device always creates a fresh output identity.
use super::decode::{ensure, title_ok};
use super::*;
use std::{
    collections::HashMap,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone, Copy)]
struct Attempt {
    lease: Uuid,
    at: u16,
    repeat: QueueRepeat,
    sequence: i64,
    sent: Instant,
    ready: bool,
}

type Publication = Arc<Mutex<Option<Attempt>>>;

#[derive(Clone)]
pub(super) struct Restart {
    id: Uuid,
    serial: Arc<AtomicI64>,
    content: Uuid,
    order: Arc<OnceLock<Arc<QueueOrder>>>,
    stored: Arc<AtomicBool>,
    publication: Publication,
    transfer: Arc<Mutex<Option<(Uuid, i64)>>>,
    switch: Arc<Mutex<Option<(Uuid, u64)>>>,
}

impl Default for Restart {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            serial: Arc::default(),
            content: Uuid::new_v4(),
            order: Arc::default(),
            stored: Arc::default(),
            publication: Arc::default(),
            transfer: Arc::default(),
            switch: Arc::default(),
        }
    }
}

impl Restart {
    pub(super) fn changed(&mut self) {
        self.content = Uuid::new_v4();
        self.order = Arc::default();
        self.stored = Arc::default();
        self.publication = Arc::default();
        self.transfer = Arc::default();
        self.switch = Arc::default();
    }

    pub(super) fn switch(&mut self, from: Uuid, clock: u64) {
        self.switch = Arc::new(Mutex::new(Some((from, clock))));
    }
}

#[derive(Clone)]
pub(super) struct Intent {
    pub(super) request: QueueRequest,
    moving: bool,
    upload: Option<(Arc<QueueOrder>, Arc<AtomicBool>, Publication)>,
    before: Option<Arc<Piece>>,
}

struct Piece {
    page: QueueWindow,
    before: Option<Arc<Piece>>,
    bytes: usize,
}

impl CatalogLineup {
    /// Consume a one-shot request only after the destination can play the
    /// active file. A probe or a normal resume must never stop another output.
    pub fn claim_move(
        &self,
        current: &FeatureGrant,
        plan: &OpenedCatalogItem,
    ) -> Result<Option<CatalogCall>, Refusal> {
        let switch = self
            .resume
            .switch
            .lock()
            .map_err(|_| Refusal::Invalid)?
            .take();
        if let Some((from, position_ms)) = switch {
            let playback = plan.playback(current)?;
            let lease = plan.plan.lease.as_ref().ok_or(Refusal::Unsupported)?;
            let target = self
                .current()
                .ok_or(Refusal::Invalid)?
                .title
                .target
                .reference()?;
            if plan.plan.manifest.target != target
                || plan.plan.manifest.kind != ItemKind::Recording
                || !lease.linked_listening
                || lease.id == from
            {
                return Err(Refusal::Invalid);
            }
            let sequence = self
                .resume
                .serial
                .fetch_add(1, Ordering::Relaxed)
                .checked_add(1)
                .ok_or(Refusal::Invalid)?;
            return Ok(Some(CatalogCall {
                authority: plan.authority.clone(),
                family: Some(LibraryFamily::Music),
                subject: Subject::Queue(Box::new(Intent {
                    request: QueueRequest {
                        expected: plan.authority.scope.clone(),
                        library: target.library,
                        action: QueueAction::Switch {
                            id: self.resume.id,
                            sequence,
                            from,
                            lease: lease.id,
                            revision: playback.revision,
                            position_ms,
                        },
                    },
                    moving: false,
                    upload: None,
                    before: None,
                })),
            }));
        }
        let Some((id, sequence)) = self
            .resume
            .transfer
            .lock()
            .map_err(|_| Refusal::Invalid)?
            .take()
        else {
            return Ok(None);
        };
        let playback = plan.playback(current)?;
        let target = self
            .current()
            .ok_or(Refusal::Invalid)?
            .title
            .target
            .reference()?;
        if plan.plan.manifest.target != target {
            return Err(Refusal::Invalid);
        }
        let family = match plan.plan.manifest.kind {
            ItemKind::Recording => LibraryFamily::Music,
            ItemKind::Movie | ItemKind::Episode => LibraryFamily::MixedVideo,
            _ => return Err(Refusal::Unsupported),
        };
        let lease = plan.plan.lease.as_ref().ok_or(Refusal::Unsupported)?.id;
        let action = QueueAction::Move {
            id,
            sequence,
            lease,
            successor: self.resume.id,
            content: self.resume.content,
            revision: playback.revision,
        };
        self.resume
            .serial
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Refusal::Invalid)?;
        Ok(Some(CatalogCall {
            authority: plan.authority.clone(),
            family: Some(family),
            subject: Subject::Queue(Box::new(Intent {
                request: QueueRequest {
                    expected: plan.authority.scope.clone(),
                    library: target.library,
                    action,
                },
                moving: true,
                upload: None,
                before: None,
            })),
        }))
    }

    fn encode_order(&self) -> Result<Arc<QueueOrder>, Refusal> {
        if let Some(order) = self.resume.order.get() {
            return Ok(order.clone());
        }
        let items = self
            .rows
            .iter()
            .map(|r| r.title.target.reference().map(|s| s.item))
            .collect::<Result<Vec<_>, _>>()?;
        let mut original = vec![];
        if let Some(numbers) = &self.original {
            let slots = self
                .rows
                .iter()
                .enumerate()
                .map(|(i, r)| (r.number, i as u16))
                .collect::<HashMap<_, _>>();
            for n in numbers {
                original.push(*slots.get(n).ok_or(Refusal::Invalid)?);
            }
        }
        let order = QueueOrder { items, original };
        if !order.valid() {
            return Err(Refusal::Invalid);
        }
        Ok(self.resume.order.get_or_init(|| Arc::new(order)).clone())
    }

    /// Only the acknowledged occurrence may become a device group.
    /// A changed order, an in-flight edit or a transition revokes the
    /// previous choice even if the same song appears twice in a row.
    pub fn device_station(
        &self,
        current: &FeatureGrant,
        plan: &OpenedCatalogItem,
    ) -> Option<String> {
        plan.authority.check(current).ok()?;
        if plan.playlist_group()
            || plan.plan.manifest.kind != ItemKind::Recording
            || plan.plan.manifest.target
                != self.current()?.title.target.reference().ok()?
        {
            return None;
        }
        let saved = (*self.resume.publication.lock().ok()?)?;
        let repeat = match self.repeat {
            CatalogRepeat::Off => QueueRepeat::Off,
            CatalogRepeat::One => QueueRepeat::One,
            CatalogRepeat::All => QueueRepeat::All,
        };
        if !saved.ready
            || saved.lease != plan.plan.lease.as_ref()?.id
            || saved.at as usize != self.index
            || saved.repeat != repeat
            || saved.sequence != self.resume.serial.load(Ordering::Acquire)
        {
            return None;
        }
        Some(
            listening_station(self.resume.id, saved.lease, saved.sequence)
                .to_string(),
        )
    }

    /// Record a newly playing item or a live edit. Only an exact active
    /// item can publish. Prefetch, a separate video cut and private clips
    /// never change the last listening session.
    pub fn remember(
        &self,
        current: &FeatureGrant,
        plan: &OpenedCatalogItem,
    ) -> Result<Option<CatalogCall>, Refusal> {
        plan.authority.check(current)?;
        if plan.playlist_group() {
            return Ok(None);
        }
        let row = self.current().ok_or(Refusal::Invalid)?;
        let target = row.title.target.reference()?;
        if plan.plan.manifest.target != target {
            return Err(Refusal::Invalid);
        }
        let family = match plan.plan.manifest.kind {
            ItemKind::Recording => LibraryFamily::Music,
            ItemKind::Movie | ItemKind::Episode => LibraryFamily::MixedVideo,
            _ => return Err(Refusal::Unsupported),
        };
        let lease = plan.plan.lease.as_ref().ok_or(Refusal::Unsupported)?.id;
        let order = self.encode_order()?;
        let repeat = match self.repeat {
            CatalogRepeat::Off => QueueRepeat::Off,
            CatalogRepeat::One => QueueRepeat::One,
            CatalogRepeat::All => QueueRepeat::All,
        };
        // A player can call on every progress tick. Do not issue another
        // request while the same edit is stored or its reply is in flight.
        let mut publication = self
            .resume
            .publication
            .lock()
            .map_err(|_| Refusal::Invalid)?;
        if publication.is_some_and(|s| {
            s.lease == lease
                && s.at == self.index as u16
                && s.repeat == repeat
                && (s.ready || s.sent.elapsed() < Duration::from_secs(15))
        }) {
            return Ok(None);
        }
        let sequence = self
            .resume
            .serial
            .fetch_add(1, Ordering::Relaxed)
            .checked_add(1)
            .ok_or(Refusal::Invalid)?;
        *publication = Some(Attempt {
            lease,
            at: self.index as u16,
            repeat,
            sequence,
            sent: Instant::now(),
            ready: false,
        });
        let action = QueueAction::Remember {
            id: self.resume.id,
            sequence,
            lease,
            content: self.resume.content,
            at: self.index as u16,
            repeat,
            order: (!self.resume.stored.load(Ordering::Acquire))
                .then(|| (*order).clone()),
        };
        Ok(Some(CatalogCall {
            authority: plan.authority.clone(),
            family: Some(family),
            subject: Subject::Queue(Box::new(Intent {
                request: QueueRequest {
                    library: target.library,
                    expected: plan.authority.scope.clone(),
                    action,
                },
                moving: false,
                upload: Some((
                    order,
                    self.resume.stored.clone(),
                    self.resume.publication.clone(),
                )),
                before: None,
            })),
        }))
    }
}

impl CatalogSession {
    /// Rehydrate the most recently active queue one window at a time.
    /// A changed queue or catalog prevents combining two snapshots.
    pub fn resume_queue(&self, library: &str) -> Result<CatalogCall, Refusal> {
        self.restore(library, false)
    }

    pub fn move_queue(&self, library: &str) -> Result<CatalogCall, Refusal> {
        self.restore(library, true)
    }

    fn restore(
        &self,
        library: &str,
        moving: bool,
    ) -> Result<CatalogCall, Refusal> {
        if !self.controls.as_ref().is_some_and(|v| v.resume_queue) {
            return Err(Refusal::Unsupported);
        }
        let library = LibraryId(id(library)?);
        let call = self.call(
            library,
            Subject::Queue(Box::new(Intent {
                request: QueueRequest {
                    expected: self.authority.scope.clone(),
                    library,
                    action: QueueAction::Latest,
                },
                moving,
                upload: None,
                before: None,
            })),
        )?;
        if !matches!(
            call.family,
            Some(LibraryFamily::Music | LibraryFamily::MixedVideo)
        ) {
            return Err(Refusal::Unsupported);
        }
        Ok(call)
    }
}

impl CatalogCall {
    pub(super) fn decode_queue(
        &self,
        intent: &Intent,
        response: QueueResponse,
    ) -> Result<(CatalogData, Option<Subject>), Failure> {
        let blank = CatalogData::Queue {
            lineup: None,
            position_ms: None,
        };
        let library = intent.request.library;
        let window = match (&intent.request.action, response) {
            (
                QueueAction::Remember { id, sequence, .. },
                QueueResponse::Stored {
                    id: saved,
                    sequence: next,
                },
            ) => {
                ensure(saved == *id && next == *sequence)?;
                let (_, stored, publication) =
                    intent.upload.as_ref().ok_or(Failure::Malformed)?;
                stored.store(true, Ordering::Release);
                if let Ok(mut last) = publication.lock()
                    && let Some(sent) = last.as_mut()
                    && sent.sequence == next
                {
                    sent.ready = true;
                }
                return Ok((blank, None));
            }
            (
                QueueAction::Remember { order: None, .. },
                QueueResponse::NeedOrder,
            ) => {
                let mut retry = intent.clone();
                let QueueAction::Remember { order, .. } =
                    &mut retry.request.action
                else {
                    return Err(Failure::Malformed);
                };
                *order = Some(
                    (*intent.upload.as_ref().ok_or(Failure::Malformed)?.0)
                        .clone(),
                );
                return Ok((blank, Some(Subject::Queue(Box::new(retry)))));
            }
            (
                QueueAction::Move {
                    id,
                    sequence,
                    successor,
                    lease,
                    ..
                },
                QueueResponse::Moved {
                    id: prior,
                    sequence: base,
                    successor: now,
                    lease: current,
                    position_ms,
                },
            ) => {
                ensure(
                    intent.moving
                        && prior == *id
                        && base == *sequence
                        && now == *successor
                        && *lease == current
                        && position_ms <= i64::MAX as u64,
                )?;
                return Ok((
                    CatalogData::Queue {
                        lineup: None,
                        position_ms: Some(position_ms),
                    },
                    None,
                ));
            }
            (
                QueueAction::Switch {
                    from,
                    lease,
                    position_ms,
                    ..
                },
                QueueResponse::Switched {
                    from: prior,
                    lease: current,
                    position_ms: confirmed,
                },
            ) => {
                ensure(
                    *from == prior
                        && *lease == current
                        && confirmed <= *position_ms,
                )?;
                return Ok((
                    CatalogData::Queue {
                        lineup: None,
                        position_ms: Some(confirmed),
                    },
                    None,
                ));
            }
            (QueueAction::Latest, QueueResponse::Empty) => {
                return Ok((blank, None));
            }
            (QueueAction::Latest, QueueResponse::Window(window))
                if window.start == 0 =>
            {
                window
            }
            (
                QueueAction::More {
                    id,
                    sequence,
                    start,
                    revision,
                },
                QueueResponse::Window(window),
            ) => {
                let first =
                    &intent.before.as_ref().ok_or(Failure::Malformed)?.page;
                ensure(
                    window.id == *id
                        && window.sequence == *sequence
                        && window.start == *start
                        && window.revision == *revision
                        && window.synchronized == first.synchronized
                        && window.playlist == first.playlist
                        && window.total == first.total
                        && window.at == first.at
                        && window.repeat == first.repeat
                        && window.original.is_empty()
                            == first.original.is_empty(),
                )?;
                window
            }
            _ => return Err(Failure::Malformed),
        };
        let total = usize::from(window.total);
        let start = usize::from(window.start);
        ensure(
            window.library == library
                && !window.id.is_nil()
                && window.sequence > 0
                && window.revision >= 0
                && total <= MAX_QUEUE_ITEMS
                && window.at < window.total
                && start < total
                && window.titles.len() == (total - start).min(QUEUE_PAGE)
                && (window.original.is_empty()
                    || window.original.len() == window.titles.len())
                && window.titles.iter().all(|s| {
                    title_ok(s, library, self.family)
                        && matches!(
                            s.kind.as_str(),
                            "music.recording" | "film.movie" | "tv.episode"
                        )
                }),
        )?;
        let bytes = intent.before.as_ref().map_or(0, |c| c.bytes)
            + window.titles.iter().map(|s| s.title.len()).sum::<usize>();
        ensure(bytes <= 16 * 1024 * 1024)?;
        if window.synchronized {
            ensure(self.family == Some(LibraryFamily::Music))?;
            if intent.moving {
                return Ok((CatalogData::DeviceQueue, None));
            }
        }
        let end = start + window.titles.len();
        if end < total {
            let action = QueueAction::More {
                id: window.id,
                sequence: window.sequence,
                start: end as u16,
                revision: window.revision,
            };
            let next = Intent {
                request: QueueRequest {
                    expected: intent.request.expected.clone(),
                    library,
                    action,
                },
                moving: intent.moving,
                upload: None,
                before: Some(Arc::new(Piece {
                    page: window,
                    before: intent.before.clone(),
                    bytes,
                })),
            };
            return Ok((blank, Some(Subject::Queue(Box::new(next)))));
        }
        let mut parts = vec![&window];
        let mut head = intent.before.as_deref();
        while let Some(piece) = head {
            parts.push(&piece.page);
            head = piece.before.as_deref();
        }
        ensure(window.playlist.is_none_or(|p| {
            !p.station.is_nil() && self.family == Some(LibraryFamily::Music)
        }))?;
        let mut lineup = CatalogLineup::default();
        lineup.publication = window.playlist;
        let mut original = vec![];
        let mut seen = HashSet::new();
        for page in parts.into_iter().rev() {
            ensure(
                lineup.insert(
                    page.titles
                        .iter()
                        .cloned()
                        .map(CatalogTitle::from)
                        .collect(),
                    false,
                ),
            )?;
            for &i in &page.original {
                ensure(usize::from(i) < total && seen.insert(i))?;
                original.push(u64::from(i) + 1);
            }
        }
        ensure(
            lineup.rows.len() == total
                && (original.is_empty() || original.len() == total),
        )?;
        lineup.original = (!original.is_empty()).then_some(original);
        lineup.index = usize::from(window.at);
        lineup.repeat = match window.repeat {
            QueueRepeat::Off => CatalogRepeat::Off,
            QueueRepeat::One => CatalogRepeat::One,
            QueueRepeat::All => CatalogRepeat::All,
        };
        let mut position_ms = window.position_ms;
        let available = lineup.current().is_some_and(|v| v.title.available);
        if intent.moving {
            if window.finished || !available {
                return Ok((blank, None));
            }
            lineup.resume.transfer =
                Arc::new(Mutex::new(Some((window.id, window.sequence))));
        }
        if !available
            && lineup.current().is_some_and(|c| {
                matches!(c.title.kind.as_str(), "tv.episode" | "film.movie")
            })
        {
            return Ok((blank, None));
        }
        if window.finished || !available {
            if lineup.advance(false, available).is_none() {
                return Ok((blank, None));
            }
            position_ms = Some(0);
        }
        Ok((
            CatalogData::Queue {
                lineup: Some(lineup),
                position_ms,
            },
            None,
        ))
    }
}
