//! Keep the main decoder, its seek fence and tracks intact. Only the child
//! receives the EDL interval, so a scene ends independently of UI polling.
use super::*;
use ferrex_player_playback::contract::PlaybackCommand;

#[derive(Debug)]
pub(super) struct Preview {
    key: Key,
    paused: bool,
    started: Instant,
    target_ms: u64,
    end_ms: u64,
    point: Option<ReturnPoint>,
}

impl Preview {
    pub(super) fn preparing(&self, key: Key) -> bool {
        self.key == key && self.point.is_none()
    }
}

pub(super) fn start(
    state: &mut State,
    target_ms: u64,
    end_ms: u64,
) -> Task<DomainMessage> {
    let Some(key) = key(state) else {
        return Task::none();
    };
    let p = &mut state.domains.player.state;
    let paused = p.playback_snapshot().is_some_and(|s| s.is_paused());
    p.show_settings = false;
    p.cues.replaying = true;
    p.update_controls(true);
    state.ordinary_playback.cues.guard.interrupt();
    let task = if paused {
        Task::none()
    } else {
        update_player(state, PlayerMessage::Pause)
    };
    state.ordinary_playback.cues.preview = Some(Preview {
        key,
        paused,
        started: Instant::now(),
        target_ms,
        end_ms,
        point: None,
    });
    Task::batch([
        task,
        Task::perform(
            async { tokio::time::sleep(Duration::from_secs(4)).await },
            move |_| event(Kind::PauseTimeout(key)),
        ),
    ])
}

pub(super) fn poll(state: &mut State) {
    let Some(preview) = state.ordinary_playback.cues.preview.as_mut() else {
        return;
    };
    let p = &mut state.domains.player.state;
    if let Some(point) = &preview.point {
        if let Some(snapshot) =
            p.video_opt.as_ref().and_then(|v| v.story_snapshot())
            && snapshot.generation == point.child()
            && !matches!(
                snapshot.state,
                PlaybackState::Ended
                    | PlaybackState::Terminated
                    | PlaybackState::Failed
                    | PlaybackState::Stopping
            )
            && snapshot.presenter != PresenterState::Failed
            && snapshot.position.as_millis()
                < u128::from(preview.end_ms - preview.target_ms)
        {
            p.cues.replay_paused = snapshot.is_paused();
            return;
        }
        close(state);
        return;
    }
    if p.playback_snapshot().is_none_or(|s| {
        matches!(
            s.state,
            PlaybackState::Ended
                | PlaybackState::Stopping
                | PlaybackState::Failed
                | PlaybackState::Terminated
        )
    }) {
        // A genuine parent EOF won the race with the pause request.
        p.cues.replaying = false;
        state.ordinary_playback.cues.preview = None;
        return;
    }
    if let Some(point) = ReturnPoint::capture(p, preview.paused) {
        if point.start_extra_scene(
            p,
            preview.key.session,
            preview.target_ms,
            preview.end_ms,
        ) {
            preview.point = Some(point);
            return;
        }
    } else if preview.started.elapsed() < Duration::from_secs(4) {
        return;
    }
    p.show_track_notification(
        "Couldn’t start the scene. Your place is saved.".into(),
    );
    close(state);
}

pub(super) fn close(state: &mut State) {
    let Some(preview) = state.ordinary_playback.cues.preview.take() else {
        return;
    };
    let resume = key(state) == Some(preview.key);
    if let Some(active) = &mut state.ordinary_playback.cues.active {
        active.sample = None;
    }
    let p = &mut state.domains.player.state;
    if p.playback_attempt != preview.key.attempt
        || p.playback_generation.get() != preview.key.generation
    {
        return;
    }
    p.cues.replaying = false;
    p.cues.replay_paused = false;
    if let Some(point) = preview.point {
        let restored = if resume {
            point.restore(p)
        } else {
            point.restore_paused(p)
        };
        if !restored {
            p.stop_native_playback();
            p.show_track_notification(
                "Couldn’t return to video. Reopen to resume.".into(),
            );
        }
    } else if resume
        && !preview.paused
        && let Some(video) = &mut p.video_opt
    {
        video.set_paused(false);
    }
}

