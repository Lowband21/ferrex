//! A single outstanding operation per edit keeps checkpoint revisions and
//! prefetches ordered. Prefetch produces no progress or player events.
use super::*;
use edit::{Checkpoint, Saved, Window};
use futures::{
    FutureExt,
    future::{BoxFuture, Shared},
};

const PREFETCH_MS: u64 = 25_000;
const SAVE_MS: u64 = 15_000;
const RETRY_SECONDS: [u64; 4] = [1, 2, 4, 8];

// Back may outlive the task which publishes a checkpoint acknowledgement
// into the UI. Both consumers drive one HTTP request to completion.
type Writing = Shared<BoxFuture<'static, Result<(u64, u64), ()>>>;

pub(super) struct Flow {
    item: Saved,
    reel: Uuid,
    start_ms: u64,
    requested_ms: u64,
    next_ms: Option<u64>,
    saved: Option<u64>,
    ahead: Option<Window>,
    retries: usize,
    fetch_after: Option<Instant>,
    operation: Option<Preparation>,
    writing: Option<Writing>,
}

#[derive(Clone)]
pub(in crate::domains::player::story) enum Step {
    Bookmark(u64, u64),
    Buffered(Window),
    Busy,
    Ready(Arc<Prepared>),
}

enum Work {
    Fetch(u64),
    Save(Writing),
    Switch(Window, ReturnPoint),
}

impl Flow {
    pub(super) fn new(prepared: &Prepared) -> Option<Self> {
        let Kind::Edit {
            item,
            start_ms,
            requested_ms,
            next_ms,
        } = &prepared.kind
        else {
            return None;
        };
        Some(Self {
            item: item.clone(),
            reel: prepared.reel.id,
            start_ms: *start_ms,
            requested_ms: *requested_ms,
            next_ms: *next_ms,
            saved: None,
            ahead: None,
            retries: 0,
            fetch_after: Some(Instant::now()),
            operation: None,
            writing: None,
        })
    }

    pub(super) fn clock(&self) -> (u64, u64) {
        (self.start_ms, self.item.duration_ms)
    }

    fn checkpoint(&self, position_ms: u64) -> Checkpoint {
        Checkpoint {
            reel_id: self.reel,
            expected_revision: self.item.revision,
            position_ms,
        }
    }

    fn fetch_due(&self, at: u64, now: Instant) -> Option<u64> {
        self.next_ms.filter(|next| {
            self.ahead.is_none()
                && next.saturating_sub(at) <= PREFETCH_MS
                && self.fetch_after.is_some_and(|time| now >= time)
        })
    }

    fn buffered(
        next: u64,
        result: Result<Window, HistoryError>,
    ) -> Result<Step, ()> {
        match result {
            Ok(window) if window.start_ms == next => Ok(Step::Buffered(window)),
            // Only retry explicit capacity responses. A transport error
            // can also mean the connection or the login has changed.
            Err(HistoryError {
                failure: HistoryFailure::Unavailable,
                status: Some(429 | 503),
                ..
            }) => Ok(Step::Busy),
            _ => Err(()),
        }
    }

    async fn final_request(
        mut request: Checkpoint,
        writing: Option<Writing>,
    ) -> Option<Checkpoint> {
        if let Some(previous) = writing {
            let (position, revision) = previous.await.ok()?;
            if position >= request.position_ms {
                return None;
            }
            request.expected_revision = revision;
        }
        Some(request)
    }

    pub(super) fn bookmark(
        &self,
        elapsed: u64,
        connection: &StoryConnection,
        visit: Uuid,
    ) -> Task<DomainMessage> {
        let at = self.start_ms + elapsed;
        // A seek near a scene boundary may decode a short preroll. Back
        // during that preroll must never move the saved position earlier.
        if at <= self.requested_ms || self.saved == Some(at) {
            return Task::none();
        }
        let request = self.checkpoint(at);
        let writing = self.writing.clone();
        let connection = connection.clone();
        let id = self.item.id;
        Task::perform(
            async move {
                if let Some(request) =
                    Self::final_request(request, writing).await
                {
                    let _ = connection.checkpoint(id, request).await;
                }
            },
            move |()| msg(visit, Event::Tick),
        )
    }

