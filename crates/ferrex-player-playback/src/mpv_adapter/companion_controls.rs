//! Native property queries and the existing serialized seek completion path.
use super::*;
use crate::companion_receiver::{
    EngineControlWitness, NativeAction, NativeEffect,
    control_probe::{PropertyProbe, PropertyStep},
};
use std::time::Instant;
use uuid::Uuid;
#[derive(Debug)]
pub(super) enum ControlProbe {
    Property(PropertyProbe),
    Seek {
        correlation: Uuid,
        request: MpvRequestId,
        deadline: Instant,
        baseline: EventSequence,
        saw_seek: bool,
    },
}
impl ControlProbe {
    fn correlation(&self) -> Uuid {
        match self {
            Self::Property(p) => p.correlation,
            Self::Seek { correlation, .. } => *correlation,
        }
    }
}
impl MpvPlaybackAdapter {
    pub(crate) fn retire_companion_requests(&mut self) {
        // Keep physical seek completion bookkeeping so ordinary queued local
        // seeks still run. Its callbacks can only produce actual engine facts;
        // the revoked companion probe cannot produce a new remote effect.
        self.companion_retired_requests.clear();
        self.companion_retired_requests.extend(
            self.companion_outstanding.iter().copied().filter(|id| {
                !matches!(
                    self.pending.get(id),
                    Some(PendingAction::Seek | PendingAction::SeekPosition(_))
                )
            }),
        );
        self.pending
            .retain(|id, _| !self.companion_retired_requests.contains(id));
        self.invalidate_companion_pause();
        self.invalidate_companion_control();
        self.retire_companion_start();
    }
    pub(crate) fn companion_requests_quiescent(&self) -> bool {
        self.companion_outstanding.is_empty()
            && self.companion_seek_requests.is_empty()
            && self.companion_start_quiescent()
    }
    pub(crate) fn companion_drain_failure(
        &self,
    ) -> Option<crate::companion_receiver::ExecutorDrainFailure> {
        self.companion_drain_failure
    }
    pub(super) fn is_companion_seek(&self, seek: MpvRequestId) -> bool {
        self.companion_seek_requests.contains(&seek)
    }
    pub(crate) fn backend_companion_revision(&self) -> Option<u64> {
        self.backend_control_revision
    }
    pub(super) fn advance_backend_control_fence(&mut self) {
        self.backend_control_revision =
            self.backend_control_revision.and_then(|n| n.checked_add(1));
        self.invalidate_companion_pause();
        self.invalidate_companion_control();
    }
    pub(super) fn companion_controls_busy(&self) -> bool {
        self.companion_control.is_some()
            || self.companion_control_result.is_some()
            || self.companion_start.is_some()
            || self.companion_start_result.is_some()
    }
    pub(crate) fn submit_companion_control(
        &mut self,
        correlation: Uuid,
        action: NativeAction,
        deadline: Instant,
    ) -> Result<(), ReceiverRejection> {
        if self.film_interrupted()
            || self.companion_controls_busy()
            || self.companion_pause.is_some()
            || self.companion_pause_result.is_some()
            || self.absolute_seeks.active.is_some()
        {
            return Err(ReceiverRejection::Busy);
        }
        if Instant::now() >= deadline {
            return Err(ReceiverRejection::Expired);
        }
        if let NativeAction::Seek(position) = action {
            if !self.film_takes_seeks() {
                return Err(ReceiverRejection::Busy);
            }
            let baseline = self
                .snapshot
                .last_position_sequence
                .ok_or(ReceiverRejection::Unsupported)?;
            self.submit_seek(SeekTarget::Absolute(position))
                .map_err(|_| ReceiverRejection::SubmissionFailed)?;
            let request = self
                .absolute_seeks
                .active
                .ok_or(ReceiverRejection::SubmissionFailed)?;
            self.film_sought(position);
            self.companion_outstanding.insert(request);
            self.companion_seek_requests.insert(request);
            self.companion_control = Some(ControlProbe::Seek {
                correlation,
                request,
                deadline,
                baseline,
                saw_seek: false,
            });
        } else {
            let (property, value, native_track) = match &action {
                NativeAction::Volume(level)
                    if level.is_finite() && (0.0..=1.0).contains(level) =>
                {
                    ("volume", MpvNode::Double(level * 100.0), None)
                }
                NativeAction::Muted(muted) => {
                    ("mute", MpvNode::Bool(*muted), None)
                }
                NativeAction::Audio(id) => {
                    let native = *self
                        .mapper
                        .audio_ids
                        .get(id)
                        .ok_or(ReceiverRejection::Unsupported)?;
                    ("aid", MpvNode::Int(native), Some(native))
                }
                // mpv can neither show these nor hide them.
                NativeAction::Subtitle(_) if self.film_draws_subtitles() => {
                    return Err(ReceiverRejection::Unsupported);
                }
                NativeAction::Subtitle(Some(id)) => {
                    let native = *self
                        .mapper
                        .subtitle_ids
                        .get(id)
                        .ok_or(ReceiverRejection::Unsupported)?;
                    ("sid", MpvNode::Int(native), Some(native))
                }
                NativeAction::Subtitle(None) => {
                    ("sid", MpvNode::String("no".into()), None)
                }
                _ => return Err(ReceiverRejection::Unsupported),
            };
            let request = self
                .worker()
                .map_err(|_| ReceiverRejection::Unavailable)?
                .set_property_async(property, value);
            let setter = self
                .track_request(request, PendingAction::CompanionControl)
                .map_err(|_| ReceiverRejection::SubmissionFailed)?;
            self.companion_control =
                Some(ControlProbe::Property(PropertyProbe::new(
                    correlation,
                    action.clone(),
                    deadline,
                    setter,
                    native_track,
                )));
        }
        self.companion_control_action = Some(action);
        Ok(())
    }
    pub(crate) fn invalidate_companion_control(&mut self) {
        let correlation = self
            .companion_control
            .take()
            .map(|p| p.correlation())
            .or_else(|| {
                self.companion_control_result.as_ref().map(|(id, _)| *id)
            });
        if let Some(id) = correlation {
            self.companion_control_result = Some((id, Err(())));
        }
        self.companion_control_action = None;
        self.pending
            .retain(|_, action| *action != PendingAction::CompanionControl);
    }
    pub(crate) fn discard_companion_control(&mut self, correlation: Uuid) {
        if self
            .companion_control
            .as_ref()
            .is_some_and(|p| p.correlation() == correlation)
        {
            self.companion_control = None;
            self.companion_control_action = None;
            self.pending
                .retain(|_, action| *action != PendingAction::CompanionControl);
        }
        if self
            .companion_control_result
            .as_ref()
            .is_some_and(|(id, _)| *id == correlation)
        {
            self.companion_control_result = None;
            self.companion_control_action = None;
        }
    }
    pub(crate) fn take_companion_control(
        &mut self,
        correlation: Uuid,
    ) -> Option<Result<EngineControlWitness, ()>> {
        if self
            .companion_control_result
            .as_ref()
            .is_some_and(|(id, _)| *id == correlation)
        {
            self.companion_control_action = None;
            self.companion_control_result
                .take()
                .map(|(_, result)| result)
        } else {
            None
        }
    }
    pub(super) fn handle_companion_control_reply(
        &mut self,
        reply: &MpvAsyncReply,
    ) {
        let Some(ControlProbe::Property(mut probe)) =
            self.companion_control.take()
        else {
            return;
        };
        let now = Instant::now();
        match probe.advance(reply, now) {
            PropertyStep::Ignore => {
                self.companion_control = Some(ControlProbe::Property(probe))
            }
            PropertyStep::Unknown => {
                self.companion_control_result =
                    Some((probe.correlation, Err(())))
            }
            PropertyStep::Query(query) => {
                let (property, format) = query.property();
                let request = self.worker().and_then(|worker| {
                    worker.get_property_async(property, format).map_err(
                        |error| {
                            worker_error(
                                PlaybackErrorKind::Command,
                                "companion property read failed",
                                error,
                            )
                        },
                    )
                });
                match request.and_then(|id| {
                    self.track_request(Ok(id), PendingAction::CompanionControl)
                }) {
                    Ok(id) => {
                        probe.queried(query, id);
                        self.companion_control =
                            Some(ControlProbe::Property(probe));
                    }
                    Err(_) => {
                        self.companion_control_result =
                            Some((probe.correlation, Err(())))
                    }
                }
            }
            PropertyStep::Confirmed(effect) => {
                let before = self.next_sequence;
                match &effect {
                    NativeEffect::Volume { level, muted } => {
                        self.record(PlaybackEvent::VolumeChanged(*level));
                        self.record(PlaybackEvent::MutedChanged(*muted));
                    }
                    NativeEffect::Audio(id) => {
                        let mut tracks = self.snapshot.tracks.clone();
                        tracks.selected_audio = Some(id.clone());
                        self.record(PlaybackEvent::TracksChanged(tracks));
                    }
                    NativeEffect::Subtitle(id) => {
                        let mut tracks = self.snapshot.tracks.clone();
                        tracks.selected_subtitle = id.clone();
                        self.record(PlaybackEvent::TracksChanged(tracks));
                    }
                    _ => {}
                }
                let result = self
                    .snapshot
                    .last_sequence
                    .filter(|seq| {
                        *seq >= before
                            && !self.mapper.terminal
                            && self.backend_control_revision.is_some()
                    })
                    .map(|sequence| EngineControlWitness {
                        snapshot: self.snapshot.clone(),
                        effect,
                        sequence,
                        observed_at: now,
                    })
                    .ok_or(());
                self.companion_control_result =
                    Some((probe.correlation, result));
            }
        }
    }
    pub(super) fn observe_companion_seek_event(&mut self) {
        match self.companion_control.as_mut() {
            Some(ControlProbe::Seek { saw_seek, .. }) if !*saw_seek => {
                *saw_seek = true
            }
            _ => self.advance_backend_control_fence(),
        }
        self.invalidate_companion_pause();
    }
    pub(super) fn complete_companion_seek(
        &mut self,
        request: MpvRequestId,
        position: Duration,
        sequence: Option<EventSequence>,
        reply: &MpvAsyncReply,
    ) {
        if !matches!(&self.companion_control,Some(ControlProbe::Seek{request:expected,..}) if *expected==request)
        {
            return;
        }
        let Some(ControlProbe::Seek {
            correlation,
            deadline,
            baseline,
            ..
        }) = self.companion_control.take()
        else {
            return;
        };
        let now = Instant::now();
        let result = sequence
            .filter(|seq| {
                *seq > baseline
                    && now < deadline
                    && !self.mapper.terminal
                    && reply.kind
                        == ferrex_player_mpv::MpvRequestKind::GetProperty
                    && matches!(reply.result, Ok(Some(MpvNode::Double(_))))
            })
            .map(|sequence| EngineControlWitness {
                snapshot: self.snapshot.clone(),
                effect: NativeEffect::Seek(position),
                sequence,
                observed_at: now,
            })
            .ok_or(());
        self.companion_control_result = Some((correlation, result));
    }
    pub(super) fn companion_seek_finished(&mut self, request: MpvRequestId) {
        if matches!(&self.companion_control,Some(ControlProbe::Seek{request:expected,..}) if *expected==request)
        {
            self.invalidate_companion_control();
        }
    }
    pub(super) fn observe_companion_control_event(
        &mut self,
        event: &PlaybackEvent,
    ) {
        let own = &self.companion_control_action;
        let competing = match event {
            PlaybackEvent::VolumeChanged(level)
                if (*level - self.snapshot.volume).abs() > 0.000_001 =>
            {
                !matches!(own,Some(NativeAction::Volume(expected)) if (*level-*expected).abs()<=0.000_001)
            }
            PlaybackEvent::MutedChanged(muted)
                if *muted != self.snapshot.muted =>
            {
                !matches!(own,Some(NativeAction::Muted(expected)) if muted==expected)
            }
            PlaybackEvent::TracksChanged(catalog) => {
                let mut expected = self.snapshot.tracks.clone();
                match own {
                    Some(NativeAction::Audio(id))
                        if catalog.selected_audio.as_ref() == Some(id) =>
                    {
                        expected.selected_audio = Some(id.clone())
                    }
                    Some(NativeAction::Subtitle(id))
                        if catalog.selected_subtitle == *id =>
                    {
                        expected.selected_subtitle = id.clone()
                    }
                    _ => {}
                }
                !crate::companion_receiver::same_track_identity(
                    &expected, catalog,
                )
            }
            _ => false,
        };
        if competing {
            self.advance_backend_control_fence();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        PlayerDomainState,
        channel_mode::{ChannelPlaybackTicket, PlaybackContext},
        session::PlaybackSession,
    };
    use ferrex_core::player_prelude::{MediaID, MovieID};
    use ferrex_player_mpv::{MpvClientApiVersion, MpvObservationId};
    pub(crate) fn fixture() -> MpvPlaybackAdapter {
        let generation = SessionGeneration::INITIAL;
        let mut snapshot = PlaybackSnapshot::new(
            generation,
            PlaybackTarget::MPV_NATIVE_WINDOW,
            PlaybackCapabilities::default(),
        );
        snapshot.state = PlaybackState::Playing;
        snapshot.position = Duration::from_secs(10);
        snapshot.last_sequence = Some(EventSequence::new(2));
        snapshot.last_position_sequence = Some(EventSequence::new(2));
        let (_, rx) = mpsc::channel();
        let source =
            PlaybackSource::new(url::Url::parse("file:///fixture").unwrap());
        MpvPlaybackAdapter {
            #[cfg(ferrex_webos)]
            output: None,
            #[cfg(ferrex_webos)]
            reported_tv_error: false,
            automatic_tracks: Default::default(),
            audio_output: Default::default(),
            audio_device: None,
            audio_driver: None,
            audio_passthrough: true,
            tempo: Tempo::default(),
            audio_decoders: None,
            automatic_release_pause: None,
            automatic_file_loaded: None,
            playing: None,
            wake: mpsc::sync_channel(1).0,
            background_teardown: false,
            worker: None,
            companion_worker_join: None,
            #[cfg(feature = "mpv-vulkan-composited")]
            compositor_lease: None,
            #[cfg(feature = "mpv-vulkan-composited")]
            compositor_color_generation: None,
            snapshot,
            next_sequence: EventSequence::new(3),
            pending: HashMap::new(),
            cut: Default::default(),
            gapless: Default::default(),
            meter: None,
            gain: Default::default(),
            stereo: Default::default(),
            companion_outstanding: HashSet::new(),
            companion_seek_requests: HashSet::new(),
            companion_retired_requests: HashSet::new(),
            companion_drain_failure: None,
            absolute_seeks: AbsoluteSeekCoalescer::default(),
            companion_pause: None,
            companion_pause_expected: None,
            companion_pause_result: None,
            backend_control_revision: Some(0),
            companion_control: None,
            companion_control_action: None,
            companion_control_result: None,
            companion_start: None,
            companion_start_result: None,
            mapper: MpvEventMapper {
                file_loaded: true,
                ..Default::default()
            },
            redactor: MpvSourceRedactor::new(&source),
            compatibility: MpvCompatibilityReport {
                bindings: MpvClientApiVersion::new(2, 5),
                runtime: MpvClientApiVersion::new(2, 5),
                minimum: MpvClientApiVersion::new(2, 2),
                compatible: true,
            },
            config_policy: MpvConfigPolicy::default(),
            logging_policy: MpvLoggingPolicy::default(),
            osc_enabled: false,
            input_default_bindings_enabled: false,
            input_vo_keyboard_enabled: false,
            event_signal: PlaybackEventSignal::new(generation, rx),
            startup_diagnostics_active: false,
        }
    }
    #[test]
    fn startup_pause_commands_remain_held_and_latest_intent_survives_release_failure()
     {
        let mut adapter = fixture();
        adapter.automatic_release_pause = Some(false);
        adapter.mapper.paused = true;
        adapter.snapshot.state = PlaybackState::Paused;
        for paused in [true, false, true] {
            // No worker: any premature native setter would make this fail.
            adapter
                .apply_command(PlaybackCommand::SetPaused(paused))
                .unwrap();
            assert_eq!(adapter.automatic_release_pause, Some(paused));
            assert_eq!(adapter.snapshot.state, PlaybackState::Paused);
        }
        adapter.release_track_preparation();
        assert_eq!(adapter.automatic_release_pause, Some(true));
        adapter.apply_command(PlaybackCommand::Stop).unwrap();
        assert_eq!(adapter.automatic_release_pause, None);
    }

    #[test]
    fn startup_native_pause_after_play_is_not_overridden_by_gate_release() {
        let mut adapter = fixture();
        adapter.automatic_release_pause = Some(false);
        adapter.automatic_file_loaded = Some(Instant::now());
        adapter.mapper.paused = true;
        adapter.snapshot.state = PlaybackState::Paused;
        adapter.handle_event(pause(false));
        adapter.handle_event(pause(true));
        assert_eq!(adapter.automatic_release_pause, None);
        adapter.release_track_preparation();
        assert_eq!(adapter.snapshot.state, PlaybackState::Paused);
        assert!(adapter.pending.is_empty());
    }

    #[test]
    fn startup_remote_resume_waits_for_readback_and_local_pause_supersedes_it()
    {
        let mut adapter = fixture();
        adapter.automatic_release_pause = Some(true);
        adapter.mapper.paused = true;
        adapter.snapshot.state = PlaybackState::Paused;
        let correlation = Uuid::new_v4();
        let deadline = Instant::now() + Duration::from_secs(5);
        adapter
            .submit_companion_pause(correlation, false, deadline)
            .unwrap();
        assert!(adapter.take_companion_pause(correlation).is_none());
        assert!(adapter.pending.is_empty());
        assert_eq!(
            adapter.companion_pause.as_ref().unwrap().deferred_request(),
            Some((false, deadline))
        );
        adapter
            .apply_command(PlaybackCommand::SetPaused(true))
            .unwrap();
        assert!(matches!(
            adapter.take_companion_pause(correlation),
            Some(Err(()))
        ));
        assert_eq!(adapter.automatic_release_pause, Some(true));
        assert!(adapter.companion_pause.is_none());
    }

    #[test]
    fn startup_remote_pause_never_reports_success_without_native_confirmation()
    {
        let mut adapter = fixture();
        adapter.automatic_release_pause = Some(false);
        let correlation = Uuid::new_v4();
        adapter
            .submit_companion_pause(
                correlation,
                true,
                Instant::now() + Duration::from_secs(5),
            )
            .unwrap();
        assert!(adapter.take_companion_pause(correlation).is_none());
        // Opening the gate without an available native worker cannot certify Pause.
        adapter.release_track_preparation();
        assert!(matches!(
            adapter.take_companion_pause(correlation),
            Some(Err(()))
        ));
    }

    fn pause(value: bool) -> MpvEvent {
        MpvEvent::PropertyChanged(MpvPropertyChange {
            id: MpvObservationId::new(1),
            name: "pause".into(),
            value: Some(MpvNode::Bool(value)),
            registered: true,
        })
    }
    #[test]
    fn companion_receiver_native_window_input_fences_binding_captured_before_input()
     {
        for seek in [false, true] {
            let mut adapter = fixture();
            let media_id = MediaID::Movie(MovieID::new_uuid());
            let ticket = ChannelPlaybackTicket {
                directive_id: Uuid::new_v4(),
                channel_id: Uuid::new_v4(),
                session_id: Uuid::new_v4(),
                occurrence_id: Uuid::new_v4(),
                server_generation: 1,
                lease_epoch: Some(1),
                media_id,
                resume_position_ms: 0,
            };
            let mut state = PlayerDomainState {
                playback_attempt: 1,
                playback_generation: SessionGeneration::INITIAL,
                current_media_id: Some(media_id),
                playback_context: PlaybackContext::Channel(ticket),
                ..Default::default()
            };
            let captured = state
                .capture_companion_binding(adapter.snapshot(), Some(1))
                .unwrap();
            adapter.handle_event(MpvEvent::PropertyChanged(
                MpvPropertyChange {
                    id: MpvObservationId::new(2),
                    name: "time-pos".into(),
                    value: Some(MpvNode::Double(11.0)),
                    registered: true,
                },
            ));
            assert_eq!(
                adapter.backend_companion_revision(),
                Some(0),
                "passive actual positions must not become local controls"
            );
            if seek {
                adapter.handle_event(MpvEvent::Seek);
                adapter.handle_event(MpvEvent::PlaybackRestart);
            } else {
                adapter.handle_event(pause(true));
            }
            assert_eq!(adapter.backend_companion_revision(), Some(1));
            let plan = PlaybackSession::preflight_mpv_presentation(
                PlaybackTarget::MPV_NATIVE_WINDOW,
                SessionGeneration::INITIAL,
            )
            .unwrap();
            state.video_opt = Some(PlaybackSession::from_mpv(
                adapter,
                BackendRequest::Auto,
                plan,
            ));
            assert!(
                matches!(
                    state.submit_companion_pause(
                        captured,
                        Uuid::new_v4(),
                        false,
                        Instant::now() + Duration::from_secs(1)
                    ),
                    Err(ReceiverRejection::BindingChanged)
                ),
                "must reject before reaching the fixture's absent worker"
            );
        }
    }
    #[test]
    fn companion_receiver_property_witness_uses_query_reply_once_and_preserves_own_selection()
     {
        let mut adapter = fixture();
        let correlation = Uuid::new_v4();
        let deadline = Instant::now() + Duration::from_secs(1);
        let action = NativeAction::Subtitle(None);
        let mut probe = PropertyProbe::new(
            correlation,
            action.clone(),
            deadline,
            MpvRequestId::new(1),
            None,
        );
        probe.queried(
            crate::companion_receiver::control_probe::Query::Subtitle,
            MpvRequestId::new(2),
        );
        adapter.companion_control = Some(ControlProbe::Property(probe));
        adapter.companion_control_action = Some(action);
        adapter
            .pending
            .insert(MpvRequestId::new(2), PendingAction::CompanionControl);
        adapter.handle_event(MpvEvent::AsyncReply(MpvAsyncReply {
            id: MpvRequestId::new(2),
            kind: ferrex_player_mpv::MpvRequestKind::GetProperty,
            cancellation_requested: false,
            result: Ok(Some(MpvNode::String("no".into()))),
            received_at: std::time::Instant::now(),
        }));
        let witness = adapter
            .take_companion_control(correlation)
            .unwrap()
            .unwrap();
        assert_eq!(witness.effect, NativeEffect::Subtitle(None));
        assert_eq!(witness.sequence, EventSequence::new(3));
        assert!(adapter.take_companion_control(correlation).is_none());
    }
    #[test]
    fn companion_receiver_seek_requires_its_fresh_completed_query_and_is_consumed_once()
     {
        for valid_kind in [true, false] {
            let mut adapter = fixture();
            let correlation = Uuid::new_v4();
            let setter = MpvRequestId::new(1);
            let query = MpvRequestId::new(2);
            adapter.absolute_seeks.submitted(setter);
            adapter.absolute_seeks.accepted(setter);
            adapter.absolute_seeks.observe(&MpvEvent::Seek);
            adapter.absolute_seeks.observe(&MpvEvent::PlaybackRestart);
            adapter.absolute_seeks.query = Some(query);
            adapter.companion_control = Some(ControlProbe::Seek {
                correlation,
                request: setter,
                deadline: Instant::now() + Duration::from_secs(1),
                baseline: EventSequence::new(2),
                saw_seek: true,
            });
            adapter.companion_control_action =
                Some(NativeAction::Seek(Duration::from_secs(60)));
            adapter
                .pending
                .insert(query, PendingAction::SeekPosition(setter));
            adapter.handle_event(MpvEvent::AsyncReply(MpvAsyncReply {
                id: query,
                kind: if valid_kind {
                    ferrex_player_mpv::MpvRequestKind::GetProperty
                } else {
                    ferrex_player_mpv::MpvRequestKind::SetProperty
                },
                cancellation_requested: false,
                result: Ok(Some(MpvNode::Double(59.99))),
                received_at: std::time::Instant::now(),
            }));
            let witness = adapter.take_companion_control(correlation).unwrap();
            if valid_kind {
                let witness = witness.unwrap();
                assert_eq!(witness.sequence, EventSequence::new(3));
                assert_eq!(
                    witness.effect,
                    NativeEffect::Seek(Duration::from_millis(59990))
                );
            } else {
                assert!(witness.is_err());
            }
            assert!(adapter.take_companion_control(correlation).is_none());
        }
    }
    #[test]
    fn observation_handoff_seek_frame_survives_later_passive_position() {
        let mut adapter = fixture();
        let correlation = Uuid::new_v4();
        let setter = MpvRequestId::new(1);
        let query = MpvRequestId::new(2);
        adapter.absolute_seeks.submitted(setter);
        adapter.absolute_seeks.accepted(setter);
        adapter.absolute_seeks.observe(&MpvEvent::Seek);
        adapter.absolute_seeks.observe(&MpvEvent::PlaybackRestart);
        adapter.absolute_seeks.query = Some(query);
        adapter.companion_control = Some(ControlProbe::Seek {
            correlation,
            request: setter,
            deadline: Instant::now() + Duration::from_secs(1),
            baseline: EventSequence::new(2),
            saw_seek: true,
        });
        adapter.companion_control_action =
            Some(NativeAction::Seek(Duration::from_secs(60)));
        adapter
            .pending
            .insert(query, PendingAction::SeekPosition(setter));
        adapter.handle_event(MpvEvent::AsyncReply(MpvAsyncReply {
            id: query,
            kind: ferrex_player_mpv::MpvRequestKind::GetProperty,
            cancellation_requested: false,
            result: Ok(Some(MpvNode::Double(59.99))),
            received_at: std::time::Instant::now(),
        }));
        adapter.handle_event(MpvEvent::PropertyChanged(MpvPropertyChange {
            id: MpvObservationId::new(2),
            name: "time-pos".into(),
            value: Some(MpvNode::Double(60.25)),
            registered: true,
        }));
        let engine = adapter
            .take_companion_control(correlation)
            .unwrap()
            .unwrap();
        assert_eq!(adapter.snapshot.position, Duration::from_millis(60250));
        assert_eq!(
            adapter.snapshot.last_position_sequence,
            Some(EventSequence::new(4))
        );
        assert_eq!(engine.snapshot.position, Duration::from_millis(59990));
        assert_eq!(
            engine.snapshot.last_position_sequence,
            Some(engine.sequence)
        );
        // Exercise the same lower facade constructor used on extraction. Its
        // binding may observe passive progress; its sealed frame stays coupled.
        let media_id = MediaID::Movie(MovieID::new_uuid());
        let state = PlayerDomainState {
            playback_attempt: 1,
            playback_generation: SessionGeneration::INITIAL,
            current_media_id: Some(media_id),
            playback_context: PlaybackContext::Channel(ChannelPlaybackTicket {
                directive_id: Uuid::new_v4(),
                channel_id: Uuid::new_v4(),
                session_id: Uuid::new_v4(),
                occurrence_id: Uuid::new_v4(),
                server_generation: 1,
                lease_epoch: Some(1),
                media_id,
                resume_position_ms: 0,
            }),
            ..Default::default()
        };
        let binding = state
            .capture_companion_binding(adapter.snapshot(), Some(1))
            .unwrap();
        let witness =
            crate::companion_receiver::ConfirmedNativeControl::from_engine(
                binding,
                correlation,
                engine,
                true,
            );
        assert_eq!(
            witness.readback().snapshot.position,
            Duration::from_millis(59990)
        );
        assert_eq!(
            witness.readback().snapshot.last_position_sequence,
            Some(witness.event_sequence)
        );
    }
    #[test]
    fn observation_handoff_paused_noop_getters_retain_fresh_native_evidence() {
        use crate::companion_receiver::control_probe::{PropertyStep, Query};
        for action in [
            NativeAction::Volume(0.5),
            NativeAction::Muted(true),
            NativeAction::Audio(TrackId::new("audio")),
            NativeAction::Subtitle(Some(TrackId::new("subtitle"))),
        ] {
            let mut adapter = fixture();
            adapter.mapper.paused = true;
            adapter.snapshot.state = PlaybackState::Paused;
            adapter.snapshot.volume = 0.5;
            adapter.snapshot.muted = true;
            adapter.snapshot.tracks.audio.push(AudioTrack {
                role: Default::default(),
                playable: true,
                id: TrackId::new("audio"),
                title: None,
                language: None,
                codec: None,
                channels: None,
                sample_rate: None,
                is_default: false,
                is_forced: false,
            });
            adapter.snapshot.tracks.subtitles.push(SubtitleTrack {
                hearing_impaired: false,
                playable: true,
                id: TrackId::new("subtitle"),
                title: None,
                language: None,
                codec: None,
                kind: SubtitleKind::Text,
                is_default: false,
                is_forced: false,
                is_external: false,
            });
            adapter.snapshot.tracks.selected_audio =
                Some(TrackId::new("audio"));
            adapter.snapshot.tracks.selected_subtitle =
                Some(TrackId::new("subtitle"));
            let before = adapter.snapshot.clone();
            let correlation = Uuid::new_v4();
            let deadline = Instant::now() + Duration::from_secs(1);
            let native_track = match &action {
                NativeAction::Audio(_) => Some(1),
                NativeAction::Subtitle(_) => Some(2),
                _ => None,
            };
            let mut probe = PropertyProbe::new(
                correlation,
                action.clone(),
                deadline,
                MpvRequestId::new(1),
                native_track,
            );
            let (query, value) = match action {
                NativeAction::Volume(_) => {
                    probe.queried(Query::Volume, MpvRequestId::new(2));
                    assert_eq!(probe.advance(&MpvAsyncReply {id:MpvRequestId::new(2),kind:ferrex_player_mpv::MpvRequestKind::GetProperty,cancellation_requested:false,result:Ok(Some(MpvNode::Double(50.0))), received_at: std::time::Instant::now(),},Instant::now()),PropertyStep::Query(Query::Muted));
                    (Query::Muted, MpvNode::Bool(true))
                }
                NativeAction::Muted(_) => {
                    probe.queried(Query::Muted, MpvRequestId::new(2));
                    assert_eq!(probe.advance(&MpvAsyncReply {id:MpvRequestId::new(2),kind:ferrex_player_mpv::MpvRequestKind::GetProperty,cancellation_requested:false,result:Ok(Some(MpvNode::Bool(true))), received_at: std::time::Instant::now(),},Instant::now()),PropertyStep::Query(Query::Volume));
                    (Query::Volume, MpvNode::Double(50.0))
                }
                NativeAction::Audio(_) => (Query::Audio, MpvNode::Int(1)),
                NativeAction::Subtitle(_) => (Query::Subtitle, MpvNode::Int(2)),
                _ => unreachable!(),
            };
            let request = MpvRequestId::new(3);
            probe.queried(query, request);
            adapter.companion_control = Some(ControlProbe::Property(probe));
            adapter.companion_control_action = Some(action);
            adapter
                .pending
                .insert(request, PendingAction::CompanionControl);
            adapter.handle_event(MpvEvent::AsyncReply(MpvAsyncReply {
                id: request,
                kind: ferrex_player_mpv::MpvRequestKind::GetProperty,
                cancellation_requested: false,
                result: Ok(Some(value)),
                received_at: std::time::Instant::now(),
            }));
            let witness = adapter
                .take_companion_control(correlation)
                .unwrap()
                .unwrap();
            assert!(witness.sequence > before.last_sequence.unwrap());
            assert_eq!(witness.snapshot.last_sequence, Some(witness.sequence));
            assert_eq!(witness.snapshot.volume, before.volume);
            assert_eq!(witness.snapshot.muted, before.muted);
            assert_eq!(witness.snapshot.tracks, before.tracks);
            assert_eq!(witness.snapshot.position, before.position);
            assert_eq!(witness.snapshot.state, PlaybackState::Paused);
        }
    }
    fn terminal_reply(id: MpvRequestId) -> MpvEvent {
        MpvEvent::AsyncReply(MpvAsyncReply {
            id,
            kind: ferrex_player_mpv::MpvRequestKind::SetProperty,
            cancellation_requested: false,
            result: Ok(None),
            received_at: std::time::Instant::now(),
        })
    }
    #[test]
    fn executor_retirement_joins_actual_requests_without_sampling_revoked_callbacks()
     {
        let mut adapter = fixture();
        let id = MpvRequestId::new(40);
        let correlation = Uuid::new_v4();
        adapter.companion_control =
            Some(ControlProbe::Property(PropertyProbe::new(
                correlation,
                NativeAction::Volume(0.7),
                Instant::now() + Duration::from_secs(1),
                id,
                None,
            )));
        adapter.companion_control_action = Some(NativeAction::Volume(0.7));
        adapter
            .track_request(Ok(id), PendingAction::CompanionControl)
            .unwrap();
        let before = adapter.snapshot.clone();
        adapter.retire_companion_requests();
        assert!(!adapter.companion_requests_quiescent());
        adapter.handle_event(terminal_reply(MpvRequestId::new(99)));
        assert!(!adapter.companion_requests_quiescent());
        adapter.handle_event(terminal_reply(id));
        assert!(adapter.companion_requests_quiescent());
        assert_eq!(adapter.snapshot, before);
        assert!(matches!(
            adapter.take_companion_control(correlation),
            Some(Err(()))
        ));
        assert!(adapter.take_companion_control(correlation).is_none());
        assert!(adapter.pending.is_empty());
        // A duplicated retired reply also cannot create a new probe/query.
        adapter.handle_event(terminal_reply(id));
        assert_eq!(adapter.snapshot, before);
    }
    #[test]
    fn executor_retirement_keeps_physical_seek_join_and_queued_local_intent() {
        let mut adapter = fixture();
        let setter = MpvRequestId::new(41);
        let query = MpvRequestId::new(42);
        adapter.absolute_seeks.submitted(setter);
        adapter.companion_seek_requests.insert(setter);
        adapter.companion_outstanding.insert(setter);
        adapter.pending.insert(setter, PendingAction::Seek);
        let local_target = SeekTarget::Absolute(Duration::from_secs(75));
        adapter.absolute_seeks.enqueue(local_target).unwrap();
        adapter.retire_companion_requests();
        assert_eq!(adapter.absolute_seeks.queued, Some(local_target));
        adapter.handle_event(MpvEvent::AsyncReply(MpvAsyncReply {
            id: setter,
            kind: ferrex_player_mpv::MpvRequestKind::Command,
            cancellation_requested: true,
            result: Ok(None),
            received_at: std::time::Instant::now(),
        }));
        assert!(
            !adapter.companion_requests_quiescent(),
            "a cancellation request with a successful setter is not a seek join"
        );
        adapter.absolute_seeks.observe(&MpvEvent::Seek);
        adapter.absolute_seeks.observe(&MpvEvent::PlaybackRestart);
        adapter.absolute_seeks.query = Some(query);
        adapter.companion_outstanding.insert(query);
        adapter
            .pending
            .insert(query, PendingAction::SeekPosition(setter));
        assert_eq!(adapter.absolute_seeks.queued, Some(local_target));
        adapter.handle_event(MpvEvent::AsyncReply(MpvAsyncReply {
            id: query,
            kind: ferrex_player_mpv::MpvRequestKind::GetProperty,
            cancellation_requested: false,
            result: Ok(Some(MpvNode::Double(60.0))),
            received_at: std::time::Instant::now(),
        }));
        assert!(adapter.companion_requests_quiescent());
        assert!(adapter.companion_control_result.is_none());
    }
    #[test]
    fn executor_retirement_does_not_turn_lost_seek_completion_into_quiescence()
    {
        let mut adapter = fixture();
        let setter = MpvRequestId::new(43);
        adapter.absolute_seeks.submitted(setter);
        adapter.companion_seek_requests.insert(setter);
        adapter.companion_outstanding.insert(setter);
        adapter.pending.insert(setter, PendingAction::Seek);
        adapter.retire_companion_requests();
        adapter.handle_event(MpvEvent::AsyncReply(MpvAsyncReply {
            id: setter,
            kind: ferrex_player_mpv::MpvRequestKind::Command,
            cancellation_requested: false,
            result: Ok(None),
            received_at: std::time::Instant::now(),
        }));
        adapter.handle_event(MpvEvent::QueueOverflow);
        adapter.handle_event(MpvEvent::Shutdown);
        assert!(!adapter.companion_requests_quiescent());
        assert!(adapter.companion_seek_requests.contains(&setter));
    }
    fn session_fixture() -> PlaybackSession {
        let plan = PlaybackSession::preflight_mpv_presentation(
            PlaybackTarget::MPV_NATIVE_WINDOW,
            SessionGeneration::INITIAL,
        )
        .unwrap();
        PlaybackSession::from_mpv(fixture(), BackendRequest::Auto, plan)
    }
    #[test]
    fn local_reset_without_a_worker_cannot_publish_a_worker_join() {
        let mut player = crate::PlayerDomainState::default();
        player.video_opt = Some(session_fixture());
        let owner = player.native_owner_identity().unwrap();
        player.observe_companion_worker_join();
        player.reset();
        assert!(player.native_owner_identity().is_none());
        assert!(
            player.take_companion_worker_join(owner).is_none(),
            "dropping session metadata or returning from absent-worker shutdown is not a native join"
        );
    }
    #[test]
    fn executor_retirement_witness_is_consumed_only_by_the_original_native_owner()
     {
        use crate::companion_receiver::ExecutorRetirementReadback;
        let mut original = session_fixture();
        let before = original.snapshot().clone();
        let pending = original.retire_companion_executor().unwrap();
        assert!(!original.supports_companion_pause());
        let witness = match original.read_executor_retirement(pending) {
            ExecutorRetirementReadback::Quiescent(value) => value,
            value => panic!("unexpected retirement {value:?}"),
        };
        let mut different = session_fixture();
        assert_ne!(
            original.native_owner_identity(),
            different.native_owner_identity()
        );
        assert!(!different.reopen_companion_executor(witness));
        assert_eq!(original.snapshot(), &before);
        assert!(matches!(
            original.retire_companion_executor(),
            Err(ReceiverRejection::Busy)
        ));
        let mut original = session_fixture();
        let pending = original.retire_companion_executor().unwrap();
        assert!(matches!(
            different.read_executor_retirement(pending),
            ExecutorRetirementReadback::OwnerChanged
        ));
        let mut original = session_fixture();
        let pending = original.retire_companion_executor().unwrap();
        let ExecutorRetirementReadback::Quiescent(witness) =
            original.read_executor_retirement(pending)
        else {
            panic!()
        };
        assert!(original.reopen_companion_executor(witness));
        assert!(original.supports_companion_pause());
    }
}
