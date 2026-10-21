//! First-load RPC, actual FileLoaded and fresh source-identity query handshake.
use super::*;
use crate::companion_receiver::selected_start::EngineStartedWitness;
use std::time::Instant;
use uuid::Uuid;

pub(super) struct StartProbe {
    correlation: Uuid,
    request: MpvRequestId,
    source: Zeroizing<String>,
    deadline: Instant,
    accepted: Option<bool>,
    saw_start: bool,
    terminal: bool,
    frame: Option<PlaybackSnapshot>,
    query: Option<MpvRequestId>,
    paused: bool,
    pause_query: Option<MpvRequestId>,
    position_query: Option<MpvRequestId>,
    invalid: bool,
    returned: bool,
}
impl std::fmt::Debug for StartProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartProbe")
            .field("correlation", &self.correlation)
            .field("request", &self.request)
            .field("accepted", &self.accepted)
            .field("saw_start", &self.saw_start)
            .field("terminal", &self.terminal)
            .field("invalid", &self.invalid)
            .finish_non_exhaustive()
    }
}
impl StartProbe {
    pub(super) fn drained(&self) -> bool {
        self.accepted.is_some()
            && (self.terminal
                || (self.accepted == Some(false) && !self.saw_start))
    }
}
impl MpvPlaybackAdapter {
    pub(super) fn companion_start_expects_pause(&self, paused: bool) -> bool {
        self.companion_start.as_ref().is_some_and(|probe| {
            !probe.invalid && !probe.returned && probe.paused == paused
        })
    }
    pub(crate) fn submit_companion_start(
        &mut self,
        correlation: Uuid,
        source: &PlaybackSource,
        start: Duration,
        deadline: Instant,
    ) -> Result<(), crate::companion_receiver::ReceiverRejection> {
        self.submit_companion_start_with_preferences(
            correlation,
            source,
            start,
            deadline,
            Default::default(),
        )
    }
    pub(crate) fn submit_companion_start_with_preferences(
        &mut self,
        correlation: Uuid,
        source: &PlaybackSource,
        start: Duration,
        deadline: Instant,
        preferences: crate::companion_receiver::selected_start::NativeStartPreferences,
    ) -> Result<(), crate::companion_receiver::ReceiverRejection> {
        use crate::companion_receiver::ReceiverRejection;
        self.poll_events();
        if correlation.is_nil()
            || Instant::now() >= deadline
            || !self.is_empty_companion_runtime()
            || self.companion_controls_busy()
            || self.companion_start.is_some()
            || self.companion_start_result.is_some()
        {
            return Err(ReceiverRejection::Unavailable);
        }
        self.redactor.replace_source(source);
        let request = match self.submit_load_request_with_preferences(
            source,
            start,
            &preferences,
        ) {
            Ok(request) => request,
            Err(_) => {
                // The existing worker can time out after queue admission,
                // before returning the actual request ID. Absence of that ID
                // cannot prove that this loader will never execute later.
                self.companion_drain_failure=Some(crate::companion_receiver::ExecutorDrainFailure::NativeEventLoss);
                return Err(ReceiverRejection::SubmissionFailed);
            }
        };
        self.companion_outstanding.insert(request);
        self.companion_start = Some(StartProbe {
            correlation,
            request,
            source: Zeroizing::new(source.uri().as_str().to_owned()),
            deadline,
            accepted: None,
            saw_start: false,
            terminal: false,
            frame: None,
            query: None,
            paused: preferences.paused,
            pause_query: None,
            position_query: None,
            invalid: false,
            returned: false,
        });
        Ok(())
    }
    pub(crate) fn take_companion_start(
        &mut self,
        correlation: Uuid,
    ) -> Option<Result<EngineStartedWitness, ()>> {
        self.poll_events();
        if self.companion_start.as_ref().is_some_and(|probe| {
            probe.correlation == correlation && Instant::now() >= probe.deadline
        }) {
            self.invalidate_companion_start();
            self.finish_companion_start_error();
        }
        if self
            .companion_start_result
            .as_ref()
            .is_some_and(|(id, _)| *id == correlation)
        {
            self.companion_start_result.take().map(|(_, result)| result)
        } else {
            None
        }
    }
    pub(crate) fn invalidate_companion_start(&mut self) {
        if let Some(probe) = self.companion_start.as_mut() {
            probe.invalid = true;
        }
        if let Some((_, result)) = self.companion_start_result.as_mut() {
            *result = Err(());
        }
        self.finish_companion_start_error();
    }
    pub(super) fn retire_companion_start(&mut self) {
        self.invalidate_companion_start();
        self.companion_start_result = None;
        if let Some(probe) = self.companion_start.as_mut() {
            probe.returned = true;
        }
    }
    pub(super) fn companion_start_quiescent(&self) -> bool {
        self.companion_start
            .as_ref()
            .is_none_or(StartProbe::drained)
    }
    pub(super) fn observe_companion_start_reply(
        &mut self,
        reply: &MpvAsyncReply,
    ) {
        if self
            .companion_start
            .as_ref()
            .is_some_and(|p| p.pause_query == Some(reply.id))
        {
            let valid =
                matches!(reply.result.as_ref(), Ok(Some(MpvNode::Bool(true))))
                    && !reply.cancellation_requested;
            if !valid {
                self.invalidate_companion_start();
                return;
            }
            self.record(PlaybackEvent::StateChanged(PlaybackState::Paused));
            let query = self.worker().and_then(|w| {
                w.get_property_async("time-pos", MpvFormat::Double).map_err(
                    |e| {
                        worker_error(
                            PlaybackErrorKind::Command,
                            "paused start readback failed",
                            e,
                        )
                    },
                )
            });
            match query {
                Ok(query) => {
                    self.companion_outstanding.insert(query);
                    self.companion_start.as_mut().unwrap().position_query =
                        Some(query);
                }
                Err(_) => self.invalidate_companion_start(),
            }
            return;
        }
        if self
            .companion_start
            .as_ref()
            .is_some_and(|p| p.position_query == Some(reply.id))
        {
            let position = match reply.result.as_ref() {
                Ok(Some(MpvNode::Double(seconds)))
                    if !reply.cancellation_requested =>
                {
                    Duration::try_from_secs_f64(*seconds).ok()
                }
                _ => None,
            };
            if let Some(position) = position {
                self.record(PlaybackEvent::PositionChanged(position));
                let probe = self.companion_start.take().unwrap();
                self.companion_start_result = Some((
                    probe.correlation,
                    Ok(EngineStartedWitness {
                        correlation: probe.correlation,
                        snapshot: self.snapshot.clone(),
                    }),
                ));
            } else {
                self.invalidate_companion_start();
            }
            return;
        }
        let Some(probe) = self.companion_start.as_mut() else {
            return;
        };
        if probe.request == reply.id {
            probe.accepted = Some(reply.result.is_ok());
            probe.invalid |= reply.result.is_err()
                || reply.cancellation_requested
                || reply.kind != ferrex_player_mpv::MpvRequestKind::NodeCommand;
        } else if probe.query == Some(reply.id) {
            let matches_source = matches!(reply.result.as_ref(),Ok(Some(MpvNode::String(path))) if same_source(probe.source.as_str(), path));
            probe.invalid |= !matches_source
                || reply.cancellation_requested
                || reply.kind != ferrex_player_mpv::MpvRequestKind::GetProperty;
            if !probe.invalid
                && probe.accepted == Some(true)
                && probe.saw_start
                && probe.terminal
                && let Some(frame) = probe.frame.take()
            {
                if probe.paused {
                    let query = self.worker().and_then(|w| {
                        w.get_property_async("pause", MpvFormat::Flag).map_err(
                            |e| {
                                worker_error(
                                    PlaybackErrorKind::Command,
                                    "paused start readback failed",
                                    e,
                                )
                            },
                        )
                    });
                    match query {
                        Ok(query) => {
                            self.companion_outstanding.insert(query);
                            self.companion_start
                                .as_mut()
                                .unwrap()
                                .pause_query = Some(query);
                        }
                        Err(_) => self.invalidate_companion_start(),
                    }
                    return;
                }
                let correlation = probe.correlation;
                self.companion_start_result = Some((
                    correlation,
                    Ok(EngineStartedWitness {
                        correlation,
                        snapshot: frame,
                    }),
                ));
                self.companion_start = None;
                return;
            }
        } else {
            return;
        }
        self.finish_companion_start_error();
        self.query_companion_start_source();
    }
    pub(super) fn observe_companion_start_event(&mut self, event: &MpvEvent) {
        let Some(probe) = self.companion_start.as_mut() else {
            return;
        };
        match event {
            MpvEvent::StartFile { .. } => {
                probe.invalid |= probe.saw_start;
                probe.saw_start = true;
            }
            MpvEvent::FileLoaded => {
                probe.terminal = true;
                if probe.saw_start && !probe.invalid {
                    probe.frame = Some(self.snapshot.clone());
                } else {
                    probe.invalid = true;
                }
            }
            MpvEvent::EndFile(_) | MpvEvent::Shutdown => {
                probe.terminal = true;
                probe.invalid = true;
            }
            _ => {}
        }
        self.finish_companion_start_error();
        self.query_companion_start_source();
    }
    fn query_companion_start_source(&mut self) {
        let ready = self.companion_start.as_ref().is_some_and(|probe| {
            !probe.invalid
                && probe.accepted == Some(true)
                && probe.frame.is_some()
                && probe.query.is_none()
        });
        if !ready {
            return;
        }
        let query = self
            .worker()
            .map(|worker| worker.get_property_async("path", MpvFormat::String))
            .and_then(|query| {
                self.track_request(query, PendingAction::CompanionStart)
            });
        match query {
            Ok(query) => {
                self.companion_outstanding.insert(query);
                self.companion_start.as_mut().unwrap().query = Some(query);
            }
            Err(_) => {
                self.companion_drain_failure=Some(crate::companion_receiver::ExecutorDrainFailure::NativeEventLoss);
                self.invalidate_companion_start();
                self.finish_companion_start_error();
            }
        }
    }
    fn finish_companion_start_error(&mut self) {
        if let Some(probe) = self.companion_start.as_mut()
            && probe.invalid
            && !probe.returned
        {
            probe.returned = true;
            self.companion_start_result = Some((probe.correlation, Err(())));
        }
        // Unknown execution keeps its physical load lifecycle until terminal.
        // Taking an error result or invalidating a probe is never native join.
        if self
            .companion_start
            .as_ref()
            .is_some_and(|probe| probe.invalid && probe.drained())
        {
            self.companion_start = None;
        }
    }
}

