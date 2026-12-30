//! The replay has its own local HTTP listener, decoder and time limit.
//! Dropping the final handle also aborts pending renderer reads.
use super::*;
use ferrex_connect::local_resource::LocalResource;
use ferrex_player_playback::{
    contract::{EndReason, PlaybackSnapshot, PlaybackSource, PlaybackState},
    story::Replay,
};
use std::io;

mod flow;
#[cfg(all(test, feature = "mpv"))]
mod layout;
#[cfg(all(test, feature = "mpv"))]
mod live;
mod sync;
use flow::Flow;
pub(super) use flow::Step;
pub(super) use sync::shared;

const RECHECK: Duration = Duration::from_secs(2);
const STALE: Duration = Duration::from_secs(7);
const STALL: Duration = Duration::from_secs(15);
const MAX_AGE: Duration = Duration::from_secs(600);

/// A stopped, replaced or prematurely truncated decoder must not advance
/// an edit's separate checkpoint to the end of an unplayed window. Allow
/// one final time-pos observation interval at EOF, bounded for short clips.
fn completed_window(
    snapshot: &PlaybackSnapshot,
    expected_ms: u64,
) -> Option<bool> {
    let expected = Duration::from_millis(expected_ms);
    if snapshot.state != PlaybackState::Ended {
        return Some(
            snapshot.last_position_sequence.is_some()
                && snapshot.position >= expected,
        );
    }
    let tolerance = Duration::from_millis((expected_ms / 2).min(500));
    if snapshot.end_reason != Some(EndReason::Eof)
        || snapshot.last_position_sequence.is_none()
        || expected.saturating_sub(snapshot.position) > tolerance
        || snapshot.duration.is_some_and(|duration| {
            expected.saturating_sub(duration) > tolerance
        })
    {
        return None;
    }
    Some(true)
}

/// None ends the private decoder. Only Some(true) may start its clock.
fn release_exchange(
    waiting_since: Option<Instant>,
    replay: &mut Replay,
) -> Option<bool> {
    let Some(since) = waiting_since else {
        // mpv can unload the tracks a tick before EndFile, with the
        // previous clock still marked Playing. This is a single, muxed
        // clip. Once released it has no second set of tracks to wait for.
        // Turning captions off leaves the track available (Some(false)).
        replay.captions?;
        return Some(false);
    };
    if since.elapsed() > Duration::from_secs(6) {
        return None;
    }
    // Loading and Seeking are not pause acknowledgements. Keep the
    // controls at the start until the decoder confirms both conditions.
    let release = replay.paused && replay.captions == Some(true);
    replay.elapsed_ms = 0;
    replay.paused = true;
    Some(release)
}

pub(super) struct Prepared {
    point: ReturnPoint,
    kind: Kind,
    reel: StoryReel,
    local: LocalResource,
    verified: Instant,
}

enum Kind {
    Exchange,
    Replay(StoryPreview),
    Shared(sync::Vote),
    Edit {
        item: edit::Saved,
        start_ms: u64,
        requested_ms: u64,
        next_ms: Option<u64>,
    },
}

pub(super) async fn full_edit(
    connection: StoryConnection,
    item: edit::Saved,
    at: u64,
    point: ReturnPoint,
) -> Result<Preview, ()> {
    let window = connection
        .window(&item, at, point.languages())
        .await
        .map_err(|_| ())?;
    let kind = Kind::Edit {
        item,
        start_ms: window.start_ms,
        requested_ms: at,
        next_ms: window.next_ms,
    };
    open(connection, kind, point, window.reel)
        .await
        .map(Preview::Ready)
}

