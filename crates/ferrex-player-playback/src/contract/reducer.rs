use super::{
    PlaybackEvent, PlaybackEventEnvelope, PlaybackPositionObservation,
    PlaybackSnapshot, PlaybackState, PresenterEvent, PresenterState,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reduction {
    Applied,
    IgnoredStaleGeneration,
    IgnoredDuplicateOrOutOfOrder,
}

/// Apply one ordered, generation-scoped backend event to the player snapshot.
///
/// Adapters may emit duplicate events, and late callbacks may survive session
/// replacement. This reducer rejects both without mutating the snapshot.
pub fn reduce_event(
    snapshot: &mut PlaybackSnapshot,
    envelope: PlaybackEventEnvelope,
) -> Reduction {
    if envelope.generation != snapshot.generation {
        return Reduction::IgnoredStaleGeneration;
    }

    if snapshot
        .last_sequence
        .is_some_and(|last| envelope.sequence <= last)
    {
        return Reduction::IgnoredDuplicateOrOutOfOrder;
    }

    snapshot.last_sequence = Some(envelope.sequence);

    // The shell sees coalesced snapshots. Preserve the interruption even
    // when a seek, pause, or buffer stall begins and ends in a single poll.
    if match &envelope.event {
        PlaybackEvent::StateChanged(state) => snapshot.state != *state,
        PlaybackEvent::BufferChanged(buffer) => {
            snapshot.buffer.buffering != buffer.buffering
        }
        PlaybackEvent::SpeedChanged(speed) => snapshot.speed != *speed,
        PlaybackEvent::PositionChanged(position) => {
            *position < snapshot.position
        }
        PlaybackEvent::SeekPreviewed { .. }
        | PlaybackEvent::SeekCompleted { .. }
        | PlaybackEvent::SeekRejected
        | PlaybackEvent::Ended(_)
        | PlaybackEvent::Error(_)
        | PlaybackEvent::Presenter(PresenterEvent::Failure(_)) => true,
        PlaybackEvent::Presenter(PresenterEvent::StateChanged(state)) => {
            *state != snapshot.presenter
        }
        _ => false,
    } {
        snapshot.last_continuity_break = Some(envelope.sequence);
    }

    if snapshot.state == PlaybackState::Playing
        && snapshot.first_playing_position.is_none()
        && let PlaybackEvent::PositionChanged(position)
        | PlaybackEvent::SeekCompleted { position } = &envelope.event
    {
        snapshot.first_playing_position = Some(PlaybackPositionObservation {
            sequence: envelope.sequence,
            position: *position,
        });
    }

    match envelope.event {
        PlaybackEvent::StateChanged(state) => {
            snapshot.state = state;
            if matches!(
                state,
                PlaybackState::Seeking
                    | PlaybackState::Loading
                    | PlaybackState::Stopping
            ) {
                snapshot.last_seek_completion_sequence = None;
                snapshot.last_seek_landing = None;
            }
            if !matches!(state, PlaybackState::Ended) {
                snapshot.end_reason = None;
            }
            if !matches!(state, PlaybackState::Failed) {
                snapshot.last_error = None;
            }
        }
        PlaybackEvent::PositionChanged(position) => {
            snapshot.position = position;
            snapshot.last_position_sequence = Some(envelope.sequence);
        }
        PlaybackEvent::SeekPreviewed { position } => {
            snapshot.position = position;
            snapshot.last_position_sequence = None;
            snapshot.last_seek_completion_sequence = None;
            snapshot.last_seek_landing = None;
            snapshot.native_sample = None;
        }
        PlaybackEvent::SeekCompleted { position } => {
            snapshot.position = position;
            snapshot.last_position_sequence = Some(envelope.sequence);
            snapshot.last_seek_completion_sequence = Some(envelope.sequence);
            snapshot.last_seek_landing = Some(position);
        }
        PlaybackEvent::SeekRejected => {
            snapshot.last_rejected_seek = Some(envelope.sequence);
        }
        PlaybackEvent::DurationChanged(duration) => {
            snapshot.duration = duration;
        }
        PlaybackEvent::BufferChanged(buffer) => {
            snapshot.buffer = buffer;
        }
        PlaybackEvent::TracksChanged(mut tracks) => {
            tracks.normalize_selections();
            snapshot.tracks = tracks;
        }
        PlaybackEvent::ChaptersChanged(chapters) => {
            snapshot.chapters = chapters;
            if snapshot.current_chapter.as_ref().is_some_and(|selected| {
                !snapshot
                    .chapters
                    .iter()
                    .any(|chapter| &chapter.id == selected)
            }) {
                snapshot.current_chapter = None;
            }
        }
        PlaybackEvent::ChapterChanged(chapter) => {
            snapshot.current_chapter = chapter.filter(|selected| {
                snapshot
                    .chapters
                    .iter()
                    .any(|chapter| &chapter.id == selected)
            });
        }
        PlaybackEvent::EditionsChanged(editions) => {
            snapshot.editions = editions;
            if snapshot.current_edition.as_ref().is_some_and(|selected| {
                !snapshot
                    .editions
                    .iter()
                    .any(|edition| &edition.id == selected)
            }) {
                snapshot.current_edition = None;
            }
        }
        PlaybackEvent::EditionChanged(edition) => {
            snapshot.current_edition = edition.filter(|selected| {
                snapshot
                    .editions
                    .iter()
                    .any(|edition| &edition.id == selected)
            });
        }
        PlaybackEvent::VideoParametersChanged(video) => {
            snapshot.video = video;
        }
        PlaybackEvent::CapabilitiesChanged(capabilities) => {
            snapshot.capabilities = capabilities;
        }
        PlaybackEvent::VolumeChanged(volume) => {
            snapshot.volume = volume.clamp(0.0, 1.0);
        }
        PlaybackEvent::MutedChanged(muted) => {
            snapshot.muted = muted;
        }
        PlaybackEvent::SpeedChanged(speed) => {
            if speed.is_finite() && speed > 0.0 {
                snapshot.speed = speed;
            }
        }
        PlaybackEvent::ContentFitChanged(content_fit) => {
            snapshot.content_fit = content_fit;
        }
        PlaybackEvent::FullscreenChanged(fullscreen) => {
            snapshot.fullscreen = fullscreen;
        }
        PlaybackEvent::Ended(reason) => {
            snapshot.state = PlaybackState::Ended;
            snapshot.end_reason = Some(reason);
        }
        PlaybackEvent::Error(error) => {
            snapshot.state = PlaybackState::Failed;
            snapshot.last_error = Some(error);
        }
        PlaybackEvent::Notice(message) => {
            snapshot.notice = Some((envelope.sequence, message));
        }
        PlaybackEvent::Presenter(event) => match event {
            PresenterEvent::StateChanged(state) => {
                snapshot.presenter = state;
            }
            PresenterEvent::GeometryChanged(geometry) => {
                snapshot.presenter_geometry = geometry;
            }
            PresenterEvent::FullscreenChanged(fullscreen) => {
                snapshot.fullscreen = fullscreen;
            }
            PresenterEvent::Failure(error) => {
                snapshot.presenter = PresenterState::Failed;
                snapshot.state = PlaybackState::Failed;
                snapshot.last_error = Some(error);
            }
        },
        PlaybackEvent::Fallback(reason) => {
            record_fallback(snapshot, reason);
        }
    }

    Reduction::Applied
}

fn record_fallback(
    snapshot: &mut PlaybackSnapshot,
    reason: super::FallbackReason,
) {
    // These are diagnostics (including HDR to SDR). A renderer event cannot
    // change the presentation target owned by a running session.
    snapshot.last_fallback = Some(reason.clone());
    if snapshot.fallback_chain.last() != Some(&reason) {
        snapshot.fallback_chain.push(reason);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::contract::{
        AudioTrack, Chapter, ChapterId, Edition, EditionId, EventSequence,
        FallbackReason, FallbackReasonCode, GeometryRevision, LogicalRect,
        PlaybackCapabilities, PlaybackEvent, PlaybackEventEnvelope,
        PlaybackTarget, PresenterEvent, SessionGeneration, SubtitleKind,
        SubtitleTrack, SurfaceGeometry, TrackCatalog, TrackId, VideoParameters,
    };

    fn snapshot() -> PlaybackSnapshot {
        PlaybackSnapshot::new(
            SessionGeneration::new(7),
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            PlaybackCapabilities::default(),
        )
    }

    fn event(sequence: u64, event: PlaybackEvent) -> PlaybackEventEnvelope {
        PlaybackEventEnvelope {
            generation: SessionGeneration::new(7),
            sequence: EventSequence::new(sequence),
            event,
        }
    }

    #[test]
    fn first_playing_position_retains_zero_from_collapsed_native_history() {
        let mut state = snapshot();
        reduce_event(
            &mut state,
            event(1, PlaybackEvent::StateChanged(PlaybackState::Playing)),
        );
        for seconds in 0..=3 {
            reduce_event(
                &mut state,
                event(
                    seconds + 2,
                    PlaybackEvent::PositionChanged(Duration::from_secs(
                        seconds,
                    )),
                ),
            );
        }
        assert_eq!(state.position, Duration::from_secs(3));
        assert_eq!(
            state.first_playing_position,
            Some(PlaybackPositionObservation {
                sequence: EventSequence::new(2),
                position: Duration::ZERO,
            })
        );
        reduce_event(
            &mut state,
            event(6, PlaybackEvent::StateChanged(PlaybackState::Seeking)),
        );
        reduce_event(
            &mut state,
            event(
                7,
                PlaybackEvent::SeekCompleted {
                    position: Duration::from_secs(3),
                },
            ),
        );
        assert_eq!(
            state.first_playing_position.unwrap().position,
            Duration::ZERO
        );
    }

    #[test]
    fn first_playing_position_requires_fresh_event_after_playing_transition() {
        let mut state = snapshot();
        reduce_event(
            &mut state,
            event(1, PlaybackEvent::StateChanged(PlaybackState::Loading)),
        );
        reduce_event(
            &mut state,
            event(2, PlaybackEvent::PositionChanged(Duration::ZERO)),
        );
        reduce_event(
            &mut state,
            event(3, PlaybackEvent::PositionChanged(Duration::from_secs(3))),
        );
        reduce_event(
            &mut state,
            event(4, PlaybackEvent::StateChanged(PlaybackState::Playing)),
        );
        assert!(state.first_playing_position.is_none());
        reduce_event(
            &mut state,
            event(5, PlaybackEvent::PositionChanged(Duration::from_secs(3))),
        );
        assert_eq!(
            state.first_playing_position,
            Some(PlaybackPositionObservation {
                sequence: EventSequence::new(5),
                position: Duration::from_secs(3),
            })
        );
    }

    #[test]
    fn first_playing_position_ignores_stale_duplicate_and_resets_with_generation()
     {
        let mut state = snapshot();
        reduce_event(
            &mut state,
            event(2, PlaybackEvent::StateChanged(PlaybackState::Playing)),
        );
        for sequence in [1, 2] {
            assert_eq!(
                reduce_event(
                    &mut state,
                    event(
                        sequence,
                        PlaybackEvent::PositionChanged(Duration::ZERO)
                    )
                ),
                Reduction::IgnoredDuplicateOrOutOfOrder
            );
        }
        let mut stale =
            event(3, PlaybackEvent::PositionChanged(Duration::ZERO));
        stale.generation = SessionGeneration::new(6);
        assert_eq!(
            reduce_event(&mut state, stale),
            Reduction::IgnoredStaleGeneration
        );
        assert!(state.first_playing_position.is_none());
        reduce_event(
            &mut state,
            event(
                3,
                PlaybackEvent::SeekCompleted {
                    position: Duration::from_secs(3),
                },
            ),
        );
        assert_eq!(
            state.first_playing_position.unwrap().sequence,
            EventSequence::new(3)
        );
        let mut next = PlaybackSnapshot::new(
            SessionGeneration::new(8),
            state.target,
            state.capabilities,
        );
        assert!(next.first_playing_position.is_none());
        for (sequence, event) in [
            (1, PlaybackEvent::StateChanged(PlaybackState::Playing)),
            (2, PlaybackEvent::PositionChanged(Duration::from_secs(3))),
        ] {
            reduce_event(
                &mut next,
                PlaybackEventEnvelope {
                    generation: SessionGeneration::new(8),
                    sequence: EventSequence::new(sequence),
                    event,
                },
            );
        }
        assert_eq!(
            next.first_playing_position.unwrap().position,
            Duration::from_secs(3)
        );
    }

    #[test]
    fn generic_newer_position_is_not_seek_completion_and_stale_completion_is_rejected()
     {
        let mut state = snapshot();
        reduce_event(
            &mut state,
            event(
                100,
                PlaybackEvent::PositionChanged(Duration::from_secs(123)),
            ),
        );
        assert_eq!(state.last_position_sequence, Some(EventSequence::new(100)));
        assert_eq!(state.last_seek_completion_sequence, None);
        reduce_event(
            &mut state,
            event(
                101,
                PlaybackEvent::SeekCompleted {
                    position: Duration::from_secs(42),
                },
            ),
        );
        assert_eq!(state.position, Duration::from_secs(42));
        assert_eq!(
            state.last_seek_completion_sequence,
            Some(EventSequence::new(101))
        );
        let mut stale = event(
            102,
            PlaybackEvent::SeekCompleted {
                position: Duration::from_secs(999),
            },
        );
        stale.generation = SessionGeneration::new(6);
        reduce_event(&mut state, stale);
        reduce_event(
            &mut state,
            event(
                100,
                PlaybackEvent::SeekCompleted {
                    position: Duration::from_secs(999),
                },
            ),
        );
        assert_eq!(state.position, Duration::from_secs(42));
        assert_eq!(
            state.last_seek_completion_sequence,
            Some(EventSequence::new(101))
        );
        reduce_event(
            &mut state,
            event(103, PlaybackEvent::StateChanged(PlaybackState::Seeking)),
        );
        reduce_event(
            &mut state,
            event(104, PlaybackEvent::PositionChanged(Duration::from_secs(43))),
        );
        assert_eq!(
            state.last_seek_completion_sequence, None,
            "new seek invalidates prior completion even when its reply was drained immediately before command dispatch"
        );
    }

    #[test]
    fn landing_survives_coalesced_positions_and_rejection_is_never_a_landing() {
        let mut state = snapshot();
        let landing = Duration::from_millis(89_200);
        reduce_event(
            &mut state,
            event(1, PlaybackEvent::SeekCompleted { position: landing }),
        );
        reduce_event(
            &mut state,
            event(2, PlaybackEvent::PositionChanged(Duration::from_secs(91))),
        );
        assert_eq!(state.last_seek_landing, Some(landing));
        assert_eq!(state.position, Duration::from_secs(91));
        reduce_event(
            &mut state,
            event(3, PlaybackEvent::StateChanged(PlaybackState::Seeking)),
        );
        reduce_event(&mut state, event(4, PlaybackEvent::SeekRejected));
        assert_eq!(state.last_rejected_seek, Some(EventSequence::new(4)));
        assert!(state.last_seek_landing.is_none());
        assert!(state.last_seek_completion_sequence.is_none());
    }

    #[test]
    fn duplicate_and_out_of_order_events_are_ignored() {
        let mut snapshot = snapshot();

        assert_eq!(
            reduce_event(
                &mut snapshot,
                event(
                    3,
                    PlaybackEvent::PositionChanged(Duration::from_secs(30))
                )
            ),
            Reduction::Applied
        );
        assert_eq!(
            reduce_event(
                &mut snapshot,
                event(
                    3,
                    PlaybackEvent::PositionChanged(Duration::from_secs(99))
                )
            ),
            Reduction::IgnoredDuplicateOrOutOfOrder
        );
        assert_eq!(
            reduce_event(
                &mut snapshot,
                event(
                    2,
                    PlaybackEvent::PositionChanged(Duration::from_secs(10))
                )
            ),
            Reduction::IgnoredDuplicateOrOutOfOrder
        );

        assert_eq!(snapshot.position, Duration::from_secs(30));
        assert_eq!(snapshot.last_sequence, Some(EventSequence::new(3)));
    }

    #[test]
    fn events_from_replaced_sessions_are_ignored() {
        let mut snapshot = snapshot();
        let stale = PlaybackEventEnvelope {
            generation: SessionGeneration::new(6),
            sequence: EventSequence::FIRST,
            event: PlaybackEvent::StateChanged(PlaybackState::Playing),
        };

        assert_eq!(
            reduce_event(&mut snapshot, stale),
            Reduction::IgnoredStaleGeneration
        );
        assert_eq!(snapshot.state, PlaybackState::Idle);
        assert_eq!(snapshot.last_sequence, None);
    }

    #[test]
    fn missing_optional_values_clear_stale_snapshot_data() {
        let mut snapshot = snapshot();
        snapshot.duration = Some(Duration::from_secs(100));
        snapshot.video = Some(VideoParameters {
            width: Some(1920),
            height: Some(1080),
            ..VideoParameters::default()
        });

        reduce_event(
            &mut snapshot,
            event(1, PlaybackEvent::DurationChanged(None)),
        );
        reduce_event(
            &mut snapshot,
            event(2, PlaybackEvent::VideoParametersChanged(None)),
        );

        assert_eq!(snapshot.duration, None);
        assert_eq!(snapshot.video, None);
    }

    #[test]
    fn track_selection_is_identity_based_and_normalized_on_reload() {
        let mut snapshot = snapshot();
        let audio_id = TrackId::new("audio:eng:main");
        let subtitle_id = TrackId::new("subtitle:eng:forced");
        let missing_id = TrackId::new("subtitle:stale-index");
        let catalog = TrackCatalog {
            audio: vec![AudioTrack {
                role: Default::default(),
                playable: true,
                id: audio_id.clone(),
                title: Some("Main".into()),
                language: Some("eng".into()),
                codec: Some("aac".into()),
                channels: Some(2),
                sample_rate: Some(48_000),
                is_default: true,
                is_forced: false,
            }],
            subtitles: vec![SubtitleTrack {
                hearing_impaired: false,
                playable: true,
                id: subtitle_id,
                title: Some("Forced".into()),
                language: Some("eng".into()),
                codec: Some("ass".into()),
                kind: SubtitleKind::Text,
                is_default: false,
                is_forced: true,
                is_external: false,
            }],
            selected_audio: Some(audio_id.clone()),
            selected_subtitle: Some(missing_id),
        };

        reduce_event(
            &mut snapshot,
            event(1, PlaybackEvent::TracksChanged(catalog)),
        );

        assert_eq!(snapshot.tracks.selected_audio, Some(audio_id));
        assert_eq!(snapshot.tracks.selected_subtitle, None);
    }

    #[test]
    fn chapter_and_edition_selection_is_normalized_against_owned_catalogs() {
        let mut snapshot = snapshot();
        let chapter_id = ChapterId::new("chapter:opening");
        let edition_id = EditionId::new("edition:extended");

        reduce_event(
            &mut snapshot,
            event(
                1,
                PlaybackEvent::ChaptersChanged(vec![Chapter {
                    id: chapter_id.clone(),
                    title: Some("Opening".to_string()),
                    start: Duration::ZERO,
                    end: None,
                }]),
            ),
        );
        reduce_event(
            &mut snapshot,
            event(
                2,
                PlaybackEvent::EditionsChanged(vec![Edition {
                    id: edition_id.clone(),
                    title: Some("Extended".to_string()),
                    is_default: true,
                }]),
            ),
        );
        reduce_event(
            &mut snapshot,
            event(3, PlaybackEvent::ChapterChanged(Some(chapter_id.clone()))),
        );
        reduce_event(
            &mut snapshot,
            event(4, PlaybackEvent::EditionChanged(Some(edition_id.clone()))),
        );

        assert_eq!(snapshot.current_chapter, Some(chapter_id));
        assert_eq!(snapshot.current_edition, Some(edition_id));

        reduce_event(
            &mut snapshot,
            event(5, PlaybackEvent::ChaptersChanged(Vec::new())),
        );
        reduce_event(
            &mut snapshot,
            event(6, PlaybackEvent::EditionsChanged(Vec::new())),
        );
        assert_eq!(snapshot.current_chapter, None);
        assert_eq!(snapshot.current_edition, None);
    }

    #[test]
    fn presenter_failure_ends_this_session_without_a_new_target() {
        let mut snapshot = snapshot();
        snapshot.target = PlaybackTarget::MPV_INTEGRATED;
        let error = crate::contract::PlaybackError::new(
            crate::contract::PlaybackErrorKind::Presenter,
            "attachment failed",
        );
        reduce_event(
            &mut snapshot,
            event(
                1,
                PlaybackEvent::Presenter(PresenterEvent::Failure(
                    error.clone(),
                )),
            ),
        );
        assert_eq!(snapshot.state, PlaybackState::Failed);
        assert_eq!(snapshot.presenter, PresenterState::Failed);
        assert_eq!(snapshot.last_error, Some(error));
        assert_eq!(snapshot.target, PlaybackTarget::MPV_INTEGRATED);
        assert!(snapshot.fallback_chain.is_empty());
    }

    #[test]
    fn presentation_diagnostics_do_not_retarget_a_live_session() {
        let mut snapshot = snapshot();
        let geometry = SurfaceGeometry::new(
            GeometryRevision::new(4),
            LogicalRect::new(10.0, 20.0, 1280.0, 720.0),
            Some(LogicalRect::new(10.0, 20.0, 1280.0, 700.0)),
            1.5,
        );
        let sdr = FallbackReason {
            code: FallbackReasonCode::MissingCapability,
            from: Some(PlaybackTarget::MPV_VULKAN_COMPOSITED),
            to: PlaybackTarget::MPV_VULKAN_COMPOSITED,
            detail: "Display supports SDR output".to_string(),
        };
        let stale = FallbackReason {
            to: PlaybackTarget::MPV_NATIVE_WINDOW,
            ..sdr.clone()
        };
        reduce_event(
            &mut snapshot,
            event(
                1,
                PlaybackEvent::Presenter(PresenterEvent::GeometryChanged(
                    Some(geometry),
                )),
            ),
        );
        // Duplicate diagnostics coalesce. Even a stale diagnostic pointing
        // at a different output cannot move ownership of the playing source.
        reduce_event(
            &mut snapshot,
            event(2, PlaybackEvent::Fallback(sdr.clone())),
        );
        reduce_event(
            &mut snapshot,
            event(3, PlaybackEvent::Fallback(sdr.clone())),
        );
        reduce_event(
            &mut snapshot,
            event(4, PlaybackEvent::Fallback(stale.clone())),
        );

        assert_eq!(snapshot.presenter_geometry, Some(geometry));
        assert_eq!(snapshot.target, PlaybackTarget::MPV_VULKAN_COMPOSITED);
        assert_eq!(snapshot.fallback_chain, vec![sdr, stale.clone()]);
        assert_eq!(snapshot.last_fallback, Some(stale));

        reduce_event(
            &mut snapshot,
            event(
                5,
                PlaybackEvent::Presenter(PresenterEvent::GeometryChanged(None)),
            ),
        );
        assert_eq!(snapshot.presenter_geometry, None);
    }
}
