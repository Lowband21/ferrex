//! A short replay owns no ordinary viewing, queue, or progress clock. Even
//! if the shell stops polling, mpv reaches the end of a bounded EDL track.
use crate::{
    contract::{
        EndReason, PlaybackSnapshot, PlaybackSource, PlaybackState,
        SessionGeneration, TrackPreferenceIntent,
    },
    film,
    session::PlaybackSession,
    state::PlayerDomainState,
    story::{child_generation, open_child},
};
use ferrex_player_api::services::api::ApiService;
use std::{sync::Arc, time::Duration};
use url::Url;
use uuid::Uuid;

/// The stream is a fresh grant for the original file. Avoid changing the
/// ordinary player's film negotiation or inheriting its delivery identity.
#[derive(Clone)]
pub struct Excerpt(PlaybackSource);

impl std::fmt::Debug for Excerpt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Excerpt").finish_non_exhaustive()
    }
}

impl Excerpt {
    pub async fn prepare(
        api: Arc<dyn ApiService>,
        file: Uuid,
        start: Duration,
        length: Duration,
        tracks: Option<TrackPreferenceIntent>,
    ) -> Option<Self> {
        let url = Url::parse(&format!(
            "{}/api/v1/stream/{file}",
            api.base_url().trim_end_matches('/')
        ))
        .ok()?;
        let ticket = api.fetch_playback_ticket(&file.to_string()).await.ok()?;
        let mut source = film::authorized(url, ticket).ok()?;
        if let Some(tracks) = tracks {
            // A fresh account preference or dialogue rule must not override
            // a track choice made for the original in this same viewing.
            if source.playback_defaults().is_none() {
                source =
                    source.with_playback_defaults(Some(Default::default()));
            }
            source = source.with_dialogue(None).with_track_intent(Some(tracks));
        }
        Self::bound(source, start, length)
    }

    fn bound(
        source: PlaybackSource,
        start: Duration,
        length: Duration,
    ) -> Option<Self> {
        if !(Duration::from_secs(1)..=Duration::from_secs(6)).contains(&length)
        {
            return None;
        }
        let start = u64::try_from(start.as_millis()).ok()?;
        let length = u64::try_from(length.as_millis()).ok()?;
        start.checked_add(length)?;
        Some(Self(source.with_video_interval(Some(start), Some(length))))
    }

    pub fn play(self, player: &mut PlayerDomainState) -> Option<Replay> {
        let generation = child_generation()?;
        let parent = if let Some(video) = &mut player.video_opt {
            let s = video.snapshot();
            if s.generation != player.playback_generation
                || player.seeking
                || player.dragging
                || !(s.is_paused()
                    || (s.state == PlaybackState::Ended
                        && s.end_reason == Some(EndReason::Eof)))
            {
                return None;
            }
            let at = (s.generation, s.position, s.state);
            if !video.park_for_cut() {
                return None;
            }
            Some(at)
        } else {
            // Cancelling a slow continuation may have already released the
            // finished title. There is then no live decoder to park.
            if player.current_media_id.is_some() {
                return None;
            }
            None
        };
        let Some(mut child) = open_child(player, &self.0, generation) else {
            if let Some(video) = &mut player.video_opt {
                video.resume_from_cut();
            }
            return None;
        };
        if let Some(original) = player.video_opt.take() {
            child.isolate_story(original);
        }
        player.video_opt = Some(child);
        Some(Replay {
            generation,
            parent,
            paused_by_viewer: false,
        })
    }
}

/// A handle to exactly one private generation. A late close cannot take a
/// different child or replace a new selection with a parked decoder.
#[derive(Debug)]
pub struct Replay {
    generation: SessionGeneration,
    parent: Option<(SessionGeneration, Duration, PlaybackState)>,
    paused_by_viewer: bool,
}