pub(super) async fn prepare(
    connection: StoryConnection,
    request: StoryPreview,
    point: ReturnPoint,
) -> Result<Preview, ()> {
    let reply = connection.preview(&request).await.map_err(|_| ())?;
    let Some(reel) = reply.reel else {
        let reason = reply.reason.unwrap_or(StoryMiss::NoMatch);
        if let Some(options) = reply.into_suggestions(request.mode) {
            return Ok(Preview::Suggestions(options.phrases));
        }
        return Ok(Preview::Empty(reason));
    };
    open(connection, Kind::Replay(request), point, reel)
        .await
        .map(Preview::Ready)
}

pub(super) async fn exchange(
    connection: StoryConnection,
    request: StoryExchange,
    point: ReturnPoint,
) -> Result<Preview, ()> {
    let result = connection.exchange(&request).await.map_err(|_| ())?;
    let Some(reel) = result.reel else {
        return Ok(Preview::Empty(result.reason.unwrap_or(StoryMiss::NoMatch)));
    };
    open(connection, Kind::Exchange, point, reel)
        .await
        .map(Preview::Ready)
}

async fn open(
    connection: StoryConnection,
    kind: Kind,
    point: ReturnPoint,
    reel: StoryReel,
) -> Result<Arc<Prepared>, ()> {
    let verified = Instant::now();
    connection.range(&reel, 0, 0).await.map_err(|_| ())?;
    let resource = reel.clone();
    let local = LocalResource::start(reel.bytes, "video/mp4", move |lo, hi| {
        let (connection, resource) = (connection.clone(), resource.clone());
        async move {
            connection
                .range(&resource, lo, hi)
                .await
                .map_err(|_| io::ErrorKind::PermissionDenied.into())
        }
    })
    .await
    .map_err(|_| ())?;
    Ok(Arc::new(Prepared {
        point,
        kind,
        reel,
        local,
        verified,
    }))
}

pub(super) struct Active {
    prepared: Arc<Prepared>,
    point: ReturnPoint,
    flow: Option<Flow>,
    schedule: Option<sync::Schedule>,
    last_verified: Instant,
    checking: Option<Instant>,
    last_motion: Instant,
    // An edit can span multiple decoders. Keep this screen's caption
    // choice across windows, including a window with no text track.
    captions: bool,
    waiting_for_captions: Option<Instant>,
}

impl Active {
    pub(super) fn start(
        player: &mut PlayerDomainState,
        prepared: Arc<Prepared>,
    ) -> Option<Self> {
        if prepared.verified.elapsed() >= STALE
            || !prepared.point.still_paused(player)
        {
            return None;
        }
        let source = PlaybackSource::new(prepared.local.url().clone())
            .with_start_paused(matches!(
                &prepared.kind,
                Kind::Shared(_) | Kind::Exchange
            ))
            .with_header("Authorization", prepared.local.authorization())
            .with_title("Story replay");
        if !prepared.point.start(player, &source) {
            return None;
        }
        let point = prepared.point.clone();
        player.story.show_replay_controls(Instant::now());
        let captions = matches!(prepared.kind, Kind::Exchange)
            || player
                .playback_snapshot()
                .is_some_and(|s| s.tracks.selected_subtitle.is_some());
        Some(Self::playing(player, prepared, point, captions))
    }

    fn playing(
        player: &mut PlayerDomainState,
        prepared: Arc<Prepared>,
        point: ReturnPoint,
        captions: bool,
    ) -> Self {
        player.story.status = None;
        let shared = matches!(&prepared.kind, Kind::Shared(_));
        let exchange = matches!(prepared.kind, Kind::Exchange);
        player.story.busy = exchange;
        player.story.replay = Some(Replay {
            clips: prepared.reel.clips,
            moments: prepared.reel.moments.clone(),
            duration_ms: prepared.reel.duration_ms,
            elapsed_ms: 0,
            paused: shared || exchange,
            captions: None,
        });
        let flow = Flow::new(&prepared);
        player.story.edits.clock = flow.as_ref().map(Flow::clock);
        Self {
            flow,
            captions,
            waiting_for_captions: exchange.then(Instant::now),
            schedule: shared.then(sync::Schedule::default),
            point,
            last_verified: prepared.verified,
            prepared,
            checking: None,
            last_motion: Instant::now(),
        }
    }

