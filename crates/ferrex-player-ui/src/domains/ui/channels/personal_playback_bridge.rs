//! Retained-player half of personal Runtime composition. The shared root owns
//! authority binding, the serialized task queue, revisions and presentation.
//! Capture controls before suspension; prepare once when that queue admits them.
use super::authoring::personal::{
    PlaybackIntent,
    runtime::{ObservedEvent, Runtime, RuntimeInput},
};
use super::*;
use ferrex_player_api::channels::{
    PersonalChannelError, PersonalDelivery, PersonalResult, PreparedPersonal,
};

pub(crate) fn retained_ticket(
    state: &State,
) -> Option<&PersonalChannelPlaybackTicket> {
    let player = &state.domains.player.state;
    match &player.pending_identified_playback {
        Some(engine::IdentifiedPlaybackBinding::PersonalChannel(ticket)) => {
            return Some(ticket);
        }
        _ => {}
    }
    match &player.identified_playback {
        Some(engine::IdentifiedPlaybackBinding::PersonalChannel(ticket)) => {
            Some(ticket)
        }
        _ => None,
    }
}

/// Revisions at first dispatch, supplied by the root's negotiated state owner.
/// Switch uses the outgoing session revision; definition revision concerns the
/// destination definition. They are never refreshed on retry.
#[derive(Debug, Clone)]
pub(crate) struct Context {
    pub active_personal: Option<Uuid>,
    pub device_id: Uuid,
    pub mode: ChannelMode,
    pub session_revision: Option<u64>,
    pub definition_revision: Option<u64>,
    /// Current active session ticket, including when the command targets a
    /// different channel. Queued observations cannot cross a committed turn.
    pub active_ticket: Option<PersonalChannelPlaybackTicket>,
    /// Only an item step can leave a replay, preserving the suspended schedule.
    pub item_replay: bool,
}

#[derive(Debug, Clone)]
struct PlayerFence {
    scope: authoring::Scope,
    attempt: u64,
    generation: u64,
    binding: Option<engine::IdentifiedPlaybackBinding>,
    pending_binding: Option<engine::IdentifiedPlaybackBinding>,
    context: engine::PlaybackContext,
    media_id: Option<MediaID>,
}
impl PlayerFence {
    fn capture(state: &State) -> Self {
        let player = &state.domains.player.state;
        Self {
            scope: authoring::Scope::capture(state),
            attempt: player.playback_attempt,
            generation: player.playback_generation.get(),
            binding: player.identified_playback.clone(),
            pending_binding: player.pending_identified_playback.clone(),
            context: player.playback_context.clone(),
            media_id: player.current_media_id,
        }
    }
    fn matches(&self, state: &State) -> bool {
        let player = &state.domains.player.state;
        self.scope == authoring::Scope::capture(state)
            && self.attempt == player.playback_attempt
            && self.generation == player.playback_generation.get()
            && self.binding == player.identified_playback
            && self.pending_binding == player.pending_identified_playback
            && self.context == player.playback_context
            && self.media_id == player.current_media_id
    }
}