impl Replay {
    pub fn snapshot<'a>(
        &self,
        player: &'a PlayerDomainState,
    ) -> Option<&'a PlaybackSnapshot> {
        let video = player.video_opt.as_ref()?;
        let child = video.story_snapshot().unwrap_or_else(|| video.snapshot());
        (child.generation == self.generation).then_some(child)
    }

    /// A temporary startup hold while tracks are chosen isn't a pause from
    /// the viewer. Only the latter may suspend the timeout on a stalled clip.
    pub fn paused_by_viewer(&self) -> bool {
        self.paused_by_viewer
    }

    /// A transport command here belongs to the short track, even when
    /// the session exposes a stationary parent to the rest of the player.
    pub fn toggle_pause(&mut self, player: &mut PlayerDomainState) {
        let Some(snapshot) = self.snapshot(player) else {
            return;
        };
        if !(snapshot.is_playing()
            || snapshot.is_paused() && self.paused_by_viewer)
        {
            return;
        }
        let pause = !snapshot.is_paused();
        if let Some(session) = &mut player.video_opt {
            self.paused_by_viewer = pause;
            session.set_paused(pause);
        }
    }

    /// Never reattach a private picture from a visit whose access expired.
    pub fn discard(self, player: &mut PlayerDomainState) {
        if self.snapshot(player).is_some() {
            drop(player.video_opt.take());
        }
    }

    pub fn restore(self, player: &mut PlayerDomainState) -> bool {
        if self.snapshot(player).is_none() {
            return false;
        }
        let parent = player
            .video_opt
            .as_mut()
            .and_then(PlaybackSession::take_story_parent);
        drop(player.video_opt.take());
        let Some((generation, position, state)) = self.parent else {
            return true;
        };
        let Some(mut original) = parent else {
            return false;
        };
        if player.playback_generation != generation
            || !original.resume_from_cut()
        {
            return false;
        }
        let s = original.snapshot();
        if s.generation != generation
            || s.state != state
            || (state == PlaybackState::Paused && position != s.position)
        {
            return false;
        }
        original.set_muted(player.is_muted);
        original.set_volume(player.volume);
        player.video_opt = Some(original);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_source_cannot_be_unbounded() {
        let source = || {
            PlaybackSource::new(
                Url::parse("https://example.test/stream").unwrap(),
            )
        };
        let at = Duration::from_millis(123_456);
        assert!(Excerpt::bound(source(), at, Duration::ZERO).is_none());
        assert!(
            Excerpt::bound(source(), at, Duration::from_millis(6001)).is_none()
        );
        assert!(
            Excerpt::bound(source(), Duration::MAX, Duration::from_secs(4))
                .is_none()
        );
        let excerpt =
            Excerpt::bound(source(), at, Duration::from_secs(6)).unwrap();
        assert_eq!(excerpt.0.video_interval, Some((123_456, 6000)));
    }
    #[cfg(all(feature = "mpv", feature = "test-support"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires linked libmpv and FERREX_TEST_NULL_OUTPUT=1"]
    async fn real_excerpt_returns_to_the_same_paused_or_finished_session() {
        use crate::{contract::BackendRequest, video::open_playback_session};
        use std::time::Instant;

        assert_eq!(
            std::env::var("FERREX_TEST_NULL_OUTPUT").as_deref(),
            Ok("1")
        );
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ferrex-transcode/src/hardware/films/hd.mkv")
            .canonicalize()
            .unwrap();
        let file = PlaybackSource::new(Url::from_file_path(path).unwrap());
        let generation = SessionGeneration::new(52);
        let backend = BackendRequest::NativeWindowProbe;
        for paused in [true, false] {
            let mut player = PlayerDomainState {
                playback_generation: generation,
                backend_request: backend,
                video_opt: Some(
                    open_playback_session(
                        &file.clone().with_start_paused(paused),
                        Duration::from_millis(2000),
                        generation,
                        backend,
                    )
                    .unwrap(),
                ),
                ..Default::default()
            };
            let deadline = Instant::now() + Duration::from_secs(18);
            let (anchor, owner) = loop {
                let session = player.video_opt.as_mut().unwrap();
                session.synchronize_snapshot();
                let sample = session.snapshot();
                let settled = if paused {
                    sample.is_paused()
                        && sample.last_position_sequence.is_some()
                        && session.story_position_ready()
                } else {
                    sample.state == PlaybackState::Ended
                        && sample.end_reason == Some(EndReason::Eof)
                };
                if settled {
                    break (sample.position, session.native_owner_identity());
                }
                assert!(
                    Instant::now() < deadline,
                    "parent never settled: {sample:?}"
                );
                tokio::time::sleep(Duration::from_millis(8)).await;
            };
            for interrupt in [true, false] {
                let clip = Excerpt::bound(
                    file.clone(),
                    Duration::from_millis(500),
                    Duration::from_millis(1500),
                )
                .unwrap();
                let replay = clip.play(&mut player).expect("park original");
                let limit = Instant::now() + Duration::from_secs(8);
                let mut saw_play = false;
                loop {
                    player.video_opt.as_mut().unwrap().synchronize_snapshot();
                    let child = replay.snapshot(&player).expect("child");
                    assert_ne!(child.generation, generation);
                    if child.is_playing()
                        && child.last_position_sequence.is_some()
                    {
                        saw_play = true;
                    }
                    let parent = player.playback_snapshot().unwrap();
                    assert_eq!(
                        (parent.generation, parent.position),
                        (generation, anchor)
                    );
                    if interrupt && saw_play {
                        break;
                    }
                    if child.state == PlaybackState::Ended {
                        assert_eq!(child.end_reason, Some(EndReason::Eof));
                        assert!(
                            saw_play,
                            "a playable excerpt has position observations"
                        );
                        assert!(
                            child
                                .duration
                                .unwrap()
                                .abs_diff(Duration::from_millis(1500))
                                < Duration::from_millis(100)
                        );
                        break;
                    }
                    assert!(
                        Instant::now() < limit,
                        "private clip stuck: {child:?}"
                    );
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                assert!(replay.restore(&mut player));
                let restored = player.video_opt.as_ref().unwrap();
                assert_eq!(restored.native_owner_identity(), owner);
                assert_eq!(restored.snapshot().position, anchor);
                assert_eq!(restored.snapshot().is_paused(), paused);
                assert!(player.pending_eof.is_none());
                assert!(player.ordinary_observations.is_empty());
            }
        }
    }
}