pub(super) fn intercept(
    state: &mut State,
    message: &PlayerMessage,
) -> Option<Task<DomainMessage>> {
    use PlayerMessage as M;
    let preparing = state
        .ordinary_playback
        .cues
        .preview
        .as_ref()?
        .point
        .is_none();
    let p = &mut state.domains.player.state;
    match message {
        // Before parking the parent its events still belong to ordinary playback.
        M::PlaybackEventsReady | M::PlaybackEnded { .. } | M::EndOfStream
            if preparing =>
        {
            return None;
        }
        M::Cue(Input {
            visit,
            action: Action::Back,
        }) if p.cues.visit == Some(*visit) => close(state),
        M::NavigateBack => close(state),
        M::Stop => {
            // The native host is closing. Leave the paused parent inside its
            // decoder so ordinary Stop can capture that exact sample and
            // retire both workers without first restoring playback.
            state.ordinary_playback.cues.preview = None;
            p.cues = Default::default();
            super::super::finish::exiting(state);
            return None;
        }
        M::PlaybackEventsReady => {
            if let Some(video) = &mut p.video_opt {
                video.synchronize_snapshot();
            }
            poll(state);
        }
        M::Play | M::Pause | M::PlayPause | M::VideoClicked => {
            if let Some(video) = &mut p.video_opt
                && let Some(s) = video.story_snapshot()
            {
                let pause = match message {
                    M::Play => false,
                    M::Pause => true,
                    _ => !s.is_paused(),
                };
                let _ = video.apply_command(PlaybackCommand::SetPaused(pause));
                p.update_controls(true);
            }
        }
        M::ToggleSubtitles | M::CycleSubtitleSimple => {
            if let Some(video) = &mut p.video_opt
                && let Some(s) = video.story_snapshot()
            {
                let track = if s.tracks.selected_subtitle.is_none() {
                    s.tracks.subtitles.first().map(|track| track.id.clone())
                } else {
                    None
                };
                let _ =
                    video.apply_command(PlaybackCommand::SelectSubtitle(track));
            }
        }
        M::Cue(_)
        | M::Story(_)
        | M::ProgressHeartbeat
        | M::PlaybackEnded { .. }
        | M::EndOfStream
        | M::Seek(_)
        | M::SeekBarPressed
        | M::SeekDone
        | M::SeekRelease
        | M::SeekTo(_)
        | M::SeekRelative(_)
        | M::SeekRelativeWithoutControls(_)
        | M::ChapterSelected(_)
        | M::EditionSelected(_)
        | M::AudioTrackSelected(_)
        | M::SubtitleTrackSelected(_)
        | M::CycleAudioTrack
        | M::CycleSubtitleTrack
        | M::ToggleSettings
        | M::ToggleQualityScale
        | M::ToggleSubtitleMenu
        | M::ToggleFilmDetails
        | M::QualitySelected(_)
        | M::SourceSelected(_)
        | M::OpenOutputPicker
        | M::ToggleQueue
        | M::NextEpisode
        | M::PreviousEpisode
        | M::QueueJump(..)
        | M::Reload => {}
        _ => return None,
    }
    Some(Task::none())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{advance, player};
    use super::*;
    use ferrex_player_playback::{
        channel_mode::OrdinaryObservationQueue, contract::PlaybackSource,
    };

    #[tokio::test]
    async fn closing_the_host_keeps_stop_distinct_from_returning_from_a_scene()
    {
        for parked in [false, true] {
            let (mut state, _) = player().await;
            advance(&mut state, 5, 12_100);
            let key = state.ordinary_playback.cues.active.as_ref().unwrap().key;
            let p = &mut state.domains.player.state;
            let Some(IdentifiedPlaybackBinding::Ordinary(binding)) =
                p.identified_playback.clone()
            else {
                panic!("missing ordinary binding");
            };
            p.ordinary_observations
                .insert(key.delivery, OrdinaryObservationQueue::new(binding));
            p.current_source = Some(PlaybackSource::new(
                "http://127.0.0.1:9/main".parse().unwrap(),
            ));
            p.test_snapshot.as_mut().unwrap().state = PlaybackState::Paused;
            let preview = |point| Preview {
                key,
                paused: false,
                started: Instant::now(),
                target_ms: 88_200,
                end_ms: 91_000,
                point,
            };
            if !parked {
                p.cues.replaying = true;
                state.ordinary_playback.cues.preview = Some(preview(None));
                assert!(
                    intercept(&mut state, &PlayerMessage::NavigateBack)
                        .is_some()
                );
                assert!(
                    state.domains.player.state.identified_playback.is_some()
                );
            }
            let p = &mut state.domains.player.state;
            let point = parked.then(|| ReturnPoint::capture(p, false).unwrap());
            p.cues.replaying = true;
            state.ordinary_playback.cues.preview = Some(preview(point));
            let _ = update_player(&mut state, PlayerMessage::Stop);
            let p = &state.domains.player.state;
            assert!(state.ordinary_playback.cues.preview.is_none());
            assert!(!p.cues.replaying);
            assert!(
                p.current_source.is_none() && p.identified_playback.is_none()
            );
            let pending =
                p.ordinary_observations[&key.delivery].pending().unwrap();
            assert_eq!(pending.terminal, OrdinaryViewingTerminal::Stop);
            assert_eq!(pending.position_ms, 12_100);
        }
    }
}