    pub(super) fn advance(
        &mut self,
        elapsed: u64,
        finished: bool,
        connection: &StoryConnection,
        visit: Uuid,
        point: &ReturnPoint,
    ) -> Option<Option<Task<DomainMessage>>> {
        if self.operation.is_some() {
            return Some(None);
        }
        let at = self.start_ms + elapsed;
        // Backoff never owns the operation slot. Keep saving the current
        // window and use the acknowledged revision on the next attempt.
        let work = if (finished && self.saved != Some(at))
            || at.saturating_sub(self.saved.unwrap_or(self.start_ms)) >= SAVE_MS
        {
            let request = self.checkpoint(at);
            let connection = connection.clone();
            let id = self.item.id;
            let writing = async move {
                let revision =
                    connection.checkpoint(id, request).await.map_err(|_| ())?;
                Ok((request.position_ms, revision))
            }
            .boxed()
            .shared();
            self.writing = Some(writing.clone());
            Work::Save(writing)
        } else if let Some(next) = self.fetch_due(at, Instant::now()) {
            Work::Fetch(next)
        } else if finished && (self.next_ms.is_none() || self.ahead.is_some()) {
            Work::Switch(self.ahead.take()?, point.clone())
        } else {
            return Some(None);
        };

        let token = Uuid::new_v4();
        let (abort, registration) = AbortHandle::new_pair();
        self.operation = Some(Preparation { token, abort });
        let item = self.item.clone();
        let connection = connection.clone();
        let languages = point.languages();
        let operation = async move {
            match work {
                Work::Save(writing) => {
                    let (position, revision) = writing.await?;
                    Ok(Step::Bookmark(position, revision))
                }
                Work::Fetch(next) => Self::buffered(
                    next,
                    connection.window(&item, next, languages).await,
                ),
                Work::Switch(window, point) => {
                    let kind = Kind::Edit {
                        item,
                        start_ms: window.start_ms,
                        requested_ms: window.start_ms,
                        next_ms: window.next_ms,
                    };
                    open(connection, kind, point, window.reel)
                        .await
                        .map(Step::Ready)
                }
            }
        };
        Some(Some(Task::perform(
            Abortable::new(operation, registration),
            move |answer| {
                msg(visit, Event::Step(token, answer.unwrap_or(Err(()))))
            },
        )))
    }