    /// Drop the temporary HTTP reader, party vote and outstanding fetch
    /// before waiting for the native decoder to release the surface. A
    /// blocked upstream read must not hold up Back.
    pub(super) fn into_point(self) -> ReturnPoint {
        self.point
    }

    pub(super) fn shared_update(
        &mut self,
        id: Uuid,
        result: Result<together::Shared, ()>,
    ) -> bool {
        self.prepared.reel.id != id
            || self
                .schedule
                .as_mut()
                .is_none_or(|schedule| schedule.update(&self.prepared, result))
    }

    pub(super) fn continuation(&self) -> Option<StoryPreview> {
        let Kind::Replay(request) = &self.prepared.kind else {
            return None;
        };
        Some(StoryPreview {
            offset: self.prepared.reel.next_offset?,
            ..request.clone()
        })
    }

    pub(super) fn confirmed_only(&self) -> bool {
        matches!(&self.prepared.kind, Kind::Replay(req) if req.include_earlier || req.mode == StoryMode::MovieSoFar)
    }

    pub(super) fn personal_replay(&self) -> Option<(Uuid, Instant)> {
        (matches!(self.prepared.kind, Kind::Replay(_))
            && !self.confirmed_only())
        .then_some((self.prepared.reel.id, self.prepared.verified))
    }

    pub(super) fn change_scene(
        &self,
        player: &mut PlayerDomainState,
        forward: bool,
    ) {
        if !matches!(self.prepared.kind, Kind::Replay(_) | Kind::Exchange)
            || self.last_verified.elapsed() >= STALE
        {
            return;
        }
        let Some(video) = &mut player.video_opt else {
            return;
        };
        let Some(snapshot) = video.story_snapshot() else {
            return;
        };
        if snapshot.generation != self.point.child()
            || !(snapshot.is_playing() || snapshot.is_paused())
        {
            return;
        }
        let Some(at) = player
            .story
            .replay
            .as_ref()
            .and_then(|replay| replay.scene_start(forward))
        else {
            return;
        };
        if at < self.prepared.reel.duration_ms {
            let _ = video.apply_command(PlaybackCommand::SeekAbsolute(
                Duration::from_millis(at),
            ));
        }
    }

    /// False asks the shell to restore the original decoder.
    pub(super) fn step(
        &mut self,
        player: &mut PlayerDomainState,
        token: Uuid,
        result: Result<Step, ()>,
    ) -> bool {
        let Some(flow) = &mut self.flow else {
            return true;
        };
        match flow.receive(token, result) {
            Err(_) => false,
            Ok(None) => true,
            Ok(Some(next)) => {
                if next.verified.elapsed() >= STALE {
                    return false;
                }
                let source = PlaybackSource::new(next.local.url().clone())
                    .with_header("Authorization", next.local.authorization())
                    .with_title("Story edit");
                self.point = next.point.clone();
                if !self.point.next_window(player, &source) {
                    return false;
                }
                *self = Self::playing(
                    player,
                    next,
                    self.point.clone(),
                    self.captions,
                );
                true
            }
        }
    }

    /// Send the command directly to this replay's decoder. Ordinary track
    /// selection preferences and the paused parent's IDs stay untouched.
    pub(super) fn toggle_captions(&mut self, player: &mut PlayerDomainState) {
        let Some(video) = &mut player.video_opt else {
            return;
        };
        let Some(s) = video
            .story_snapshot()
            .filter(|s| s.generation == self.point.child())
        else {
            return;
        };
        let Some(track) = s
            .tracks
            .subtitles
            .first()
            .filter(|_| s.capabilities.subtitle_track_selection)
        else {
            return;
        };
        let selected = (!self.captions).then(|| track.id.clone());
        if video
            .apply_command(PlaybackCommand::SelectSubtitle(selected))
            .is_ok()
        {
            self.captions = !self.captions;
        }
    }

