//! Consuming native controls. Wire authorization and durable intake live above.
use super::*;
use crate::contract::TrackId;

#[derive(Debug, Clone, PartialEq)]
pub enum NativeAction {
    Paused(bool),
    Seek(Duration),
    Volume(f64),
    Muted(bool),
    Audio(TrackId),
    Subtitle(Option<TrackId>),
}
#[derive(Debug, Clone, PartialEq)]
pub enum NativeEffect {
    Paused(bool),
    Seek(Duration),
    Volume { level: f64, muted: bool },
    Audio(TrackId),
    Subtitle(Option<TrackId>),
}
#[derive(Debug)]
pub(crate) struct EngineControlWitness {
    pub snapshot: PlaybackSnapshot,
    pub effect: NativeEffect,
    pub sequence: EventSequence,
    pub observed_at: Instant,
}
#[derive(Debug)]
pub struct PendingNativeControl {
    binding: NativeBinding,
    correlation: Uuid,
    action: NativeAction,
    deadline: Instant,
    pause: Option<PendingNativePause>,
}
#[derive(Debug)]
pub struct ConfirmedNativeControl {
    readback: ReceiverReadback,
    pub binding: NativeBinding,
    pub correlation: Uuid,
    pub effect: NativeEffect,
    pub event_sequence: EventSequence,
    pub observed_at: Instant,
}
#[derive(Debug)]
pub enum NativeControlReadback {
    Pending(PendingNativeControl),
    Confirmed(ConfirmedNativeControl),
    Unknown,
}

impl NativeBinding {
    fn admits_control(&self, current: &Self, action: &NativeAction) -> bool {
        let mut expected = self.clone();
        match action {
            NativeAction::Audio(id)
                if current.track_catalog.selected_audio.as_ref()
                    == Some(id) =>
            {
                expected.track_catalog.selected_audio = Some(id.clone());
            }
            NativeAction::Subtitle(id)
                if current.track_catalog.selected_subtitle == *id =>
            {
                expected.track_catalog.selected_subtitle = id.clone();
            }
            _ => {}
        }
        expected.admits(current)
    }
}

impl PlayerDomainState {
    pub fn submit_companion_control(
        &mut self,
        expected: NativeBinding,
        correlation: Uuid,
        action: NativeAction,
        deadline: Instant,
    ) -> Result<PendingNativeControl, ReceiverRejection> {
        if let NativeAction::Paused(paused) = action {
            let pause = self.submit_companion_pause(
                expected.clone(),
                correlation,
                paused,
                deadline,
            )?;
            return Ok(PendingNativeControl {
                binding: pause.binding.clone(),
                correlation,
                action,
                deadline,
                pause: Some(pause),
            });
        }
        if correlation.is_nil() {
            return Err(ReceiverRejection::InvalidCorrelation);
        }
        if Instant::now() >= deadline {
            return Err(ReceiverRejection::Expired);
        }
        let current = self.companion_readback()?;
        if !expected.admits(&current.binding) {
            return Err(ReceiverRejection::BindingChanged);
        }
        let supported = match &action {
            NativeAction::Seek(position) => {
                current.snapshot.capabilities.seek
                    && current.snapshot.capabilities.correlated_seek
                    && current.snapshot.last_position_sequence.is_some()
                    && current
                        .snapshot
                        .duration
                        .is_none_or(|duration| *position <= duration)
            }
            NativeAction::Volume(level) => {
                level.is_finite() && (0.0..=1.0).contains(level)
            }
            NativeAction::Muted(_) => true,
            NativeAction::Audio(id) => {
                current.snapshot.capabilities.audio_track_selection
                    && current
                        .snapshot
                        .tracks
                        .audio
                        .iter()
                        .any(|track| track.id == *id)
            }
            NativeAction::Subtitle(id) => {
                current.snapshot.capabilities.subtitle_track_selection
                    && id.as_ref().is_none_or(|id| {
                        current
                            .snapshot
                            .tracks
                            .subtitles
                            .iter()
                            .any(|track| track.id == *id)
                    })
            }
            NativeAction::Paused(_) => false,
        };
        if !supported || !current.correlated_pause {
            return Err(ReceiverRejection::Unsupported);
        }
        let session = self
            .video_opt
            .as_mut()
            .ok_or(ReceiverRejection::Unavailable)?;
        session.submit_companion_control(
            correlation,
            action.clone(),
            deadline,
        )?;
        let mut binding = current.binding;
        binding.session_revision = session
            .companion_revision()
            .ok_or(ReceiverRejection::Unavailable)?;
        Ok(PendingNativeControl {
            binding,
            correlation,
            action,
            deadline,
            pause: None,
        })
    }