    pub(super) fn receive(
        &mut self,
        token: Uuid,
        result: Result<Step, ()>,
    ) -> Result<Option<Arc<Prepared>>, ()> {
        if self.operation.as_ref().map(|p| p.token) != Some(token) {
            return Ok(None);
        }
        self.operation = None;
        self.writing = None;
        match result? {
            Step::Bookmark(at, revision) => {
                self.saved = Some(at);
                self.item.revision = revision;
                self.item.position_ms = at;
            }
            Step::Buffered(window) => self.ahead = Some(window),
            Step::Busy => {
                self.fetch_after =
                    RETRY_SECONDS.get(self.retries).map(|&seconds| {
                        Instant::now() + Duration::from_secs(seconds)
                    });
                self.retries += 1;
            }
            Step::Ready(ready) => return Ok(Some(ready)),
        }
        // Finish this window and commit the boundary before reporting a
        // failed continuation. Opening the edit again will start there.
        if self.fetch_after.is_none()
            && self.next_ms.is_some()
            && self.saved == self.next_ms
        {
            return Err(());
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_player_api::history::Delivery;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn flow() -> Flow {
        Flow {
            item: Saved {
                id: Uuid::new_v4(),
                name: String::from("Edit"),
                duration_ms: 100_000,
                links: 0,
                position_ms: 60_000,
                revision: 5,
            },
            reel: Uuid::new_v4(),
            start_ms: 0,
            requested_ms: 0,
            next_ms: Some(90_000),
            saved: Some(60_000),
            ahead: None,
            retries: 0,
            fetch_after: Some(Instant::now()),
            operation: None,
            writing: None,
        }
    }

    fn reply(flow: &mut Flow, step: Step) -> Result<(), ()> {
        let token = Uuid::new_v4();
        let (abort, _registration) = AbortHandle::new_pair();
        flow.operation = Some(Preparation { token, abort });
        flow.receive(token, Ok(step))
            .map(|result| assert!(result.is_none()))
    }

    #[test]
    fn story_window_retries_only_explicit_capacity_failures() {
        let failure = |failure, status| {
            Flow::buffered(
                90_000,
                Err(HistoryError {
                    failure,
                    status,
                    delivery: Delivery::Uncertain,
                    conflict: None,
                }),
            )
        };
        for status in [429, 503] {
            assert!(matches!(
                failure(HistoryFailure::Unavailable, Some(status)),
                Ok(Step::Busy)
            ));
        }
        assert!(failure(HistoryFailure::Unavailable, None).is_err());
        assert!(failure(HistoryFailure::Conflict, Some(409)).is_err());
        assert!(failure(HistoryFailure::AccessDenied, Some(403)).is_err());
        assert!(failure(HistoryFailure::IdentityChanged, None).is_err());
    }

    #[test]
    fn story_prefetch_backoff_leaves_the_checkpoint_slot_free() {
        let mut flow = flow();
        let now = Instant::now();
        assert_eq!(flow.fetch_due(64_999, now), None);
        assert_eq!(flow.fetch_due(65_000, now), Some(90_000));
        reply(&mut flow, Step::Busy).unwrap();
        let due = flow.fetch_after.unwrap();
        assert!(due >= now + Duration::from_secs(1));
        assert_eq!(flow.fetch_due(75_000, now), None);
        assert!(flow.operation.is_none());
        reply(&mut flow, Step::Bookmark(75_000, 6)).unwrap();
        assert_eq!(flow.item.revision, 6);
        assert_eq!(flow.fetch_due(75_000, due), Some(90_000));
        let window = Window {
            start_ms: 90_000,
            next_ms: None,
            total_ms: 100_000,
            reel: StoryReel {
                id: Uuid::new_v4(),
                duration_ms: 10_000,
                clips: 1,
                bytes: 16,
                moments: vec![],
                next_offset: None,
            },
        };
        assert!(Flow::buffered(89_999, Ok(window.clone())).is_err());
        let step = Flow::buffered(90_000, Ok(window)).unwrap();
        reply(&mut flow, step).unwrap();
        assert!(flow.ahead.is_some());
        assert_eq!(flow.fetch_due(90_000, due), None);
        reply(&mut flow, Step::Bookmark(90_000, 7)).unwrap();
    }

    #[test]
    fn story_prefetch_exhaustion_preserves_playback_through_the_last_checkpoint()
     {
        let mut flow = flow();
        for seconds in RETRY_SECONDS {
            let now = Instant::now();
            reply(&mut flow, Step::Busy).unwrap();
            assert!(
                flow.fetch_after.unwrap() >= now + Duration::from_secs(seconds)
            );
        }
        reply(&mut flow, Step::Busy).unwrap();
        assert_eq!(
            flow.fetch_due(89_999, Instant::now() + Duration::from_secs(60)),
            None
        );
        assert_eq!(flow.saved, Some(60_000));
        assert!(reply(&mut flow, Step::Bookmark(90_000, 6)).is_err());
        assert_eq!(flow.saved, Some(90_000));
    }

    #[tokio::test]
    async fn back_joins_the_inflight_checkpoint_before_writing_a_later_position()
     {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let writing: Writing = async move {
            seen.fetch_add(1, Ordering::SeqCst);
            Ok((15_000, 6))
        }
        .boxed()
        .shared();
        let request = Checkpoint {
            reel_id: Uuid::new_v4(),
            expected_revision: 5,
            position_ms: 15_123,
        };
        let (ack, next) = tokio::join!(
            writing.clone(),
            Flow::final_request(request, Some(writing.clone()))
        );
        assert_eq!(ack, Ok((15_000, 6)));
        assert_eq!(
            next,
            Some(Checkpoint {
                expected_revision: 6,
                ..request
            })
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let same = Checkpoint {
            position_ms: 15_000,
            ..request
        };
        assert_eq!(Flow::final_request(same, Some(writing)).await, None);
        let uncertain = futures::future::ready(Err(())).boxed().shared();
        assert_eq!(Flow::final_request(request, Some(uncertain)).await, None);
    }
}