/// The existing native identities before and after this Exit's own suspension.
/// D owns the original recovery bound and explicitly requests restoration.
#[derive(Debug, Clone)]
pub(crate) struct SourceContinuation {
    before: PlayerFence,
    mode: ChannelMode,
    after: Option<PlayerFence>,
    input: u64,
    authority: Option<crate::common::messages::ContentTaskAuthority>,
    paused: bool,
    restore_requested: Option<SourceRestoreExpected>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SourceRestoreExpected {
    pub attempt: u64,
    pub generation: u64,
    pub directive: Uuid,
    pub paused: bool,
    pub after_sequence: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SourceRestoreStatus {
    NotApplicable,
    Pending(SourceRestoreExpected),
    Restored(SourceRestoreExpected),
}
#[cfg(test)]
pub(crate) struct NativeRestoreTestPort(
    pub  Box<
        dyn FnMut(&mut ferrex_player_playback::PlayerDomainState, bool) -> bool,
    >,
);
#[cfg(test)]
impl std::fmt::Debug for NativeRestoreTestPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NativeRestoreTestPort")
    }
}
#[cfg(test)]
pub(crate) fn source_restore_test_port(
    state: &mut State,
    port: impl FnMut(&mut ferrex_player_playback::PlayerDomainState, bool) -> bool
    + 'static,
) {
    state.domains.ui.state.channels.source_restore_test_port =
        Some(NativeRestoreTestPort(Box::new(port)));
}
impl SourceContinuation {
    pub(crate) fn capture(state: &State) -> Option<Self> {
        use ferrex_player_playback::contract::PlaybackState;
        if state.domains.player.state.channel_suspended {
            return None;
        }
        let snapshot = state.domains.player.state.playback_snapshot()?;
        let paused = match snapshot.state {
            PlaybackState::Playing => false,
            PlaybackState::Paused => true,
            _ => return None,
        };
        Some(Self {
            before: PlayerFence::capture(state),
            mode: super::personal_playback::authoritative_mode(
                &state.domains.ui.state.channels,
            )
            .clone(),
            after: None,
            input: state.focus.input_generation(),
            authority: crate::common::messages::ContentTaskAuthority::capture(
                state,
            ),
            paused,
            restore_requested: None,
        })
    }
    pub(crate) fn arm(&mut self, state: &State) {
        let after = PlayerFence::capture(state);
        if self.before.scope == after.scope
            && self.before.context == after.context
            && self.before.generation == after.generation
            && self.before.binding == after.binding
            && self.before.pending_binding == after.pending_binding
            && self.before.media_id == after.media_id
            && self.input == state.focus.input_generation()
        {
            self.after = Some(after);
        }
    }
    pub(crate) fn restore(&mut self, state: &mut State) -> SourceRestoreStatus {
        use ferrex_player_playback::contract::{
            PlaybackCommand, PlaybackState,
        };
        let engine::PlaybackContext::Channel(ticket) = &self.before.context
        else {
            return SourceRestoreStatus::NotApplicable;
        };
        let current = super::personal_playback::authoritative_mode(
            &state.domains.ui.state.channels,
        );
        if current.active_channel_id != Some(ticket.channel_id)
            || current.generation != ticket.server_generation
            || current.device_id != self.mode.device_id
        {
            return SourceRestoreStatus::NotApplicable;
        }
        if !self
            .after
            .as_ref()
            .is_some_and(|after| after.matches(state))
            || self.input != state.focus.input_generation()
            || self
                .authority
                .as_ref()
                .is_some_and(|authority| !authority.is_current(state))
            || !state.domains.player.state.playback_snapshot().is_some_and(
                |snapshot| {
                    matches!(
                        snapshot.state,
                        PlaybackState::Playing | PlaybackState::Paused
                    )
                },
            )
        {
            return SourceRestoreStatus::NotApplicable;
        }
        if self.restore_requested.is_none() {
            let engine::PlaybackContext::Channel(ticket) = &self.before.context
            else {
                return SourceRestoreStatus::NotApplicable;
            };
            let expected = SourceRestoreExpected {
                attempt: state.domains.player.state.playback_attempt,
                generation: state
                    .domains
                    .player
                    .state
                    .playback_generation
                    .get(),
                directive: ticket.directive_id,
                paused: self.paused,
                after_sequence: state
                    .domains
                    .player
                    .state
                    .playback_snapshot()
                    .and_then(|s| s.last_sequence)
                    .map(|s| s.get()),
            };
            let player = &mut state.domains.player.state;
            let admitted = if let Some(video) = player.video_opt.as_mut() {
                video
                    .apply_command(PlaybackCommand::SetPaused(self.paused))
                    .is_ok()
            } else {
                #[cfg(test)]
                {
                    state
                        .domains
                        .ui
                        .state
                        .channels
                        .source_restore_test_port
                        .as_mut()
                        .is_some_and(|port| (port.0)(player, self.paused))
                }
                #[cfg(not(test))]
                {
                    false
                }
            };
            if !admitted {
                return SourceRestoreStatus::NotApplicable;
            }
            player.channel_suspended = false;
            self.restore_requested = Some(expected);
        }
        let expected = self.restore_requested.clone().unwrap();
        let observed =
            state.domains.player.state.playback_snapshot().is_some_and(
                |snapshot| {
                    snapshot.generation.get() == expected.generation
                        && snapshot.state
                            == if expected.paused {
                                PlaybackState::Paused
                            } else {
                                PlaybackState::Playing
                            }
                        && snapshot.last_sequence.is_some_and(|sequence| {
                            expected
                                .after_sequence
                                .is_none_or(|before| sequence.get() > before)
                        })
                },
            );
        if observed {
            SourceRestoreStatus::Restored(expected)
        } else {
            SourceRestoreStatus::Pending(expected)
        }
    }
}