pub(super) fn same_source(expected: &str, observed: &str) -> bool {
    expected == observed
        // mpv exposes local file URIs as decoded filesystem paths. Network
        // sources retain exact URI equality, including their authorization.
        || url::Url::parse(expected)
            .ok()
            .and_then(|uri| uri.to_file_path().ok())
            .is_some_and(|path| path == std::path::Path::new(observed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_player_mpv::MpvRequestKind;
    // Copied engine events/RPC assertions, using the existing absent-worker
    // fixture. These verify the handshake, not linked decoder/output behavior.
    fn fixture() -> MpvPlaybackAdapter {
        let mut adapter = super::super::companion_controls::tests::fixture();
        adapter.mapper.reset_for_load();
        adapter.snapshot.state = PlaybackState::Idle;
        adapter.snapshot.first_playing_position = None;
        adapter.companion_start = Some(StartProbe {
            correlation: Uuid::from_u128(7),
            request: MpvRequestId::new(10),
            source: Zeroizing::new("file:///fixture".into()),
            deadline: Instant::now() + Duration::from_secs(10),
            accepted: None,
            saw_start: false,
            terminal: false,
            frame: None,
            query: Some(MpvRequestId::new(11)),
            paused: false,
            pause_query: None,
            position_query: None,
            invalid: false,
            returned: false,
        });
        adapter
            .pending
            .insert(MpvRequestId::new(10), PendingAction::Load);
        adapter
            .pending
            .insert(MpvRequestId::new(11), PendingAction::CompanionStart);
        adapter
            .companion_outstanding
            .extend([MpvRequestId::new(10), MpvRequestId::new(11)]);
        adapter
    }
    fn ack(id: u64, value: Option<MpvNode>) -> MpvEvent {
        MpvEvent::AsyncReply(MpvAsyncReply {
            id: MpvRequestId::new(id),
            kind: if id == 10 {
                MpvRequestKind::NodeCommand
            } else {
                MpvRequestKind::GetProperty
            },
            cancellation_requested: false,
            result: Ok(value),
        })
    }
    #[test]
    fn selected_started_requires_terminal_load_file_event_and_matching_query_and_keeps_frame()
     {
        let mut adapter = fixture();
        adapter.handle_event(ack(10, None));
        assert!(adapter.take_companion_start(Uuid::from_u128(7)).is_none());
        assert!(!adapter.companion_requests_quiescent());
        adapter.handle_event(MpvEvent::StartFile {
            playlist_entry_id: 1,
        });
        adapter.handle_event(MpvEvent::FileLoaded);
        let frame = adapter.snapshot.clone();
        assert!(adapter.take_companion_start(Uuid::from_u128(7)).is_none());
        assert!(
            !adapter.companion_requests_quiescent(),
            "the original source query has not returned"
        );
        adapter.record(PlaybackEvent::PositionChanged(Duration::from_secs(19)));
        adapter.handle_event(ack(
            11,
            Some(MpvNode::String("file:///fixture".into())),
        ));
        let witness = adapter
            .take_companion_start(Uuid::from_u128(7))
            .unwrap()
            .unwrap();
        assert_eq!(
            witness.snapshot, frame,
            "a later passive position cannot replace the FileLoaded frame"
        );
        assert!(witness.snapshot.first_playing_position.is_none());
        assert!(adapter.take_companion_start(Uuid::from_u128(7)).is_none());
        assert!(adapter.companion_requests_quiescent());
    }
    #[test]
    fn selected_retirement_waits_for_original_load_lifecycle_and_late_callbacks_cannot_start()
     {
        let mut adapter = fixture();
        adapter.handle_event(MpvEvent::StartFile {
            playlist_entry_id: 1,
        });
        adapter.retire_companion_requests();
        assert!(!adapter.companion_requests_quiescent());
        adapter.handle_event(ack(10, None));
        assert!(
            !adapter.companion_requests_quiescent(),
            "an accepted load RPC is not the completion of its native file load"
        );
        adapter.handle_event(MpvEvent::FileLoaded);
        assert!(!adapter.companion_requests_quiescent());
        adapter.handle_event(ack(
            11,
            Some(MpvNode::String("file:///fixture".into())),
        ));
        assert!(adapter.companion_requests_quiescent());
        assert!(adapter.take_companion_start(Uuid::from_u128(7)).is_none());
    }
    #[test]
    fn resume_seek_does_not_invalidate_the_loaded_source_witness() {
        let mut adapter = fixture();
        adapter.handle_event(ack(10, None));
        adapter.handle_event(MpvEvent::StartFile {
            playlist_entry_id: 1,
        });
        adapter.handle_event(MpvEvent::FileLoaded);
        adapter.handle_event(MpvEvent::Seek);
        adapter.handle_event(ack(11, Some(MpvNode::String("/fixture".into()))));
        assert!(matches!(
            adapter.take_companion_start(Uuid::from_u128(7)),
            Some(Ok(_))
        ));
        assert!(adapter.companion_requests_quiescent());
    }
    #[test]
    fn selected_started_refuses_foreign_source_duplicate_load_and_lost_native_events()
     {
        for case in 0..4 {
            let mut adapter = fixture();
            adapter.handle_event(ack(10, None));
            adapter.handle_event(MpvEvent::StartFile {
                playlist_entry_id: 1,
            });
            if case == 1 {
                adapter.handle_event(MpvEvent::StartFile {
                    playlist_entry_id: 2,
                });
            }
            if case == 2 {
                adapter.handle_event(MpvEvent::QueueOverflow);
            }
            adapter.handle_event(MpvEvent::FileLoaded);
            if case == 3 {
                adapter.handle_event(MpvEvent::PropertyChanged(
                    MpvPropertyChange {
                        id: ferrex_player_mpv::MpvObservationId::new(1),
                        name: "pause".into(),
                        value: Some(MpvNode::Bool(true)),
                        registered: true,
                    },
                ));
            }
            adapter.handle_event(ack(
                11,
                Some(MpvNode::String(
                    if case == 0 {
                        "file:///foreign"
                    } else {
                        "file:///fixture"
                    }
                    .into(),
                )),
            ));
            assert!(matches!(
                adapter.take_companion_start(Uuid::from_u128(7)),
                Some(Err(()))
            ));
            if case == 2 {
                assert_eq!(adapter.companion_drain_failure(),Some(crate::companion_receiver::ExecutorDrainFailure::NativeEventLoss));
            }
        }
    }
}
