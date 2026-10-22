//! Feature-owned projection of actual native facts plus acknowledged authority.
use super::observation_order::{advances_expected, same_native_frame};
use super::{
    ReceiverIdentity,
    driver::{DriverError, millis, validate_native_snapshot, volume_level},
};
use ferrex_core::api::types::companion::connected::*;
use ferrex_player_playback::{
    companion_receiver::{
        ConfirmedNativeChannelStart, ConfirmedNativeControl,
        ConfirmedNativeStart, EmptyRuntimeReadback, NativeEofBoundary,
        NativeOwnerIdentity, ReceiverPlaybackContext as NativeContext,
        ReceiverReadback,
    },
    contract::{
        EventSequence, PlaybackSnapshot, PlaybackState, SessionGeneration,
    },
};
#[derive(Debug, Clone)]
pub struct ProjectedSnapshot {
    pub(super) native: ReceiverReadback,
    pub(super) snapshot: ReceiverSnapshot,
}
#[derive(Debug, Clone)]
pub struct ProjectedEmptyRuntime {
    pub(super) native: EmptyRuntimeReadback,
    pub(super) snapshot: ReceiverSnapshot,
}
impl ProjectedEmptyRuntime {
    pub fn snapshot(&self) -> &ReceiverSnapshot {
        &self.snapshot
    }
}
impl ProjectedSnapshot {
    pub fn snapshot(&self) -> &ReceiverSnapshot {
        &self.snapshot
    }
}
#[derive(Debug)]
pub struct ProjectedEof {
    pub(super) native: NativeEofBoundary,
    pub(super) snapshot: ReceiverSnapshot,
}
impl ProjectedEof {
    pub fn snapshot(&self) -> &ReceiverSnapshot {
        &self.snapshot
    }
    pub fn native(&self) -> &NativeEofBoundary {
        &self.native
    }
}
#[derive(Debug, Clone)]
pub struct SnapshotProjector {
    identity: ReceiverIdentity,
    epoch: u64,
    last: Option<ReceiverSnapshot>,
    local_stamp: Option<(u64, u64)>,
    remote_stamp: Option<(u64, u64)>,
    gate: super::driver::EffectFence,
    last_correlated: Option<(SessionGeneration, EventSequence)>,
    first_sequence: u64,
    native_observation_revision: u64,
    native_observation_protocol: bool,
    boundary_reporters_bound: bool,
}
impl SnapshotProjector {
    pub(super) fn native_observation_protocol(&mut self, enabled: bool) {
        self.native_observation_protocol = enabled;
    }
    pub fn latest(&self) -> Option<&ReceiverSnapshot> {
        self.last.as_ref()
    }
    pub(super) fn can_replace(&self, current: &Self) -> bool {
        self.identity.run_id == current.identity.run_id
            && self.identity.incarnation == current.identity.incarnation
            && self.epoch >= current.epoch
            && match (&self.last, &current.last) {
                (Some(next), Some(old)) => {
                    next == old
                        || super::observation_order::observed_after(next, old)
                }
                (Some(_), None) => true,
                _ => false,
            }
    }
    pub fn control_epoch(&self) -> u64 {
        self.epoch
    }
    pub(super) fn bind_boundary_reporters(&mut self) {
        self.boundary_reporters_bound = true;
    }
    /// Epoch must be the service's acknowledged control epoch, never a guessed
    /// local intent count. Channel context revisions likewise come from its owner.
    pub fn new(
        receiver: &super::Receiver,
        ack: &super::driver::AcknowledgedEpoch,
    ) -> Result<Self, DriverError> {
        receiver.check_current().map_err(|_| DriverError::Fenced)?;
        if ack.run != receiver.identity().run_id
            || ack.incarnation != receiver.identity().incarnation
        {
            return Err(DriverError::Fenced);
        }
        receiver.effect_fence.check(ack.run, ack.local_gate)?;
        Ok(Self {
            identity: receiver.identity().clone(),
            epoch: ack.epoch,
            last: None,
            local_stamp: None,
            remote_stamp: None,
            gate: receiver.effect_fence.clone(),
            last_correlated: None,
            first_sequence: ack
                .snapshot_sequence
                .map_or(Some(1), |sequence| sequence.checked_add(1))
                .filter(|sequence| *sequence <= i64::MAX as u64)
                .ok_or(DriverError::Unavailable)?,
            native_observation_revision: 0,
            native_observation_protocol: false,
            boundary_reporters_bound: false,
        })
    }
    pub fn acknowledge_epoch(
        &mut self,
        ack: super::driver::AcknowledgedEpoch,
    ) -> Result<(), DriverError> {
        self.gate.check(ack.run, ack.local_gate)?;
        if ack.run != self.identity.run_id
            || ack.incarnation != self.identity.incarnation
            || ack.epoch <= self.epoch
        {
            return Err(DriverError::Fenced);
        }
        self.epoch = ack.epoch;
        self.local_stamp = None;
        self.remote_stamp = None;
        Ok(())
    }
    pub(super) fn live_input_current(
        &self,
        binding: &ferrex_player_playback::companion_receiver::NativeBinding,
    ) -> bool {
        let stamp = binding.local_control_stamp();
        self.last.as_ref().is_some_and(|last| {
            last.fence.local_generation == binding.generation.get()
        }) && (self.local_stamp == Some(stamp)
            || self.remote_stamp == Some(stamp))
    }
    pub fn expect_remote(
        &mut self,
        pending: &super::driver::PendingExecution,
    ) -> Result<(), DriverError> {
        if pending.run_id() != self.identity.run_id {
            return Err(DriverError::Fenced);
        }
        self.remote_stamp =
            Some(pending.native_binding().local_control_stamp());
        Ok(())
    }
    pub fn expect_transfer_source(
        &mut self,
        pending: &super::driver::PendingTransferSource,
    ) -> Result<(), DriverError> {
        self.expect_native_control(pending.run_id(), pending.native_binding())
    }
    pub(super) fn expect_native_control(
        &mut self,
        run: uuid::Uuid,
        binding: &ferrex_player_playback::companion_receiver::NativeBinding,
    ) -> Result<(), DriverError> {
        self.gate.check(run, self.gate.local_gate())?;
        if run != self.identity.run_id {
            return Err(DriverError::Fenced);
        }
        self.remote_stamp = Some(binding.local_control_stamp());
        Ok(())
    }
    pub fn project(
        &mut self,
        native: ReceiverReadback,
        context: PlaybackContext,
    ) -> Result<ProjectedSnapshot, DriverError> {
        self.project_inner(native, context, None)
    }
    /// Use the actual frame sealed with the getter witness. A later passive
    /// session snapshot cannot replace its correlated completion sample.
    pub fn project_observation(
        &mut self,
        witness: &ConfirmedNativeControl,
        context: PlaybackContext,
    ) -> Result<ProjectedSnapshot, DriverError> {
        let native = witness.readback();
        if native.binding != witness.binding
            || native.snapshot.generation != witness.binding.generation
            || native.snapshot.last_sequence != Some(witness.event_sequence)
        {
            return Err(DriverError::Fenced);
        }
        self.project_inner(
            native.clone(),
            context,
            Some((witness.binding.generation, witness.event_sequence)),
        )
    }
    pub fn project_eof(
        &mut self,
        native: NativeEofBoundary,
        context: PlaybackContext,
    ) -> Result<ProjectedEof, DriverError> {
        let mut projected = self.project_inner(
            native.readback().clone(),
            context.clone(),
            None,
        )?;
        if projected.snapshot.state != RuntimeState::Ended
            || projected.snapshot.position.is_none()
        {
            return Err(DriverError::Invalid);
        }
        // This is the original actual terminal frame, not a later player read or
        // a watch-counter substitution. Preserve its own native watermark and
        // final optional duration, including a genuine unknown-duration EOF.
        let raw = &native.readback().snapshot;
        projected.snapshot.position = Some(ConfirmedPosition {
            event_sequence: raw
                .last_sequence
                .ok_or(DriverError::Invalid)?
                .get(),
            position_ms: millis(raw.position)?,
            duration_ms: raw.duration.map(millis).transpose()?,
        });
        projected.snapshot.capabilities = ReceiverCapabilities {
            contexts: vec![context.kind()],
            actions: vec![ActionKind::QueueMove, ActionKind::QueueRemove],
        };
        self.advance_freshness(&mut projected.snapshot, None)?;
        Ok(ProjectedEof {
            native,
            snapshot: projected.snapshot,
        })
    }
    pub fn project_empty(
        &mut self,
        native: EmptyRuntimeReadback,
        contexts: &[ContextKind],
    ) -> Result<ProjectedEmptyRuntime, DriverError> {
        self.project_empty_with_capabilities(
            native,
            self.empty_capabilities(contexts),
        )
    }
    pub(super) fn project_source_target(
        &mut self,
        native: EmptyRuntimeReadback,
        action: &Action,
        target: ContextKind,
    ) -> Result<ProjectedEmptyRuntime, DriverError> {
        let capabilities = self.source_target_capabilities(action, target)?;
        self.project_empty_with_capabilities(native, capabilities)
    }
    fn empty_capabilities(
        &self,
        contexts: &[ContextKind],
    ) -> ReceiverCapabilities {
        ReceiverCapabilities {
            contexts: contexts.to_vec(),
            actions: if self.boundary_reporters_bound {
                vec![ActionKind::PlaySelected, ActionKind::Transfer]
            } else {
                vec![ActionKind::PlaySelected]
            },
        }
    }
    fn source_target_capabilities(
        &self,
        action: &Action,
        target: ContextKind,
    ) -> Result<ReceiverCapabilities, DriverError> {
        let (kind, next) = match action {
            Action::NextEpisode => {
                (ContextKind::Ordinary, Some(ActionKind::NextEpisode))
            }
            Action::NextItem => {
                (ContextKind::FiniteChannel, Some(ActionKind::NextItem))
            }
            Action::NextTurn => {
                (ContextKind::PersonalChannel, Some(ActionKind::NextTurn))
            }
            Action::PlaySelected {
                target: StartTarget::OrdinaryMedia { .. },
                placement: Placement::Now,
            } => (ContextKind::Ordinary, None),
            Action::PlaySelected {
                target: StartTarget::FiniteChannel { .. },
                placement: Placement::Now,
            } => (ContextKind::FiniteChannel, None),
            Action::PlaySelected {
                target: StartTarget::PersonalChannel { .. },
                placement: Placement::Now,
            } => (ContextKind::PersonalChannel, None),
            _ => return Err(DriverError::Invalid),
        };
        if kind != target {
            return Err(DriverError::Invalid);
        }
        let mut capabilities = self.empty_capabilities(&[target]);
        if let Some(next) = next {
            if !self.boundary_reporters_bound {
                return Err(DriverError::Unavailable);
            }
            capabilities.actions.push(next);
        }
        Ok(capabilities)
    }
    fn project_empty_with_capabilities(
        &mut self,
        native: EmptyRuntimeReadback,
        capabilities: ReceiverCapabilities,
    ) -> Result<ProjectedEmptyRuntime, DriverError> {
        let raw = native.snapshot();
        let stamp = native.local_control_stamp();
        if raw.generation.get() == 0
            || native.owner().generation() != raw.generation
            || raw.state != PlaybackState::Idle
            || self.last.as_ref().is_some_and(|last| {
                last.fence.local_generation > raw.generation.get()
            })
        {
            return Err(DriverError::Fenced);
        }
        if self.last.as_ref().is_some_and(|last| {
            last.fence.local_generation == raw.generation.get()
        }) && self.local_stamp.is_some_and(|old| old != stamp)
        {
            return Err(DriverError::EpochSynchronizationRequired);
        }
        let mut snapshot = ReceiverSnapshot {
            native_observation_revision: None,
            version: 1,
            fence: ReceiverFence {
                incarnation: self.identity.incarnation,
                control_epoch: self.epoch,
                local_generation: raw.generation.get(),
            },
            sequence: self
                .last
                .as_ref()
                .map_or(self.first_sequence, |last| last.sequence),
            context: None,
            state: RuntimeState::Idle,
            position: None,
            volume: None,
            audio_tracks: vec![],
            subtitle_tracks: vec![],
            selected_audio: None,
            selected_subtitle: None,
            capabilities,
        };
        self.advance_freshness(&mut snapshot, None)?;
        self.local_stamp = Some(stamp);
        self.remote_stamp = None;
        Ok(ProjectedEmptyRuntime { native, snapshot })
    }
    pub fn project_started(
        &mut self,
        witness: &ConfirmedNativeStart,
        expected: &ExpectedPlayback,
    ) -> Result<ReceiverSnapshot, DriverError> {
        self.project_started_inner(
            witness.snapshot(),
            witness.owner(),
            witness.local_control_stamp(),
            PlaybackContext::Ordinary {
                binding: witness.binding().clone(),
            },
            expected,
        )
    }
    pub fn project_channel_started(
        &mut self,
        witness: &ConfirmedNativeChannelStart,
        context: PlaybackContext,
        expected: &ExpectedPlayback,
    ) -> Result<ReceiverSnapshot, DriverError> {
        let matches = match (witness.context(), &context) {
            (
                NativeContext::FiniteChannel(actual),
                PlaybackContext::FiniteChannel { ticket, .. },
            ) => *actual == ticket.clone().into(),
            (
                NativeContext::PersonalChannel(actual),
                PlaybackContext::PersonalChannel { ticket, .. },
            ) => actual == ticket,
            _ => false,
        };
        if !matches {
            return Err(DriverError::Fenced);
        }
        self.project_started_inner(
            witness.snapshot(),
            witness.owner(),
            witness.local_control_stamp(),
            context,
            expected,
        )
    }
    fn project_started_inner(
        &mut self,
        raw: &PlaybackSnapshot,
        owner: NativeOwnerIdentity,
        stamp: (u64, u64),
        context: PlaybackContext,
        expected: &ExpectedPlayback,
    ) -> Result<ReceiverSnapshot, DriverError> {
        let sequence = raw.last_sequence.ok_or(DriverError::Unknown)?;
        if expected.fence.incarnation != self.identity.incarnation
            || expected.fence.control_epoch != self.epoch
            || expected.fence.local_generation != raw.generation.get()
            || owner.generation() != raw.generation
        {
            return Err(DriverError::Fenced);
        }
        let position = raw
            .first_playing_position
            .as_ref()
            .map(|observation| -> Result<ConfirmedPosition, DriverError> {
                Ok(ConfirmedPosition {
                    event_sequence: observation.sequence.get(),
                    position_ms: millis(observation.position)?,
                    duration_ms: raw.duration.map(millis).transpose()?,
                })
            })
            .transpose()?
            .or(if raw.state == PlaybackState::Paused {
                raw.last_position_sequence
                    .map(|sequence| -> Result<ConfirmedPosition, DriverError> {
                        Ok(ConfirmedPosition {
                            event_sequence: sequence.get(),
                            position_ms: millis(raw.position)?,
                            duration_ms: raw
                                .duration
                                .map(millis)
                                .transpose()?,
                        })
                    })
                    .transpose()?
            } else {
                None
            });
        let mut actions = vec![
            ActionKind::Play,
            ActionKind::Pause,
            ActionKind::SetVolume,
            ActionKind::SetMuted,
        ];
        if raw.capabilities.seek
            && raw.capabilities.correlated_seek
            && position.is_some()
        {
            actions.push(ActionKind::Seek);
        }
        if raw.capabilities.audio_track_selection
            && !raw.tracks.audio.is_empty()
        {
            actions.push(ActionKind::SelectAudio);
        }
        if raw.capabilities.subtitle_track_selection {
            actions.push(ActionKind::SelectSubtitle);
        }
        let mut snapshot = ReceiverSnapshot {
            native_observation_revision: None,
            version: 1,
            fence: expected.fence.clone(),
            sequence: self
                .last
                .as_ref()
                .map_or(self.first_sequence, |last| last.sequence),
            context: Some(context.clone()),
            state: runtime_state(raw.state),
            position,
            volume: None,
            audio_tracks: vec![],
            subtitle_tracks: vec![],
            selected_audio: None,
            selected_subtitle: None,
            capabilities: ReceiverCapabilities {
                contexts: vec![context.kind()],
                actions,
            },
        };
        self.advance_freshness(
            &mut snapshot,
            Some((raw.generation, sequence)),
        )?;
        self.local_stamp = Some(stamp);
        self.remote_stamp = None;
        if !advances_expected(&snapshot, expected.snapshot_sequence) {
            return Err(DriverError::Fenced);
        }
        Ok(snapshot)
    }
    fn project_inner(
        &mut self,
        native: ReceiverReadback,
        context: PlaybackContext,
        correlated: Option<(SessionGeneration, EventSequence)>,
    ) -> Result<ProjectedSnapshot, DriverError> {
        let raw = &native.snapshot;
        let stamp = native.binding.local_control_stamp();
        if self.last.as_ref().is_some_and(|old| {
            old.fence.local_generation == raw.generation.get()
        }) && self.local_stamp.is_some_and(|old| old != stamp)
            && self.remote_stamp != Some(stamp)
        {
            return Err(DriverError::EpochSynchronizationRequired);
        }

        let position = retain_position(raw, self.last.as_ref())?;
        let mut actions = Vec::new();
        if self.boundary_reporters_bound
            && native.correlated_pause
            && position.is_some()
            && raw.state.is_active()
        {
            actions.extend([
                ActionKind::PlaySelected,
                ActionKind::QueueMove,
                ActionKind::QueueRemove,
                ActionKind::Transfer,
            ]);
            match context.kind() {
                ContextKind::Ordinary
                    if matches!(
                        context.media_id(),
                        ferrex_core::player_prelude::MediaID::Episode(_)
                    ) =>
                {
                    actions.push(ActionKind::NextEpisode)
                }
                ContextKind::FiniteChannel => {
                    actions.push(ActionKind::NextItem)
                }
                ContextKind::PersonalChannel => {
                    actions.push(ActionKind::NextTurn)
                }
                _ => {}
            }
        }
        if native.correlated_pause {
            actions.extend([
                ActionKind::Play,
                ActionKind::Pause,
                ActionKind::SetVolume,
                ActionKind::SetMuted,
            ]);
            if raw.capabilities.seek
                && raw.capabilities.correlated_seek
                && position.is_some()
            {
                actions.push(ActionKind::Seek);
            }
            if raw.capabilities.audio_track_selection
                && !raw.tracks.audio.is_empty()
            {
                actions.push(ActionKind::SelectAudio);
            }
            if raw.capabilities.subtitle_track_selection {
                actions.push(ActionKind::SelectSubtitle);
            }
        }
        let mut snapshot = ReceiverSnapshot {
            native_observation_revision: None,
            version: 1,
            fence: ReceiverFence {
                incarnation: self.identity.incarnation,
                control_epoch: self.epoch,
                local_generation: raw.generation.get(),
            },
            sequence: self
                .last
                .as_ref()
                .map_or(self.first_sequence, |last| last.sequence),
            context: Some(context.clone()),
            state: runtime_state(raw.state),
            position,
            volume: Some(PlayerVolume {
                level: volume_level(raw.volume)?,
                muted: raw.muted,
            }),
            audio_tracks: raw
                .tracks
                .audio
                .iter()
                .map(|track| {
                    track_projection(
                        track.id.as_str(),
                        track.display_name(),
                        track.language.as_deref(),
                    )
                })
                .collect::<Result<_, _>>()?,
            subtitle_tracks: raw
                .tracks
                .subtitles
                .iter()
                .map(|track| {
                    track_projection(
                        track.id.as_str(),
                        track.display_name(),
                        track.language.as_deref(),
                    )
                })
                .collect::<Result<_, _>>()?,
            selected_audio: raw
                .tracks
                .selected_audio
                .as_ref()
                .map(|id| id.as_str().to_owned()),
            selected_subtitle: raw
                .tracks
                .selected_subtitle
                .as_ref()
                .map(|id| id.as_str().to_owned()),
            capabilities: ReceiverCapabilities {
                contexts: vec![context.kind()],
                actions,
            },
        };
        if snapshot.audio_tracks.len() > 64
            || snapshot.subtitle_tracks.len() > 64
        {
            return Err(DriverError::Unavailable);
        }
        validate_native_snapshot(&self.identity, &native, &snapshot)?;
        self.advance_freshness(&mut snapshot, correlated)?;
        self.local_stamp = Some(stamp);
        self.remote_stamp = None;
        Ok(ProjectedSnapshot { native, snapshot })
    }
    fn advance_freshness(
        &mut self,
        snapshot: &mut ReceiverSnapshot,
        correlated: Option<(SessionGeneration, EventSequence)>,
    ) -> Result<(), DriverError> {
        if let Some((generation, sequence)) = correlated {
            if generation.get() != snapshot.fence.local_generation
                || sequence.get() == 0
                || self
                    .last_correlated
                    .is_some_and(|previous| (generation, sequence) <= previous)
            {
                return Err(DriverError::Fenced);
            }
        }
        // Capture one canonical native frame before either transport queues it.
        // Delivery counters, authority and correlated no-op getters remain
        // independent of native observation ordering.
        let same_generation = self.last.as_ref().is_some_and(|last| {
            last.fence.local_generation == snapshot.fence.local_generation
        });
        if !same_generation {
            self.native_observation_revision = 1;
        } else if self
            .last
            .as_ref()
            .is_some_and(|last| !same_native_frame(last, snapshot))
        {
            self.native_observation_revision = self
                .native_observation_revision
                .checked_add(1)
                .filter(|value| *value <= i64::MAX as u64)
                .ok_or(DriverError::Unavailable)?;
        }
        snapshot.native_observation_revision = self
            .native_observation_protocol
            .then_some(self.native_observation_revision);
        // Equal values from a fresh correlated getter still constitute a new
        // command observation. Passive identical frames do not gain that status.
        if self
            .last
            .as_ref()
            .is_some_and(|old| old != snapshot || correlated.is_some())
        {
            snapshot.sequence = snapshot
                .sequence
                .checked_add(1)
                .filter(|value| *value <= i64::MAX as u64)
                .ok_or(DriverError::Unavailable)?;
        }
        if let Some(correlated) = correlated {
            self.last_correlated = Some(correlated);
        }
        self.last = Some(snapshot.clone());
        Ok(())
    }
}
fn retain_position(
    raw: &PlaybackSnapshot,
    last: Option<&ReceiverSnapshot>,
) -> Result<Option<ConfirmedPosition>, DriverError> {
    let previous = last
        .filter(|last| last.fence.local_generation == raw.generation.get())
        .and_then(|last| last.position.as_ref());
    match (raw.last_position_sequence, previous) {
        (None, previous) => Ok(previous.cloned()),
        (Some(sequence), Some(previous))
            if sequence.get() < previous.event_sequence =>
        {
            Err(DriverError::Fenced)
        }
        (Some(sequence), Some(previous))
            if sequence.get() == previous.event_sequence =>
        {
            Ok(Some(previous.clone()))
        }
        (Some(sequence), _) if sequence.get() > 0 => {
            Ok(Some(ConfirmedPosition {
                event_sequence: sequence.get(),
                position_ms: millis(raw.position)?,
                duration_ms: raw.duration.map(millis).transpose()?,
            }))
        }
        _ => Err(DriverError::Invalid),
    }
}
fn runtime_state(state: PlaybackState) -> RuntimeState {
    match state {
        PlaybackState::Idle => RuntimeState::Idle,
        PlaybackState::Loading => RuntimeState::Loading,
        PlaybackState::Playing | PlaybackState::Buffering => {
            RuntimeState::Playing
        }
        PlaybackState::Paused => RuntimeState::Paused,
        PlaybackState::Seeking => RuntimeState::Seeking,
        PlaybackState::Stopping | PlaybackState::Ended => RuntimeState::Ended,
        PlaybackState::Failed | PlaybackState::Terminated => {
            RuntimeState::Failed
        }
    }
}
fn track_projection(
    id: &str,
    label: &str,
    language: Option<&str>,
) -> Result<Track, DriverError> {
    if id.is_empty() || id.len() > 128 {
        return Err(DriverError::Unavailable);
    }
    Ok(Track {
        id: id.into(),
        label: bounded_label(label),
        language: language.map(bounded_label),
    })
}
fn bounded_label(value: &str) -> String {
    let mut end = value.len().min(256);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}
#[cfg(test)]
mod tests;
