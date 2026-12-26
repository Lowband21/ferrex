//! Everyone loads a paused decoder first. Only the server can publish the
//! start instant. The party remains paused on its ordinary occurrence.
use super::*;
use together::{Phase, Selection, Shared, Together};

const PULSE: Duration = Duration::from_millis(400);
const LOAD_TIMEOUT: Duration = Duration::from_secs(40);
const MAX_DRIFT_MS: u64 = 350;

pub(super) struct Vote {
    clock: Uuid,
    _end: tokio::sync::oneshot::Sender<()>,
}

impl Vote {
    fn new(connection: StoryConnection, clock: Uuid, id: Uuid) -> Self {
        let (end, closed) = tokio::sync::oneshot::channel();
        // The UI and task executor can run on different threads. Leaving
        // through this channel also covers cancellation during preparation.
        tokio::spawn(async move {
            let _ = closed.await;
            let _ = connection.together(&Together::Leave { id }).await;
        });
        Self { clock, _end: end }
    }
}

pub(in crate::domains::player::story) async fn shared(
    connection: StoryConnection,
    room: StoryRoom,
    request: StoryPreview,
    point: ReturnPoint,
) -> Result<Preview, ()> {
    let selection = match request.mode {
        StoryMode::Callback => Selection::Callback,
        StoryMode::Recap => Selection::Recap,
        StoryMode::Thread | StoryMode::Recent | StoryMode::MovieSoFar => {
            return Err(());
        }
    };
    let mut reply = connection
        .together(&Together::Join {
            room: room.room,
            revision: room.revision,
            file_id: request.file_id,
            source_revision: request.revision,
            position_ms: request.position_ms,
            selection,
        })
        .await
        .map_err(|_| ())?;
    let id = reply.id;
    let vote = Vote::new(connection.clone(), room.clock_id, id);
    let began = Instant::now();
    loop {
        if reply.clock_id != room.clock_id
            || began.elapsed() >= Duration::from_secs(200)
        {
            return Err(());
        }
        match reply.phase {
            Phase::Loading => {
                return open(
                    connection,
                    Kind::Shared(vote),
                    point,
                    reply.reel.ok_or(())?,
                )
                .await
                .map(Preview::Ready);
            }
            Phase::Waiting | Phase::Preparing => {}
            Phase::NoMatch => return Ok(Preview::Empty(StoryMiss::NoMatch)),
            Phase::Playing | Phase::Ended => return Err(()),
        }
        tokio::time::sleep(PULSE).await;
        reply = connection
            .together(&Together::Poll { id })
            .await
            .map_err(|_| ())?;
    }
}

#[derive(Default)]
pub(super) struct Schedule {
    last: Option<Instant>,
    pending: bool,
    start_us: Option<u64>,
    started: bool,
    corrected: Option<Instant>,
}

impl Schedule {
    pub(super) fn update(
        &mut self,
        prepared: &Prepared,
        result: Result<Shared, ()>,
    ) -> bool {
        let (Kind::Shared(vote), Ok(shared)) = (&prepared.kind, result) else {
            return false;
        };
        if !self.pending
            || shared.clock_id != vote.clock
            || !matches!(shared.phase, Phase::Loading | Phase::Playing)
            || shared.reel.as_ref() != Some(&prepared.reel)
            || self.start_us.is_some() && self.start_us != shared.start_us
        {
            return false;
        }
        self.pending = false;
        self.start_us = shared.start_us;
        true
    }

    pub(super) fn advance(
        &mut self,
        player: &mut PlayerDomainState,
        prepared: &Prepared,
        connection: &StoryConnection,
        visit: Uuid,
        now: u64,
    ) -> Option<Task<DomainMessage>> {
        let video = player.video_opt.as_mut()?;
        let snapshot = video.story_snapshot()?;
        let paused = snapshot.is_paused();
        let ready = paused
            && !snapshot.buffer.buffering
            && snapshot.last_position_sequence.is_some();
        let at = snapshot.position.as_millis() as u64;
        // The decoder can lose its position while the final Ready is on
        // the wire. End the vote before the scheduled start in that case.
        if self.start_us.is_some() && !self.started && !ready {
            return None;
        }
        if let Some(start) = self.start_us
            && now >= start
        {
            let elapsed = (now - start) / 1000;
            if elapsed >= prepared.reel.duration_ms {
                return None;
            }
            if self.correct(elapsed, at) {
                video
                    .apply_command(PlaybackCommand::SeekAbsolute(
                        Duration::from_millis(elapsed),
                    ))
                    .ok()?;
            }
            if !self.started {
                video
                    .apply_command(PlaybackCommand::SetPaused(false))
                    .ok()?;
                self.started = true;
            }
        } else if snapshot.is_playing()
            || prepared.verified.elapsed() >= LOAD_TIMEOUT
        {
            // A decoder which cannot park at zero may not start early.
            return None;
        }
        if self.pending {
            return (self.last?.elapsed() < STALE).then(Task::none);
        }
        if self.last.is_some_and(|at| at.elapsed() < PULSE) {
            return Some(Task::none());
        }
        self.pending = true;
        self.last = Some(Instant::now());
        let id = prepared.reel.id;
        let request = if self.start_us.is_none() && ready {
            Together::Ready { id }
        } else {
            Together::Poll { id }
        };
        let connection = connection.clone();
        Some(Task::perform(
            async move { connection.together(&request).await.map_err(|_| ()) },
            move |reply| msg(visit, Event::Shared(id, reply)),
        ))
    }

    fn correct(&mut self, expected: u64, actual: u64) -> bool {
        if expected.abs_diff(actual) <= MAX_DRIFT_MS
            || self
                .corrected
                .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
        {
            return false;
        }
        self.corrected = Some(Instant::now());
        true
    }
}

#[test]
fn story_party_ignores_small_drift_and_rate_limits_correction() {
    let mut schedule = Schedule::default();
    assert!(!schedule.correct(3000, 3100));
    assert!(schedule.correct(3150, 2000));
    assert!(!schedule.correct(3180, 2000));
    schedule.corrected = Some(Instant::now() - Duration::from_secs(3));
    assert!(schedule.correct(6300, 7080));
}