#[derive(Debug, Clone)]
enum Command {
    Intent(PlaybackIntent),
    Engine(PersonalChannelCommand),
}
/// A queued control retains its original actual sample. Only its revisions are
/// supplied at first dispatch, after the preceding receipt has been admitted.
#[derive(Debug, Clone)]
pub(crate) struct Capture {
    pub command_id: Uuid,
    command: Command,
    ticket: Option<PersonalChannelPlaybackTicket>,
    observation: Option<PersonalChannelPlaybackObservation>,
    fence: PlayerFence,
}
fn invalid() -> PersonalChannelError {
    PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
}
fn suspend(state: &mut State) {
    if !state.domains.player.state.channel_suspended {
        pause_engine(state);
    }
}
impl Capture {
    /// An acknowledged checkpoint already committed this exact sample. Controls
    /// may omit that repeated heartbeat before its first preparation, preserving
    /// the server's confirmed position. An uncertain checkpoint is never proof.
    pub fn omit_acknowledged_checkpoint(
        mut self,
        acknowledged: Option<&PersonalChannelPlaybackObservation>,
    ) -> Self {
        if self.observation.as_ref().is_some()
            && self.observation.as_ref() == acknowledged
        {
            match &mut self.command {
                Command::Intent(PlaybackIntent::Exit(_)) => {
                    self.observation = None
                }
                Command::Engine(
                    PersonalChannelCommand::Exit { observation }
                    | PersonalChannelCommand::NextItem { observation, .. }
                    | PersonalChannelCommand::PreviousItem {
                        observation, ..
                    }
                    | PersonalChannelCommand::SkipTurn { observation, .. },
                ) => {
                    *observation = None;
                    self.observation = None;
                }
                _ => {}
            }
        }
        self
    }
    pub fn is_exit_for(&self, ticket: &PersonalChannelPlaybackTicket) -> bool {
        self.ticket.as_ref() == Some(ticket)
            && matches!(
                self.command,
                Command::Intent(PlaybackIntent::Exit(_))
                    | Command::Engine(PersonalChannelCommand::Exit { .. })
            )
    }
    pub(crate) fn quiet_exit(
        state: &State,
        channel: Uuid,
        command_id: Uuid,
    ) -> Self {
        Self {
            command_id,
            command: Command::Intent(PlaybackIntent::Exit(channel)),
            ticket: None,
            observation: None,
            fence: PlayerFence::capture(state),
        }
    }
    pub fn intent(
        state: &mut State,
        command_id: Uuid,
        intent: PlaybackIntent,
    ) -> PersonalResult<Self> {
        if command_id.is_nil() {
            return Err(invalid());
        }
        if matches!(
            state.domains.player.state.playback_context,
            engine::PlaybackContext::Channel(_)
        ) && retained_ticket(state).is_none()
        {
            // Root must capture/acknowledge finite Exit before creating the
            // personal Start. Do not suspend away the finite sample here.
            return Err(invalid());
        }
        let ticket = retained_ticket(state).cloned();
        let observation = ferrex_player_playback::update::confirmed_personal_channel_observation(&state.domains.player.state);
        // Suspension changes the local attempt. The observation precedes it;
        // the response guard follows it, so our own suspension is not stale.
        suspend(state);
        Ok(Self {
            command_id,
            command: Command::Intent(intent),
            ticket,
            observation,
            fence: PlayerFence::capture(state),
        })
    }
    /// Called for the typed personal port, never the finite Engine message.
    /// Validation admits the captured payload without reading a newer position.
    pub fn engine(
        state: &mut State,
        command_id: Uuid,
        command: PersonalChannelCommand,
    ) -> PersonalResult<Self> {
        if command_id.is_nil() {
            return Err(invalid());
        }
        let ticket = retained_ticket(state).cloned().ok_or_else(invalid)?;
        let observation = match &command {
            PersonalChannelCommand::Checkpoint { observation }
            | PersonalChannelCommand::Pause { observation } => {
                Some(observation.clone())
            }
            PersonalChannelCommand::CompleteItem {
                ticket: bound,
                observation,
                ..
            } if bound == &ticket => Some(observation.clone()),
            PersonalChannelCommand::SkipTurn {
                ticket: bound,
                observation,
            }
            | PersonalChannelCommand::NextItem {
                ticket: bound,
                observation,
            }
            | PersonalChannelCommand::PreviousItem {
                ticket: bound,
                observation,
            } if bound == &ticket => observation.clone(),
            PersonalChannelCommand::Exit { observation } => observation.clone(),
            PersonalChannelCommand::RetryCurrent { ticket: bound }
            | PersonalChannelCommand::LoadFailed { ticket: bound }
                if bound == &ticket =>
            {
                None
            }
            PersonalChannelCommand::Resume { channel_id }
                if *channel_id == ticket.ticket.channel_id =>
            {
                None
            }
            _ => return Err(invalid()),
        };
        if !matches!(&state.domains.player.state.playback_context, engine::PlaybackContext::Channel(active) if active == &ticket.ticket.clone().into())
            || state.domains.player.state.current_media_id
                != Some(ticket.ticket.media_id)
            || observation.as_ref().is_some_and(|sample| {
                sample.ticket != ticket
                    || sample.local_engine_generation
                        != state.domains.player.state.playback_generation.get()
                    || sample.event_sequence == 0
            })
        {
            return Err(invalid());
        }
        if !matches!(command, PersonalChannelCommand::Checkpoint { .. }) {
            suspend(state);
        }
        Ok(Self {
            command_id,
            command: Command::Engine(command),
            ticket: Some(ticket),
            observation,
            fence: PlayerFence::capture(state),
        })
    }
    pub fn is_current(&self, state: &State) -> bool {
        !super::remote_playback::cancelled(state, self.command_id)
            && self.fence.matches(state)
    }
    pub fn channel_id(&self) -> Uuid {
        match self.command {
            Command::Intent(
                PlaybackIntent::Play(id)
                | PlaybackIntent::Resume(id)
                | PlaybackIntent::PlayIfIdle(id, _)
                | PlaybackIntent::TakeOver(id)
                | PlaybackIntent::NextTurn(id)
                | PlaybackIntent::Exit(id)
                | PlaybackIntent::Retry(id),
            ) => id,
            _ => self
                .ticket
                .as_ref()
                .map(|t| t.ticket.channel_id)
                .unwrap_or_default(),
        }
    }
    pub fn is_user_intent(&self) -> bool {
        matches!(self.command, Command::Intent(_))
    }
    pub fn prepare(
        mut self,
        runtime: &mut Runtime,
        context: Context,
    ) -> PersonalResult<Pending> {
        // Only Pending may retry an unresolved request. Recreating a Capture
        // would attach the old serialized body to a replacement player fence.
        if runtime.commands.pending.is_some() {
            return Err(invalid());
        }
        if self.ticket != context.active_ticket {
            match self.command {
                Command::Intent(PlaybackIntent::Exit(_)) => {
                    self.observation = None
                }
                Command::Intent(PlaybackIntent::NextTurn(id)) => {
                    // The prior advance already moved: recover that item rather than skipping twice.
                    self.command = Command::Intent(PlaybackIntent::Resume(id));
                    self.observation = None;
                }
                _ => {}
            }
        }
        let ticket = if self.ticket != context.active_ticket {
            // Pause retires the server ticket. An unobserved Exit/Resume still
            // addresses the active channel; no obsolete ticket is on its wire.
            // Bound observations, Skip and Retry must retain their exact ticket.
            let unbound_control = self.observation.is_none()
                && matches!(
                    self.command,
                    Command::Intent(
                        PlaybackIntent::Play(_)
                            | PlaybackIntent::Resume(_)
                            | PlaybackIntent::PlayIfIdle(_, _)
                            | PlaybackIntent::TakeOver(_)
                            | PlaybackIntent::Exit(_)
                    ) | Command::Engine(
                        PersonalChannelCommand::Resume { .. }
                            | PersonalChannelCommand::Exit {
                                observation: None
                            }
                    )
                );
            if self.ticket.is_some() && !unbound_control {
                return Err(invalid());
            }
            None
        } else {
            self.ticket.clone()
        };
        let input = RuntimeInput {
            active_personal: context.active_personal,
            device_id: context.device_id,
            mode: context.mode,
            session_revision: context.session_revision,
            definition_revision: context.definition_revision,
            ticket,
            observation: self.observation.clone(),
        };
        let channel = || {
            self.ticket
                .as_ref()
                .map(|t| t.ticket.channel_id)
                .ok_or_else(invalid)
        };
        let prepared = match &self.command {
            Command::Intent(PlaybackIntent::NextTurn(id))
                if context.item_replay =>
            {
                let ticket = input
                    .ticket
                    .clone()
                    .filter(|t| t.ticket.channel_id == *id)
                    .ok_or_else(invalid)?;
                runtime.prepare_captured_command(
                    self.command_id,
                    PersonalChannelCommand::NextItem {
                        ticket,
                        observation: input.observation.clone(),
                    },
                    input,
                )
            }
            Command::Intent(intent) => {
                runtime.prepare(self.command_id, *intent, input)
            }
            Command::Engine(PersonalChannelCommand::Checkpoint {
                observation,
            }) => runtime.prepare_observation(
                self.command_id,
                ObservedEvent::Position,
                observation.clone(),
                input,
            ),
            Command::Engine(PersonalChannelCommand::CompleteItem {
                observation,
                ..
            }) => runtime.prepare_observation(
                self.command_id,
                ObservedEvent::Eof,
                observation.clone(),
                input,
            ),
            Command::Engine(PersonalChannelCommand::SkipTurn { .. }) => runtime
                .prepare(
                    self.command_id,
                    PlaybackIntent::NextTurn(channel()?),
                    input,
                ),
            Command::Engine(PersonalChannelCommand::Exit { .. }) => runtime
                .prepare(
                    self.command_id,
                    PlaybackIntent::Exit(channel()?),
                    input,
                ),
            Command::Engine(PersonalChannelCommand::RetryCurrent {
                ..
            }) => runtime.prepare(
                self.command_id,
                PlaybackIntent::Retry(channel()?),
                input,
            ),
            Command::Engine(PersonalChannelCommand::Resume { channel_id }) => {
                runtime.prepare(
                    self.command_id,
                    PlaybackIntent::Resume(*channel_id),
                    input,
                )
            }
            Command::Engine(
                command @ (PersonalChannelCommand::Pause { .. }
                | PersonalChannelCommand::PreviousItem { .. }
                | PersonalChannelCommand::NextItem { .. }
                | PersonalChannelCommand::LoadFailed { .. }),
            ) => runtime.prepare_captured_command(
                self.command_id,
                command.clone(),
                input,
            ),
            _ => Err(invalid()),
        }?;
        Ok(Pending {
            capture: self,
            prepared,
        })
    }
    fn terminal(&self) -> bool {
        matches!(
            self.command,
            Command::Intent(
                PlaybackIntent::Exit(_) | PlaybackIntent::NextTurn(_)
            ) | Command::Engine(
                PersonalChannelCommand::Exit { .. }
                    | PersonalChannelCommand::SkipTurn { .. }
                    | PersonalChannelCommand::NextItem { .. }
                    | PersonalChannelCommand::PreviousItem { .. }
                    | PersonalChannelCommand::CompleteItem { .. }
            )
        )
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Completion {
    pub command_id: Uuid,
    pub result: PersonalResult<PersonalChannelCommandResponse>,
}
#[derive(Debug, Clone)]
pub(crate) struct Pending {
    capture: Capture,
    prepared: PreparedPersonal<NegotiatedChannelCommandResponse>,
}
impl Pending {
    pub fn capture(&self) -> Capture {
        self.capture.clone()
    }
    pub fn checkpoint_observation(
        &self,
    ) -> Option<PersonalChannelPlaybackObservation> {
        matches!(
            self.capture.command,
            Command::Engine(PersonalChannelCommand::Checkpoint { .. })
        )
        .then(|| self.capture.observation.clone())
        .flatten()
    }
    pub fn is_exit_for(&self, ticket: &PersonalChannelPlaybackTicket) -> bool {
        self.capture.is_exit_for(ticket)
    }
    pub fn command_id(&self) -> Uuid {
        self.capture.command_id
    }
    pub fn is_user_intent(&self) -> bool {
        self.capture.is_user_intent()
    }
    /// Retry this task from Pending. Do not create another Capture or Context.
    pub fn submit(&self, runtime: &Runtime) -> Task<Completion> {
        let command_id = self.command_id();
        Task::perform(runtime.submit(self.prepared.clone()), move |result| {
            Completion { command_id, result }
        })
    }
    pub fn acknowledge(
        &self,
        runtime: &mut Runtime,
        state: &State,
        response: PersonalChannelCommandResponse,
        current_mode_revision: u64,
    ) -> PersonalResult<Option<Acknowledged>> {
        if response.receipt.command_id != self.command_id() {
            return Ok(None);
        }
        let Some(ack) = runtime.acknowledge(response, current_mode_revision)?
        else {
            return Ok(None);
        };
        // A replayed Exit has no executable directive. The server can mark its
        // directive noncurrent after retiring the ticket while still returning
        // the exact current inactive mode and paused outgoing session. Only
        // that positively settled no-load result may retire our captured player.
        let settled_exit = self.capture.ticket.as_ref().is_some_and(|ticket| {
            self.capture.is_exit_for(ticket)
                && ack.response.directive.is_none()
                && ack.response.mode.active_channel_id.is_none()
                && ack.response.session.as_ref().is_some_and(|session| {
                    session.id == ticket.ticket.session_id
                        && session.channel_id == ticket.ticket.channel_id
                        && ack.response.receipt.session_revision
                            == Some(session.revision)
                        && session.ticket.is_none()
                        && session.status == PersonalSessionStatus::Paused
                })
        });
        let current =
            !super::remote_playback::cancelled(state, self.command_id())
                && self.capture.fence.scope == authoring::Scope::capture(state)
                && (ack.response.receipt.directive_current || settled_exit)
                && ack.response.receipt.mode_revision
                    == ack.response.mode.revision
                && ack.response.mode.revision >= current_mode_revision;
        Ok(Some(Acknowledged {
            response: ack.response,
            directive: ack.directive,
            capture: self.capture.clone(),
            current,
        }))
    }
    /// Root checks Completion.command_id before applying a failure. Runtime
    /// preserves an earlier uncertain dispatch even after a rejected retry.
    pub fn failed(
        &self,
        runtime: &mut Runtime,
        completion: &Completion,
    ) -> bool {
        if completion.command_id != self.command_id() {
            return false;
        }
        if let Err(error) = &completion.result {
            runtime.failed(error);
        }
        true
    }
}

/// Only Runtime admission creates this consumable engine delivery. A stale
/// receipt may settle its request, but cannot load/reset or restore presentation.
#[derive(Debug)]
pub(crate) struct Acknowledged {
    pub response: PersonalChannelCommandResponse,
    directive: Option<PersonalChannelPlaybackTicket>,
    capture: Capture,
    current: bool,
}
impl Acknowledged {
    pub fn may_apply(&self, state: &State) -> bool {
        self.current
            && self.capture.fence.scope == authoring::Scope::capture(state)
    }
    /// Call after the root has admitted the response mode/session. Missing local
    /// media yields one captured LoadFailed for the same serialized Runtime.
    /// The root separately restores its guarded presentation on terminal exit.
    pub fn apply(
        self,
        state: &mut State,
        mode: &ChannelMode,
        session: Option<&PersonalChannelSessionV2>,
    ) -> (DomainUpdateResult, Option<Capture>) {
        if !self.may_apply(state)
            || !self.capture.fence.matches(state)
            || mode != &self.response.mode
            || !accepts_channel_delivery(&state.domains.ui.state.channels)
        {
            return (DomainUpdateResult::task(Task::none()), None);
        }
        if let Some(ticket) = self.directive {
            if mode.active_channel_id != Some(ticket.ticket.channel_id)
                || !session.is_some_and(|session| {
                    session.id == ticket.ticket.session_id
                        && session.ticket.as_ref() == Some(&ticket)
                })
            {
                return (DomainUpdateResult::task(Task::none()), None);
            }
            let media = state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&ticket.ticket.media_id)
                .ok()
                .and_then(|media| match media {
                    Media::Movie(movie) => Some(movie.file()),
                    Media::Episode(episode) => Some(episode.file()),
                    _ => None,
                });
            if let Some(media) = media {
                super::remote_playback::prepare_native(state, &ticket.ticket);
                let directive = ticket.ticket.directive_id;
                let result = crate::domains::player::update::update_player(state, crate::domains::player::messages::PlayerMessage::PlayPersonalChannelDirective { ticket, media });
                super::remote_playback::native_started(state, directive);
                return (result, None);
            }
            // This accepted target replaces the outgoing decoder even when its
            // local file is absent. Reset captures the old ordinary final sample;
            // retain the new acknowledged ticket separately for Retry/Next/Exit.
            let result = crate::domains::player::update::update_player(
                state,
                crate::domains::player::messages::PlayerMessage::ResetAfterStop,
            );
            state.domains.player.state.pending_identified_playback =
                Some(engine::IdentifiedPlaybackBinding::PersonalChannel(
                    ticket.clone(),
                ));
            state.domains.player.state.pending_channel_ticket =
                Some(ticket.ticket.clone().into());
            state.domains.ui.state.channels.error = Some(
                "This item is unavailable locally. Retry or choose Next turn."
                    .into(),
            );
            let capture = Capture {
                command_id: Uuid::new_v4(),
                command: Command::Engine(PersonalChannelCommand::LoadFailed {
                    ticket: ticket.clone(),
                }),
                ticket: Some(ticket),
                observation: None,
                fence: PlayerFence::capture(state),
            };
            return (result, Some(capture));
        }
        if self.capture.terminal()
            && self.capture.ticket.as_ref().is_some_and(|ticket| {
                session.is_some_and(|session| {
                    session.id == ticket.ticket.session_id
                        && session.channel_id == ticket.ticket.channel_id
                        && session.ticket.is_none()
                        && session.status != PersonalSessionStatus::Playing
                        && session.status
                            != PersonalSessionStatus::NeedsAttention
                })
            })
        {
            return (crate::domains::player::update::update_player(state, crate::domains::player::messages::PlayerMessage::ResetAfterStop), None);
        }
        (DomainUpdateResult::task(Task::none()), None)
    }
}

#[cfg(test)]
#[path = "personal_playback_bridge_tests.rs"]
mod tests;

/// Original broker samples do not call the normal suspension/reset path again.
pub(crate) fn connected_capture(
    state: &State,
    command_id: Uuid,
    command: PersonalChannelCommand,
    ticket: PersonalChannelPlaybackTicket,
) -> PersonalResult<Capture> {
    let observation = match &command {
        PersonalChannelCommand::Checkpoint { observation }
        | PersonalChannelCommand::CompleteItem { observation, .. } => {
            Some(observation.clone())
        }
        PersonalChannelCommand::SkipTurn { observation, .. } => {
            observation.clone()
        }
        _ => return Err(invalid()),
    };
    if retained_ticket(state) != Some(&ticket)
        || observation.as_ref().is_none_or(|o| o.ticket != ticket)
    {
        return Err(invalid());
    }
    Ok(Capture {
        command_id,
        command: Command::Engine(command),
        ticket: Some(ticket),
        observation,
        fence: PlayerFence::capture(state),
    })
}
impl Pending {
    pub(crate) fn connected_packet(
        &self,
        runtime: &Runtime,
    ) -> Option<(PersonalChannelCommandRequest, Vec<u8>)> {
        let request = runtime
            .commands
            .pending
            .as_ref()
            .filter(|r| r.command_id == self.command_id())?
            .clone();
        Some((request, self.prepared.body().to_vec()))
    }
    pub(crate) fn submit_receipt_only(
        &self,
        api: ferrex_player_api::channels::PersonalChannelApi,
    ) -> Task<Completion> {
        let prepared = self.prepared.clone();
        let command_id = self.command_id();
        Task::perform(
            async move {
                api.execute_receipt_only(&prepared).await.and_then(ferrex_player_api::channels::normalize_personal_command_response)
            },
            move |result| Completion { command_id, result },
        )
    }
    pub(crate) fn acknowledge_connected(
        &self,
        runtime: &mut Runtime,
        response: PersonalChannelCommandResponse,
    ) -> PersonalResult<Option<PersonalChannelCommandResponse>> {
        if response.receipt.command_id != self.command_id() {
            return Ok(None);
        }
        let mut quiet = response.clone();
        quiet.directive = None;
        Ok(runtime
            .acknowledge(quiet, response.receipt.mode_revision)?
            .map(|_| response))
    }
    pub(crate) fn apply_connected_eof(
        self,
        state: &mut State,
        request: PersonalChannelCommandRequest,
        response: PersonalChannelCommandResponse,
    ) -> (DomainUpdateResult, Option<Capture>) {
        let mut ack = Acknowledged {
            response: response.clone(),
            directive: response.directive.clone(),
            capture: self.capture,
            current: true,
        };
        if ack.capture.fence.scope != authoring::Scope::capture(state) {
            return (DomainUpdateResult::task(Task::none()), None);
        }
        // The existing once-directive port has consumed the receipt with a quiet
        // response. Re-admit the same original response for SDK delivery only.
        let Some(runtime) =
            state.domains.ui.state.channels.personal_runtime.as_mut()
        else {
            return (DomainUpdateResult::task(Task::none()), None);
        };
        {
            if runtime.commands.pending.is_some() {
                return (DomainUpdateResult::task(Task::none()), None);
            }
            // Preserve original command identity; no network preparation is made.
            if runtime.commands.begin(request).is_err() {
                return (DomainUpdateResult::task(Task::none()), None);
            }
            if let Ok(Some(accepted)) =
                runtime.acknowledge(response.clone(), response.mode.revision)
            {
                ack.directive = accepted.directive;
            } else {
                return (DomainUpdateResult::task(Task::none()), None);
            }
        }
        let mode = response.mode.clone();
        let session = response.session.clone();
        ack.apply(state, &mode, session.as_ref())
    }
}