    /// False for a stale completion from a superseded listener.
    pub(super) fn guard(&mut self, token: Uuid, allowed: bool) -> bool {
        if self.prepared.reel.id != token {
            return false;
        }
        let Some(started) = self.checking.take() else {
            return false;
        };
        if !allowed
            || started.elapsed() >= STALE
            || self.last_verified.elapsed() >= STALE
        {
            return true;
        }
        self.last_verified = started;
        false
    }

    pub(super) fn bookmark(
        &self,
        player: &PlayerDomainState,
        connection: &StoryConnection,
        visit: Uuid,
    ) -> Task<DomainMessage> {
        if let (Some(flow), Some(replay)) = (&self.flow, &player.story.replay) {
            return flow.bookmark(replay.elapsed_ms, connection, visit);
        }
        Task::none()
    }

    /// None means return now. In particular this terminal can never enter
    /// the ordinary EOF broker or select the next episode.
    pub(super) fn poll(
        &mut self,
        player: &mut PlayerDomainState,
        connection: &StoryConnection,
        visit: Uuid,
        now_us: Option<u64>,
    ) -> Option<Task<DomainMessage>> {
        let video = player.video_opt.as_mut()?;
        video.synchronize_snapshot();
        let s = video.story_snapshot()?;
        // A party can wait on readiness longer than the idle timeout.
        // Give viewers the same chance to see controls when play begins.
        if player.story.replay.as_ref().is_some_and(|r| r.paused) {
            player.story.show_replay_controls(Instant::now());
        }
        let replay = player.story.replay.as_mut()?;
        let ms = u64::try_from(s.position.as_millis()).ok()?;
        let finished = completed_window(s, replay.duration_ms)?;
        if s.generation != self.point.child()
            || matches!(
                s.state,
                PlaybackState::Failed
                    | PlaybackState::Terminated
                    | PlaybackState::Stopping
            )
            || s.presenter == PresenterState::Failed
            || (finished && self.flow.is_none())
            || self.last_verified.elapsed() >= STALE
            || self.prepared.verified.elapsed() >= MAX_AGE
        {
            return None;
        }
        if ms != replay.elapsed_ms || s.is_paused() || finished {
            self.last_motion = Instant::now();
        }
        if self.last_motion.elapsed() > STALL {
            return None;
        }
        replay.elapsed_ms = if finished {
            replay.duration_ms
        } else {
            ms.min(replay.duration_ms)
        };
        replay.paused = s.is_paused();
        if let Some(track) = s
            .tracks
            .subtitles
            .first()
            .filter(|_| s.capabilities.subtitle_track_selection)
        {
            let first = replay.captions.is_none();
            replay.captions = Some(s.tracks.selected_subtitle.is_some());
            if first {
                let choice = self.captions.then(|| track.id.clone());
                let _ = video
                    .apply_command(PlaybackCommand::SelectSubtitle(choice));
            }
        } else {
            replay.captions = None;
        }
        // A single sentence can be over before the track list arrives.
        // Start the child paused, and wait for the selected track to be
        // acknowledged on that decoder before releasing its clock.
        if matches!(self.prepared.kind, Kind::Exchange)
            && release_exchange(self.waiting_for_captions, replay)?
        {
            video
                .apply_command(PlaybackCommand::SetPaused(false))
                .ok()?;
            self.waiting_for_captions = None;
            player.story.busy = false;
        }
        if let Some(flow) = &mut self.flow
            && let Some(task) = flow.advance(
                replay.elapsed_ms,
                finished,
                connection,
                visit,
                &self.point,
            )?
        {
            return Some(task);
        }
        let cadence = if let Some(schedule) = &mut self.schedule {
            schedule.advance(
                player,
                &self.prepared,
                connection,
                visit,
                now_us?,
            )?
        } else {
            Task::none()
        };
        if self.checking.is_some() || self.last_verified.elapsed() < RECHECK {
            return Some(cadence);
        }
        self.checking = Some(Instant::now());
        let reel = self.prepared.reel.clone();
        let token = reel.id;
        let connection = connection.clone();
        Some(Task::batch([
            cadence,
            Task::perform(
                async move { connection.range(&reel, 0, 0).await.is_ok() },
                move |allowed| msg(visit, Event::Guard(token, allowed)),
            ),
        ]))
    }
}

