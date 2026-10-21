//! One native load/observe lifecycle for selected starts, queued starts and moves.
//! Protocol adapters retain their distinct permits and reporting, while native
//! dispatch, cancellation and observed-start validation have one implementation.
use super::*;
use ferrex_player_playback::{
    companion_receiver::{
        AllocatedNativeRuntime, ConfirmedNativeChannelStart,
        ConfirmedNativeStart, NativeChannelStartReadback,
        NativeStartPreferences, NativeStartReadback, PendingNativeChannelStart,
        PendingNativeStart, ReceiverPlaybackContext as NativeContext,
    },
    contract::PlaybackSource,
};

#[derive(Debug)]
enum PendingEngineLoad {
    Ordinary(PendingNativeStart),
    Channel(PendingNativeChannelStart),
}

#[derive(Debug)]
pub(super) struct NativeLoad {
    context: PlaybackContext,
    execution: Uuid,
    pending: PendingEngineLoad,
}

pub(super) enum NativeLoadReadback {
    Pending(NativeLoad),
    Started {
        witness: NativeStartedWitness,
        snapshot: ReceiverSnapshot,
    },
    Unknown,
}

#[derive(Debug)]
pub enum NativeStartedWitness {
    Ordinary(ConfirmedNativeStart),
    Channel {
        native: ConfirmedNativeChannelStart,
        context: PlaybackContext,
    },
}
impl NativeStartedWitness {
    pub fn owner(&self) -> NativeOwnerIdentity {
        match self {
            Self::Ordinary(witness) => witness.owner(),
            Self::Channel { native, .. } => native.owner(),
        }
    }
    pub fn context(&self) -> PlaybackContext {
        match self {
            Self::Ordinary(w) => PlaybackContext::Ordinary {
                binding: w.binding().clone(),
            },
            Self::Channel { context, .. } => context.clone(),
        }
    }
    pub fn correlation(&self) -> Uuid {
        match self {
            Self::Ordinary(w) => w.correlation(),
            Self::Channel { native, .. } => native.correlation(),
        }
    }
}

impl NativeLoad {
    pub(super) fn dispatch(
        player: &mut PlayerDomainState,
        allocation: AllocatedNativeRuntime,
        execution: Uuid,
        context: PlaybackContext,
        source: PlaybackSource,
        resume: Duration,
        deadline: Instant,
        preferences: NativeStartPreferences,
    ) -> Result<Self, DriverError> {
        let pending = match native_context(&context) {
            NativeContext::Ordinary(binding) => PendingEngineLoad::Ordinary(
                player
                    .submit_companion_ordinary_start_with_preferences(
                        allocation,
                        execution,
                        binding,
                        source,
                        resume,
                        deadline,
                        preferences,
                    )
                    .map_err(|_| DriverError::Unknown)?,
            ),
            channel => PendingEngineLoad::Channel(
                player
                    .submit_companion_channel_start_with_preferences(
                        allocation,
                        execution,
                        channel,
                        source,
                        resume,
                        deadline,
                        preferences,
                    )
                    .map_err(|_| DriverError::Unknown)?,
            ),
        };
        Ok(Self {
            context,
            execution,
            pending,
        })
    }

    pub(super) fn abandon(self, player: &mut PlayerDomainState) {
        match self.pending {
            PendingEngineLoad::Ordinary(pending) => {
                player.abandon_companion_start(pending)
            }
            PendingEngineLoad::Channel(pending) => {
                player.abandon_companion_channel_start(pending)
            }
        }
    }

    pub(super) fn observe(
        self,
        player: &mut PlayerDomainState,
        projector: &mut SnapshotProjector,
        expected: &ExpectedPlayback,
    ) -> NativeLoadReadback {
        let (witness, projected) = match self.pending {
            PendingEngineLoad::Ordinary(pending) => {
                match player.read_companion_start(pending) {
                    NativeStartReadback::Pending(pending) => {
                        return NativeLoadReadback::Pending(Self {
                            pending: PendingEngineLoad::Ordinary(pending),
                            ..self
                        });
                    }
                    NativeStartReadback::Unknown => {
                        return NativeLoadReadback::Unknown;
                    }
                    NativeStartReadback::Started(witness) => {
                        let projected =
                            projector.project_started(&witness, expected);
                        (NativeStartedWitness::Ordinary(witness), projected)
                    }
                }
            }
            PendingEngineLoad::Channel(pending) => {
                match player.read_companion_channel_start(pending) {
                    NativeChannelStartReadback::Pending(pending) => {
                        return NativeLoadReadback::Pending(Self {
                            pending: PendingEngineLoad::Channel(pending),
                            ..self
                        });
                    }
                    NativeChannelStartReadback::Unknown => {
                        return NativeLoadReadback::Unknown;
                    }
                    NativeChannelStartReadback::Started(native) => {
                        let projected = projector.project_channel_started(
                            &native,
                            self.context.clone(),
                            expected,
                        );
                        (
                            NativeStartedWitness::Channel {
                                native,
                                context: self.context.clone(),
                            },
                            projected,
                        )
                    }
                }
            }
        };
        match projected {
            Ok(snapshot)
                if witness.correlation() == self.execution
                    && witness.context() == self.context =>
            {
                NativeLoadReadback::Started { witness, snapshot }
            }
            _ => NativeLoadReadback::Unknown,
        }
    }
}

/// Keep domain identity conversion shared by every load entry point.
pub(super) fn native_context(context: &PlaybackContext) -> NativeContext {
    match context {
        PlaybackContext::Ordinary { binding } => {
            NativeContext::Ordinary(binding.clone())
        }
        PlaybackContext::FiniteChannel { ticket, .. } => {
            NativeContext::FiniteChannel(ticket.clone().into())
        }
        PlaybackContext::PersonalChannel { ticket, .. } => {
            NativeContext::PersonalChannel(ticket.clone())
        }
    }
}