    pub fn read_companion_control(
        &mut self,
        mut pending: PendingNativeControl,
    ) -> NativeControlReadback {
        if let Some(pause) = pending.pause.take() {
            return match self.read_companion_pause(pause) {
                NativePauseReadback::Pending(pause) => {
                    pending.pause = Some(pause);
                    NativeControlReadback::Pending(pending)
                }
                NativePauseReadback::Confirmed(witness) => {
                    NativeControlReadback::Confirmed(ConfirmedNativeControl {
                        readback: witness.readback.clone(),
                        binding: witness.binding,
                        correlation: witness.correlation,
                        effect: NativeEffect::Paused(witness.paused),
                        event_sequence: witness.event_sequence,
                        observed_at: witness.observed_at,
                    })
                }
                NativePauseReadback::Unknown => NativeControlReadback::Unknown,
            };
        }
        let Some(session) = self.video_opt.as_mut() else {
            return NativeControlReadback::Unknown;
        };
        session.synchronize_snapshot();
        let session = self
            .video_opt
            .as_ref()
            .expect("session retained while synchronizing");
        let current = self.capture_companion_binding_inner(
            session.snapshot(),
            session.companion_revision(),
            matches!(pending.action, NativeAction::Seek(_)),
            false,
        );
        if Instant::now() >= pending.deadline
            || current.as_ref().map_or(true, |current| {
                !pending.binding.admits_control(current, &pending.action)
            })
        {
            if let Some(session) = self.video_opt.as_mut()
                && session.snapshot().generation == pending.binding.generation
            {
                session.discard_companion_control(pending.correlation);
            }
            return NativeControlReadback::Unknown;
        }
        let session = self
            .video_opt
            .as_mut()
            .expect("session retained while comparing identity");
        let correlated_pause = session.supports_companion_pause();
        match session.take_companion_control(pending.correlation) {
            Some(Ok(witness)) => NativeControlReadback::Confirmed(
                ConfirmedNativeControl::from_engine(
                    current.unwrap(),
                    pending.correlation,
                    witness,
                    correlated_pause,
                ),
            ),
            Some(Err(())) => NativeControlReadback::Unknown,
            None => NativeControlReadback::Pending(pending),
        }
    }
}

impl PlayerDomainState {
    pub fn abandon_companion_control(&mut self, pending: PendingNativeControl) {
        if let Some(pause) = pending.pause {
            self.discard_native_pause(&pause);
        } else if let Some(session) = self.video_opt.as_mut()
            && session.snapshot().generation == pending.binding.generation
        {
            session.discard_companion_control(pending.correlation);
        }
    }
}

impl PendingNativeControl {
    pub fn binding(&self) -> &NativeBinding {
        &self.binding
    }
}

impl ConfirmedNativeControl {
    pub(crate) fn from_engine(
        binding: NativeBinding,
        correlation: Uuid,
        witness: EngineControlWitness,
        correlated_pause: bool,
    ) -> Self {
        Self {
            readback: ReceiverReadback {
                binding: binding.clone(),
                snapshot: witness.snapshot,
                correlated_pause,
            },
            binding,
            correlation,
            effect: witness.effect,
            event_sequence: witness.sequence,
            observed_at: witness.observed_at,
        }
    }
    /// Actual backend frame captured with this query reply, before later passive
    /// events can move the live session. Borrowing it creates no execution grant.
    pub fn readback(&self) -> &ReceiverReadback {
        &self.readback
    }
}