#[test]
fn story_exchange_waits_for_captions_and_returns_on_track_unload() {
    let waiting = Some(Instant::now());
    let mut replay = Replay {
        clips: 1,
        moments: vec![],
        duration_ms: 1_780,
        elapsed_ms: 0,
        paused: true,
        captions: None,
    };
    for (paused, captions) in [
        (false, None),
        (true, None),
        (true, Some(false)),
        (false, Some(true)),
    ] {
        replay.paused = paused;
        replay.captions = captions;
        replay.elapsed_ms = 33;
        assert_eq!(release_exchange(waiting, &mut replay), Some(false));
        assert!(replay.paused);
        assert_eq!(replay.elapsed_ms, 0);
    }
    replay.paused = true;
    replay.captions = Some(true);
    assert_eq!(release_exchange(waiting, &mut replay), Some(true));

    // The viewer can still pause, turn captions off, or turn them back on.
    assert_eq!(release_exchange(None, &mut replay), Some(false));
    replay.paused = false;
    replay.elapsed_ms = 700;
    replay.captions = Some(false);
    assert_eq!(release_exchange(None, &mut replay), Some(false));
    assert!(!replay.paused);
    assert_eq!(replay.elapsed_ms, 700);
    replay.captions = Some(true);
    assert_eq!(release_exchange(None, &mut replay), Some(false));

    // The real decoder dropped the track list at its last 1.700 s
    // observation, before the terminal event for a 1.767 s file.
    replay.elapsed_ms = 1_700;
    replay.captions = None;
    assert_eq!(release_exchange(None, &mut replay), None);
}

#[test]
fn story_edit_ends_only_on_a_confirmed_tail_or_elapsed_window() {
    use ferrex_player_playback::contract::{
        EventSequence, PlaybackCapabilities, PlaybackTarget,
    };
    let mut snapshot = PlaybackSnapshot::new(
        SessionGeneration::INITIAL,
        PlaybackTarget::MPV_VULKAN_COMPOSITED,
        PlaybackCapabilities::default(),
    );
    snapshot.position = Duration::from_millis(89_900);
    snapshot.state = PlaybackState::Ended;
    snapshot.end_reason = Some(EndReason::Eof);
    assert_eq!(completed_window(&snapshot, 90_000), None);
    snapshot.last_position_sequence = Some(EventSequence::new(32));
    assert_eq!(completed_window(&snapshot, 90_000), Some(true));
    snapshot.end_reason = Some(EndReason::Closed);
    assert_eq!(completed_window(&snapshot, 90_000), None);
    snapshot.end_reason = Some(EndReason::Eof);
    snapshot.position = Duration::from_millis(20_000);
    assert_eq!(completed_window(&snapshot, 90_000), None);
    snapshot.state = PlaybackState::Playing;
    assert_eq!(completed_window(&snapshot, 90_000), Some(false));
    snapshot.position = Duration::from_millis(90_000);
    assert_eq!(completed_window(&snapshot, 90_000), Some(true));
}

/// Uses the repository's synthetic moving colour patches, a real loopback
/// listener, and libmpv. The API tests separately cover MP4 range admission.
#[cfg(all(test, feature = "mpv"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires linked libmpv and FERREX_TEST_NULL_OUTPUT=1"]
async fn story_native_eof_and_back_restore_the_original_paused_decoder() {
    // In this fixture 2 seconds lands on a frame. At 2.4 seconds mpv can
    // first report the requested offset and then the frame at 2.417.
    for start_ms in [2_000, 2_400] {
        check_paused_return(start_ms).await;
    }
}

#[cfg(all(test, feature = "mpv"))]
async fn check_paused_return(start_ms: u64) {
    use ferrex_player_playback::{
        contract::BackendRequest, video::open_playback_session,
    };
    assert_eq!(std::env::var("FERREX_TEST_NULL_OUTPUT").as_deref(), Ok("1"));
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ferrex-transcode/src/hardware/films/hd.mkv")
        .canonicalize()
        .unwrap();
    let file = PlaybackSource::new(url::Url::from_file_path(&path).unwrap())
        .with_start_paused(true);
    let (mut state, id, source) = super::tests::fixture().await;
    let player = &mut state.domains.player.state;
    player.test_snapshot = None;
    player.backend_request = BackendRequest::NativeWindowProbe;
    player.video_opt = Some(
        open_playback_session(
            &file,
            Duration::from_millis(start_ms),
            player.playback_generation,
            player.backend_request,
        )
        .unwrap(),
    );
    player.set_playback_source(file);
    let mut visit = state.story.visit.take().unwrap();
    assert_eq!(visit.id, id);
    drop(visit.receive(&mut state, Event::Source(Ok(source.clone()))));
    let attempt = state.domains.player.state.playback_attempt;
    let owner = state
        .domains
        .player
        .state
        .video_opt
        .as_ref()
        .unwrap()
        .native_owner_identity();
    let mut anchor = None;
    #[derive(Clone, Copy, PartialEq)]
    enum Exit {
        PendingRead,
        Back,
        Eof,
    }
    for exit in [Exit::PendingRead, Exit::Back, Exit::Eof] {
        let player = &mut state.domains.player.state;
        let deadline = Instant::now() + Duration::from_secs(6);
        let point = loop {
            player.video_opt.as_mut().unwrap().synchronize_snapshot();
            if let Some(point) = ReturnPoint::capture(player, true) {
                break point;
            }
            assert!(Instant::now() < deadline, "parent failed to pause");
            tokio::time::sleep(Duration::from_millis(1)).await;
        };
        let position = player.playback_snapshot().unwrap().position;
        let expected = *anchor.get_or_insert(position);
        assert_eq!(position, expected);
        assert!(point.position_ms().abs_diff(start_ms) <= 100);
        let generation = player.playback_generation;
        let bytes = std::fs::read(&path).unwrap();
        let length = bytes.len() as u64;
        let began = Arc::new(tokio::sync::Notify::new());
        let started = began.clone();
        let dropped = Arc::new(tokio::sync::Notify::new());
        let stopped = dropped.clone();
        let local =
            LocalResource::start(length, "video/x-matroska", move |lo, hi| {
                let chunk = bytes[lo as usize..=hi as usize].to_vec();
                let (started, stopped) = (started.clone(), stopped.clone());
                async move {
                    if exit == Exit::PendingRead {
                        struct Reading(Arc<tokio::sync::Notify>);
                        impl Drop for Reading {
                            fn drop(&mut self) {
                                self.0.notify_one();
                            }
                        }
                        let _reading = Reading(stopped);
                        started.notify_one();
                        tokio::time::sleep(Duration::from_secs(12)).await;
                    }
                    Ok(chunk)
                }
            })
            .await
            .unwrap();
        drop(visit.action(&mut state, Action::Open));
        let prepared = Arc::new(Prepared {
            kind: Kind::Replay(StoryPreview {
                file_id: source.file_id,
                revision: source.revision.clone(),
                position_ms: point.position_ms(),
                mode: StoryMode::Callback,
                include_earlier: false,
                query: None,
                offset: 0,
                language: None,
                audio_language: None,
            }),
            point,
            local,
            verified: Instant::now(),
            reel: StoryReel {
                id: Uuid::new_v4(),
                bytes: length,
                clips: 1,
                duration_ms: 15_000,
                moments: vec![],
                next_offset: None,
            },
        });
        let player = &mut state.domains.player.state;
        visit.active = Some(Active::start(player, prepared).unwrap());
        visit.generation = player.playback_generation;
        if exit == Exit::PendingRead {
            tokio::time::timeout(Duration::from_secs(6), began.notified())
                .await
                .expect("native child must request media");
            let at = Instant::now();
            drop(visit.action(&mut state, Action::Back));
            tokio::time::timeout(Duration::from_secs(3), dropped.notified())
                .await
                .expect("return must cancel the pending range");
            assert!(at.elapsed() < Duration::from_secs(6));
            let decoder =
                state.domains.player.state.video_opt.as_ref().unwrap();
            assert_eq!(decoder.native_owner_identity(), owner);
            assert_eq!(decoder.snapshot().position, expected);
            assert!(decoder.snapshot().is_paused());
            assert!(decoder.story_snapshot().is_none());
            continue;
        }
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut moving = false;
        while visit.active.is_some() {
            let player = &mut state.domains.player.state;
            let s = player.playback_snapshot().unwrap();
            assert!(s.is_paused());
            assert_eq!(s.generation, generation);
            assert_eq!(s.position, expected);
            let decoder = player.video_opt.as_mut().unwrap();
            let child = decoder.story_snapshot().unwrap();
            assert_ne!(child.generation, generation);
            if !moving && child.is_playing() && child.position > Duration::ZERO
            {
                moving = true;
                if exit == Exit::Eof {
                    decoder
                        .apply_command(PlaybackCommand::SeekAbsolute(
                            Duration::from_millis(9_500),
                        ))
                        .unwrap();
                } else {
                    use crate::domains::player::update::update_player;
                    state.story.visit = Some(visit);
                    let pointer = iced::Point::new(125., 80.);
                    for (event, visible) in [
                        (PlayerMessage::MouseMoved(pointer), true),
                        (PlayerMessage::MouseMoved(pointer), false),
                        (PlayerMessage::VideoClicked, true),
                        (PlayerMessage::ShowControls, true),
                    ] {
                        let controls = &mut state.domains.player.state.story;
                        controls.show_replay_controls(
                            Instant::now() - Duration::from_secs(5),
                        );
                        assert!(!controls.replay_controls_visible());
                        drop(update_player(&mut state, event));
                        assert_eq!(
                            state
                                .domains
                                .player
                                .state
                                .story
                                .replay_controls_visible(),
                            visible,
                        );
                    }
                    drop(update_player(
                        &mut state,
                        PlayerMessage::SetVolume(0.35),
                    ));
                    drop(update_player(
                        &mut state,
                        PlayerMessage::SetMuted(true),
                    ));
                    visit = state.story.visit.take().unwrap();
                    drop(visit.action(&mut state, Action::Back));
                    break;
                }
            }
            drop(visit.poll(&mut state));
            assert!(Instant::now() < deadline, "replay did not end");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(moving);
        let decoder = state.domains.player.state.video_opt.as_mut().unwrap();
        loop {
            decoder.synchronize_snapshot();
            if decoder.snapshot().muted
                && (decoder.snapshot().volume - 0.35).abs() < 0.001
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the original must retain local mute and volume"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(decoder.snapshot().position, expected);
        let player = &state.domains.player.state;
        assert_eq!(player.playback_attempt, attempt);
        assert_eq!(
            player.video_opt.as_ref().unwrap().native_owner_identity(),
            owner
        );
        assert_eq!(player.playback_generation, generation);
        assert!(player.pending_eof.is_none());
        assert!(player.ordinary_observations.is_empty());
        assert!(player.story.replay.is_none());
        assert!(
            player
                .video_opt
                .as_ref()
                .unwrap()
                .story_snapshot()
                .is_none()
        );
    }
}
