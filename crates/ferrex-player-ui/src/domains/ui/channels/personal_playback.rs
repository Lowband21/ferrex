//! Foundation queue and receipt projection above the retained playback bridge.
use super::{authoring::personal, playback_bridge::personal as bridge, *};
use crate::common::messages::CrossDomainEvent;
use ferrex_player_api::channels::{
    PersonalChannelApi, PersonalChannelError, PersonalDelivery, PersonalResult,
};
use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone)]
pub struct Context {
    pub(super) mode: NegotiatedChannelModeResponse,
    pub(super) definition: PersonalChannelDefinitionV2,
    pub(super) device_id: Uuid,
}
#[derive(Debug, Clone)]
pub enum Message {
    Engine(PersonalChannelCommand),
    Context(Uuid, PersonalResult<Context>),
    Completed(bridge::Completion),
    MetadataReady(
        bridge::Completion,
        Result<
            ferrex_player_api::media_references::ReferenceHydrationResponse,
            String,
        >,
    ),
    Retry,
    RecoverControl {
        skip: bool,
    },
    ReturnToChannel,
}
#[derive(Debug, Clone)]
struct Queued {
    capture: bridge::Capture,
    target: Uuid,
    checkpoint: bool,
    ticket: Option<PersonalChannelPlaybackTicket>,
    intent: Option<personal::PlaybackIntent>,
    receiver: bool,
}
#[derive(Debug, Clone)]
enum Transition {
    Personal {
        authority: personal::model::Authority,
        id: Uuid,
        intent: personal::PlaybackIntent,
        receiver: bool,
    },
    Finite(ChannelCommand, Option<Uuid>),
    Ordinary(
        crate::domains::ui::playback_ui::PlaybackMessage,
        crate::domains::ui::playback_ui::Starter,
        crate::domains::ui::playback_ui::Point,
    ),
    Party(Uuid),
}
#[derive(Debug, Clone)]
struct ContinuationFence {
    scope: authoring::Scope,
    attempt: u64,
    focus_generation: u64,
}
impl ContinuationFence {
    fn capture(state: &State) -> Self {
        Self {
            scope: authoring::Scope::capture(state),
            attempt: state.domains.player.state.playback_attempt,
            focus_generation: state.focus.input_generation(),
        }
    }
    fn matches(&self, state: &State) -> bool {
        self.scope == authoring::Scope::capture(state)
            && self.attempt == state.domains.player.state.playback_attempt
            && self.focus_generation == state.focus.input_generation()
    }
}
#[derive(Debug, Default)]
pub(crate) struct Controller {
    api: Option<PersonalChannelApi>,
    queue: VecDeque<Queued>,
    preparing: Option<Queued>,
    pending: Option<bridge::Pending>,
    pending_target: Option<Uuid>,
    recovery_after_settlement: Option<bool>,
    acknowledged_checkpoint: Option<PersonalChannelPlaybackObservation>,
    failed_control: Option<bridge::Capture>,
    /// Same initial candidate follows preparing/Pending/transition and Retry.
    home_playback: Option<(
        Option<Uuid>,
        super::super::playback_ui::origin::HomeChannelCaller,
        super::super::playback_ui::origin::PlaybackOrigin,
    )>,
    mode: ChannelMode,
    device_id: Uuid,
    context_valid: bool,
    sessions: HashMap<Uuid, PersonalChannelSessionV2>,
    forecast_deadlines: HashMap<Uuid, std::time::Instant>,
    definitions: HashMap<Uuid, PersonalChannelDefinitionV2>,
    sending: bool,
    transition: Option<Transition>,
    finite_exit_id: Option<Uuid>,
    finite_exit_ack: Option<(Uuid, u64)>,
    finite_exit_expected_mode: Option<u64>,
    continuation_fence: Option<ContinuationFence>,
    pub error: Option<PersonalChannelError>,
    connected: Option<crate::companion_receiver_root::normal::Boundary>,
    connected_eof: Option<crate::companion_receiver_root::normal::DeferredEof>,
    connected_response: Option<PersonalChannelCommandResponse>,
    connected_factual_prepared: Option<(
        PersonalChannelApi,
        ferrex_player_api::channels::PreparedPersonal<
            NegotiatedChannelCommandResponse,
        >,
    )>,
}
impl Controller {
    fn retire_home(&mut self, id: Uuid) {
        if self
            .home_playback
            .as_ref()
            .is_some_and(|(operation, _, _)| *operation == Some(id))
        {
            self.home_playback = None;
        }
    }
    pub fn new(api: PersonalChannelApi) -> Self {
        Self {
            api: Some(api),
            ..Default::default()
        }
    }
    pub(super) fn waiting_finite_exit(&self) -> bool {
        self.finite_exit_id.is_some()
    }
    pub(super) fn retain_queue(
        &mut self,
        definition: PersonalChannelDefinitionV2,
        session: PersonalChannelSessionV2,
    ) {
        if self
            .sessions
            .get(&session.channel_id)
            .is_none_or(|old| old.revision <= session.revision)
        {
            self.retain_session(session);
        }
        if self
            .definitions
            .get(&definition.id)
            .is_none_or(|old| old.revision <= definition.revision)
        {
            self.definitions.insert(definition.id, definition);
        }
    }
    fn retain_session(&mut self, session: PersonalChannelSessionV2) {
        let id = session.channel_id;
        let future = &session.future;
        let previous = self.sessions.get(&id);
        // Replaying a receipt is not a new evaluation of the upcoming order.
        if !self.forecast_deadlines.contains_key(&id)
            || previous.is_none_or(|old| {
                old.future.evaluated_at != future.evaluated_at
                    || old.future.forecast_revision != future.forecast_revision
            })
        {
            self.forecast_deadlines.insert(
                id,
                personal::forecast_deadline(future.refresh_after_ms),
            );
        }
        self.sessions.insert(id, session);
    }
    fn replace_sessions(&mut self, documents: Vec<ChannelSessionDocument>) {
        let mut returned = std::collections::HashSet::new();
        for document in documents {
            if let ChannelSessionDocument::Personal(session) = document {
                returned.insert(session.channel_id);
                self.retain_session(session);
            }
        }
        self.sessions.retain(|id, _| returned.contains(id));
        self.forecast_deadlines
            .retain(|id, _| returned.contains(id));
    }
    /// Drop expired suggestions from presentation only. Keep the committed
    /// turn, replay successor, and exact session used by commands intact.
    pub(super) fn queue_session(
        &self,
        id: Uuid,
    ) -> Option<PersonalChannelSessionV2> {
        let mut session = self.session(id)?;
        if session.future.stale
            || self
                .forecast_deadlines
                .get(&id)
                .is_none_or(|until| std::time::Instant::now() >= *until)
            || session.future.definition_revision != session.definition_revision
            || self
                .definitions
                .get(&id)
                .is_some_and(|d| d.revision != session.definition_revision)
        {
            session.future.stale = true;
            session.future.turns.clear();
            session.future.has_more = false;
        }
        Some(session)
    }
    pub(super) fn session(&self, id: Uuid) -> Option<PersonalChannelSessionV2> {
        self.sessions.get(&id).cloned()
    }
    pub(super) fn definition(
        &self,
        id: Uuid,
    ) -> Option<PersonalChannelDefinitionV2> {
        self.definitions.get(&id).cloned()
    }
    pub(super) fn has_operation(&self, id: Uuid) -> bool {
        self.pending.as_ref().is_some_and(|p| p.command_id() == id)
            || self
                .preparing
                .as_ref()
                .is_some_and(|q| q.capture.command_id == id)
            || self.queue.iter().any(|q| q.capture.command_id == id)
    }
    pub(super) fn api(&self) -> Option<PersonalChannelApi> {
        self.api.clone()
    }
    pub(super) fn retry_available(&self) -> bool {
        self.pending.is_some()
            || self.preparing.is_some()
            || self.finite_exit_id.is_some()
            || self.failed_control.is_some()
    }
    pub(crate) fn recovery_message(&self) -> &'static str {
        match self.error.as_ref().map(|err| &err.delivery) {
            Some(
                PersonalDelivery::ReadOnly | PersonalDelivery::NotDispatched,
            ) => "Couldn’t prepare this channel action.",
            Some(PersonalDelivery::Rejected) => {
                "The server declined this channel action."
            }
            _ => "Waiting for confirmation of the channel action.",
        }
    }
    pub(super) fn recovery_needs_retry(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.checkpoint_observation().is_none())
    }
    /// The player queues an explicit control behind a matching progress
    /// sample. Keep the control visible during that round trip, without
    /// letting it pass another action or a receipt that needs recovery.
    pub(super) fn lineup_available(
        &self,
        active: &PersonalChannelPlaybackTicket,
    ) -> bool {
        if !self.sending {
            return self.pending.is_none() && self.preparing.is_none();
        }
        let progress = |entry: &Queued| {
            entry.checkpoint
                && !entry.receiver
                && entry.ticket.as_ref() == Some(active)
        };
        self.connected.is_none()
            && self.transition.is_none()
            && self.error.is_none()
            && self.queue.iter().all(progress)
            && match (&self.preparing, &self.pending) {
                (Some(entry), None) => progress(entry),
                (None, Some(pending)) => pending
                    .checkpoint_observation()
                    .is_some_and(|sample| &sample.ticket == active),
                _ => false,
            }
    }

    pub(super) fn is_sending(&self) -> bool {
        self.sending
    }
    pub(super) fn can_return(&self, state: &State) -> bool {
        home_action_available(state)
            && self
                .failed_control
                .as_ref()
                .is_some_and(|capture| capture.is_current(state))
    }
}
fn invalid() -> PersonalChannelError {
    PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
}

pub(super) fn authoritative_mode(channels: &ChannelsState) -> &ChannelMode {
    if channels.personal_playback.mode.revision > channels.mode.mode.revision {
        &channels.personal_playback.mode
    } else {
        &channels.mode.mode
    }
}

/// Server Playing can outlive this process. Only a retained local session can
/// hide the explicit Resume action; server state alone cannot reopen a decoder.
pub(super) fn has_local_playback(state: &State, channel: Uuid) -> bool {
    bridge::retained_ticket(state).is_some_and(|ticket| {
        ticket.ticket.channel_id == channel
            && !state.domains.player.state.channel_suspended
            && state
                .domains
                .player
                .state
                .playback_snapshot()
                .is_some_and(|snapshot| snapshot.has_active_session())
    })
}
/// Admission for a new explicit Home intent. Recovery keeps its existing
/// queue, captures, Pending and Runtime; Home never retries them implicitly.
pub(crate) fn home_action_available(state: &State) -> bool {
    let channels = &state.domains.ui.state.channels;
    let c = &channels.personal_playback;
    channels.home_playback.is_none()
        && c.home_playback.is_none()
        && channels.commands.pending.is_none()
        && channels.queued_commands.is_empty()
        && channels.personal.playback_pending.is_none()
        && channels
            .personal_runtime
            .as_ref()
            .is_none_or(|r| r.commands.pending.is_none())
        && c.connected.is_none()
        && channels.connected_finite.is_none()
        && c.queue.is_empty()
        && c.preparing.is_none()
        && c.pending.is_none()
        && !c.sending
        && c.transition.is_none()
        && c.finite_exit_id.is_none()
        && c.finite_exit_ack.is_none()
}

/// Home's captured read supplies current mode/session and the registered
/// device. Existing control still obtains fresh context before preparing its
/// command, including after an ordinary or finite exit has acknowledged.
pub(super) fn local_home(
    state: &mut State,
    mode: NegotiatedChannelModeResponse,
    session: PersonalChannelSessionV2,
    device: Uuid,
    caller: super::super::playback_ui::origin::HomeChannelCaller,
    idle: bool,
) -> Task<DomainMessage> {
    if !home_action_available(state)
        || device.is_nil()
        || session.channel_id.is_nil()
        || mode.mode.revision
            < state.domains.ui.state.channels.mode.mode.revision
    {
        return Task::none();
    }
    if crate::remote::party::invitation(state) {
        let id = session.channel_id;
        let title = state
            .domains
            .ui
            .state
            .channels
            .personal
            .boards
            .get(&id)
            .map_or_else(|| "Selected channel".to_owned(), |b| b.title.clone());
        return crate::remote::party::offer_channel(
            state,
            id,
            session.definition_revision,
            title,
        );
    }
    let key = super::super::home_rows::ChannelKey {
        channel_id: session.channel_id,
        kind: super::super::home_rows::ChannelKind::Personal,
    };
    let Some(origin) = caller.for_admission(state, key) else {
        return Task::none();
    };
    super::super::home_rows::runtime::channels::local_submission(state);
    state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .home_playback = Some((None, caller, origin));
    let message = if idle {
        personal::Message::PlayIfIdle(
            session.channel_id,
            session.current_turn.is_some(),
        )
    } else if session.current_turn.is_some() {
        personal::Message::Resume(session.channel_id)
    } else {
        personal::Message::Play(session.channel_id)
    };
    let channels = &mut state.domains.ui.state.channels;
    channels.mode = ChannelModeResponse {
        mode: mode.mode,
        sessions: mode
            .sessions
            .into_iter()
            .filter_map(|s| match s {
                ChannelSessionDocument::Finite(s) => Some(s),
                _ => None,
            })
            .collect(),
    };
    channels.device_id = device;
    channels.personal_playback.context_valid = false;
    let task = super::personal_root::update_local(state, message);
    let c = &mut state.domains.ui.state.channels.personal_playback;
    // A model refusal never reached the original control operation.
    if c.home_playback
        .as_ref()
        .is_some_and(|(operation, _, _)| operation.is_none())
    {
        c.home_playback = None;
    }
    task
}
fn target(intent: personal::PlaybackIntent) -> Uuid {
    match intent {
        personal::PlaybackIntent::Play(id)
        | personal::PlaybackIntent::Resume(id)
        | personal::PlaybackIntent::PlayIfIdle(id, _)
        | personal::PlaybackIntent::NextTurn(id)
        | personal::PlaybackIntent::Exit(id)
        | personal::PlaybackIntent::Retry(id)
        | personal::PlaybackIntent::TakeOver(id) => id,
    }
}
fn result(
    state: &mut State,
    id: Uuid,
    value: PersonalResult<personal::model::Board>,
) -> Task<DomainMessage> {
    let Some(authority) =
        state.domains.ui.state.channels.personal.authority.clone()
    else {
        return Task::none();
    };
    super::personal_root::update(
        state,
        personal::Message::PlaybackCompleted {
            authority,
            intent_id: id,
            result: value,
        },
    )
}
pub(crate) fn control(
    state: &mut State,
    authority: personal::model::Authority,
    id: Uuid,
    intent: personal::PlaybackIntent,
) -> Task<DomainMessage> {
    control_with_origin(state, authority, id, intent, false)
}
pub(crate) fn control_with_origin(
    state: &mut State,
    authority: personal::model::Authority,
    id: Uuid,
    intent: personal::PlaybackIntent,
    receiver: bool,
) -> Task<DomainMessage> {
    if state.domains.ui.state.channels.personal.authority.as_ref()
        != Some(&authority)
        || receiver
            && !super::remote_playback::receiver_allowed(
                &state.domains.ui.state.channels,
                id,
            )
        || super::remote_playback::cancelled(state, id)
    {
        return Task::none();
    }
    let local = if !receiver
        && matches!(
            intent,
            personal::PlaybackIntent::Play(_)
                | personal::PlaybackIntent::Resume(_)
                | personal::PlaybackIntent::PlayIfIdle(_, _)
                | personal::PlaybackIntent::TakeOver(_)
        ) {
        super::remote_playback::independent_input(state);
        crate::remote::local_start(state)
    } else {
        Task::none()
    };
    Task::batch([local, control_inner(state, authority, id, intent, receiver)])
}
fn control_inner(
    state: &mut State,
    authority: personal::model::Authority,
    id: Uuid,
    intent: personal::PlaybackIntent,
    receiver: bool,
) -> Task<DomainMessage> {
    if state.domains.ui.state.channels.personal.authority.as_ref()
        != Some(&authority)
    {
        return Task::none();
    }
    if super::remote_playback::cancelled(state, id) {
        return Task::none();
    }
    let home = state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .home_playback
        .as_ref()
        .is_some_and(|(operation, caller, _)| {
            matches!(
                intent,
                personal::PlaybackIntent::Play(_)
                    | personal::PlaybackIntent::Resume(_)
                    | personal::PlaybackIntent::PlayIfIdle(_, _)
            ) && caller.key().channel_id == target(intent)
                && operation.is_none_or(|operation| operation == id)
        });
    if home {
        match super::super::playback_ui::ordinary::before_personal_admitted(state,authority.clone(),id,intent){
            super::super::playback_ui::ordinary::TransitionAdmission::Refused(work)=>{
                let c=&mut state.domains.ui.state.channels.personal_playback;
                let fresh=c.home_playback.as_ref().is_some_and(|(operation,_,_)|operation.is_none());
                if fresh{c.home_playback=None;return Task::batch([work.unwrap_or_else(Task::none),result(state,id,Err(invalid()))]);}
                return work.unwrap_or_else(Task::none);
            }
            super::super::playback_ui::ordinary::TransitionAdmission::Deferred(work)=>{install_home_operation(state,id);return work;}
            super::super::playback_ui::ordinary::TransitionAdmission::Continue=>{}
        }
    } else if let Some(task) =
        super::super::playback_ui::ordinary::before_personal_with_origin(
            state,
            authority.clone(),
            id,
            intent,
            receiver,
        )
    {
        return task;
    }
    if state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .finite_exit_id
        .is_some()
    {
        return update(state, Message::Retry);
    }
    if bridge::retained_ticket(state).is_none()
        && matches!(
            intent,
            personal::PlaybackIntent::Play(_)
                | personal::PlaybackIntent::Resume(_)
                | personal::PlaybackIntent::PlayIfIdle(_, _)
        )
        && state
            .domains
            .ui
            .state
            .channels
            .mode
            .mode
            .active_channel_id
            .is_some()
        && matches!(
            state.domains.player.state.playback_context,
            ferrex_player_playback::channel_mode::PlaybackContext::Channel(_)
        )
    {
        return exit_finite(state, authority, id, intent, receiver);
    }
    if state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .pending
        .as_ref()
        .is_some_and(|p| p.command_id() == id)
    {
        return update(state, Message::Retry);
    }
    if state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .preparing
        .as_ref()
        .is_some_and(|q| q.capture.command_id == id)
    {
        return update(state, Message::Retry);
    }
    if !home {
        super::super::playback_ui::origin::capture(state);
    }
    let ticket = bridge::retained_ticket(state).cloned();
    let capture = match bridge::Capture::intent(state, id, intent) {
        Ok(capture) => capture,
        Err(error) => {
            let c = &mut state.domains.ui.state.channels.personal_playback;
            c.retire_home(id);
            if home
                && c.home_playback
                    .as_ref()
                    .is_some_and(|(operation, _, _)| operation.is_none())
            {
                c.home_playback = None;
            }
            return result(state, id, Err(error));
        }
    };
    if home {
        install_home_operation(state, id);
    }
    // Old finite command responses cannot deliver behind a personal transition.
    let channels = &mut state.domains.ui.state.channels;
    channels.commands = Default::default();
    channels.queued_commands.clear();
    channels.terminal_binding = None;
    channels.ordinary_selected = true;
    enqueue(
        state,
        Queued {
            capture,
            target: target(intent),
            checkpoint: false,
            ticket,
            intent: Some(intent),
            receiver,
        },
    )
}

fn exit_finite(
    state: &mut State,
    authority: personal::model::Authority,
    id: Uuid,
    intent: personal::PlaybackIntent,
    receiver: bool,
) -> Task<DomainMessage> {
    state.domains.ui.state.channels.personal_playback.transition =
        Some(Transition::Personal {
            authority,
            id,
            intent,
            receiver,
        });
    install_home_operation(state, id);
    super::super::playback_ui::origin::capture(state);
    state.domains.ui.state.channels.ordinary_selected = false;
    let observation = super::playback_bridge::outgoing_observation(state);
    super::playback_bridge::pause_engine(state);
    state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .continuation_fence = Some(ContinuationFence::capture(state));
    super::send_command(state, ChannelCommand::Exit { observation })
}

pub(super) fn before_finite_retire(state: &mut State) -> Task<DomainMessage> {
    let c = &state.domains.ui.state.channels.personal_playback;
    if matches!(c.transition, Some(Transition::Personal { .. }))
        && c.continuation_fence
            .as_ref()
            .is_some_and(|f| !f.matches(state))
    {
        let Some(Transition::Personal { id, .. }) = state
            .domains
            .ui
            .state
            .channels
            .personal_playback
            .transition
            .take()
        else {
            return Task::none();
        };
        state
            .domains
            .ui
            .state
            .channels
            .personal_playback
            .retire_home(id);
        return result(state, id, Err(invalid()));
    }
    Task::none()
}

pub(super) fn finite_submitted(
    state: &mut ChannelsState,
    command_id: Uuid,
    exit: bool,
) {
    if exit
        && matches!(
            state.personal_playback.transition,
            Some(Transition::Personal { .. })
        )
        && state.personal_playback.finite_exit_id.is_none()
    {
        state.personal_playback.finite_exit_id = Some(command_id);
        state.personal_playback.finite_exit_expected_mode = state
            .commands
            .pending
            .as_ref()
            .map(|request| request.expected_mode_revision);
    }
}

pub(super) fn finite_acknowledged(state: &mut State) -> Task<DomainMessage> {
    let channels = &mut state.domains.ui.state.channels;
    let Some(id) = channels.personal_playback.finite_exit_id else {
        return Task::none();
    };
    if channels.commands.pending.is_some()
        || channels.mode.mode.active_channel_id.is_some()
        || channels.personal_playback.finite_exit_ack
            != Some((id, channels.mode.mode.revision))
    {
        return Task::none();
    }
    channels.personal_playback.finite_exit_id = None;
    channels.personal_playback.finite_exit_ack = None;
    channels.personal_playback.context_valid = false;
    let Some(Transition::Personal {
        authority,
        id,
        intent,
        receiver,
    }) = channels.personal_playback.transition.take()
    else {
        return Task::none();
    };
    control_with_origin(state, authority, id, intent, receiver)
}

pub(super) fn finite_received(
    channels: &mut ChannelsState,
    id: Uuid,
    response: &ChannelCommandResponse,
) {
    if channels.personal_playback.finite_exit_id == Some(id)
        && channels
            .personal_playback
            .finite_exit_expected_mode
            .is_some_and(|revision| response.mode.revision > revision)
        && response.mode.active_channel_id.is_none()
        && response.directive.is_none()
    {
        channels.personal_playback.finite_exit_ack =
            Some((id, response.mode.revision));
    }
}

/// The mode covers both kinds. The finite projection drops personal sessions
/// and a pause or a restart can also leave us without a renderer ticket. Use
/// that projection only for the current device. Exit reads the full mode and
/// verifies the session and its revision before replacing the selection.
pub(super) fn selected_for_switch(state: &State) -> Option<Uuid> {
    if let Some(ticket) = bridge::retained_ticket(state) {
        return Some(ticket.ticket.channel_id);
    }
    let channels = &state.domains.ui.state.channels;
    let personal = &channels.personal_playback;
    let mode = authoritative_mode(channels);
    let id = mode.active_channel_id?;
    let device = if personal.mode.revision > channels.mode.mode.revision {
        personal.device_id
    } else {
        channels.device_id
    };
    let selected = if mode == &channels.mode.mode {
        !channels.mode.sessions.iter().any(|s| s.channel_id == id)
    } else {
        personal.sessions.contains_key(&id)
    };
    (personal.api.is_some()
        && selected
        && !device.is_nil()
        && mode.device_id == Some(device))
    .then_some(id)
}

pub(super) fn start_finite(
    state: &mut State,
    command: ChannelCommand,
) -> Task<DomainMessage> {
    start_finite_with_id(state, command, None)
}
pub(super) fn start_finite_with_id(
    state: &mut State,
    command: ChannelCommand,
    command_id: Option<Uuid>,
) -> Task<DomainMessage> {
    if command_id.is_some_and(|id| super::remote_playback::cancelled(state, id))
    {
        return Task::none();
    }
    let Some(outgoing) = selected_for_switch(state) else {
        super::retire_home_transition(state, &command);
        return Task::none();
    };
    let Some(authority) =
        state.domains.ui.state.channels.personal.authority.clone()
    else {
        super::retire_home_transition(state, &command);
        return Task::none();
    };
    if state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .transition
        .is_some()
    {
        return update(state, Message::Retry);
    }
    if bridge::retained_ticket(state).is_none() {
        state
            .domains
            .ui
            .state
            .channels
            .personal_playback
            .context_valid = false;
    }
    state.domains.ui.state.channels.personal_playback.transition =
        Some(Transition::Finite(command.clone(), command_id));
    super::install_home_transition(state, &command);
    let task = control(
        state,
        authority,
        Uuid::new_v4(),
        personal::PlaybackIntent::Exit(outgoing),
    );
    state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .continuation_fence = Some(ContinuationFence::capture(state));
    task
}
fn enqueue(state: &mut State, queued: Queued) -> Task<DomainMessage> {
    let controller = &mut state.domains.ui.state.channels.personal_playback;
    if queued.checkpoint
        && controller
            .queue
            .back()
            .is_some_and(|q| q.checkpoint && q.ticket == queued.ticket)
    {
        controller.queue.pop_back();
    }
    if controller.queue.len() >= 32 {
        controller.retire_home(queued.capture.command_id);
        return result(state, queued.capture.command_id, Err(invalid()));
    }
    controller.queue.push_back(queued);
    drain(state)
}
pub(crate) fn start_ordinary(
    state: &mut State,
    message: crate::domains::ui::playback_ui::PlaybackMessage,
    starter: crate::domains::ui::playback_ui::Starter,
    point: crate::domains::ui::playback_ui::Point,
) -> Task<DomainMessage> {
    continue_after_exit(state, Transition::Ordinary(message, starter, point))
}

pub(crate) fn exit_for_party(
    state: &mut State,
    token: Uuid,
) -> Option<Task<DomainMessage>> {
    bridge::retained_ticket(state)?;
    Some(continue_after_exit(state, Transition::Party(token)))
}

fn continue_after_exit(
    state: &mut State,
    transition: Transition,
) -> Task<DomainMessage> {
    let Some(ticket) = bridge::retained_ticket(state).cloned() else {
        return Task::none();
    };
    let Some(authority) =
        state.domains.ui.state.channels.personal.authority.clone()
    else {
        return Task::none();
    };
    if state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .transition
        .is_some()
    {
        return update(state, Message::Retry);
    }
    state.domains.ui.state.channels.personal_playback.transition =
        Some(transition);
    let task = control(
        state,
        authority,
        Uuid::new_v4(),
        personal::PlaybackIntent::Exit(ticket.ticket.channel_id),
    );
    state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .continuation_fence = Some(ContinuationFence::capture(state));
    task
}
fn drain(state: &mut State) -> Task<DomainMessage> {
    let channels = &mut state.domains.ui.state.channels;
    let c = &mut channels.personal_playback;
    if c.pending.is_some() || c.preparing.is_some() {
        return Task::none();
    }
    let Some(queued) = c.queue.pop_front() else {
        return Task::none();
    };
    let id = queued.capture.command_id;
    if queued.receiver
        && !super::remote_playback::receiver_allowed(
            &state.domains.ui.state.channels,
            id,
        )
        || super::remote_playback::cancelled(state, id)
        || !queued.capture.is_current(state)
    {
        log::info!("Channel control {id}: discard stale queued capture");
        state
            .domains
            .ui
            .state
            .channels
            .personal_playback
            .retire_home(id);
        let done = if queued.capture.is_user_intent() {
            result(state, id, Err(invalid()))
        } else {
            Task::none()
        };
        return Task::batch([done, drain(state)]);
    }
    let c = &mut state.domains.ui.state.channels.personal_playback;
    c.preparing = Some(queued);
    c.sending = true;
    log::info!("Channel control {id}: preparing context");
    context_task(state)
}
fn context_task(state: &State) -> Task<DomainMessage> {
    let channels = &state.domains.ui.state.channels;
    let c = &channels.personal_playback;
    let (Some(api), Some(queued)) = (c.api.clone(), &c.preparing) else {
        return Task::none();
    };
    let id = queued.capture.command_id;
    let target = queued.target;
    if c.context_valid
        && !c.device_id.is_nil()
        && let Some(definition) = c.definitions.get(&target).filter(|d| {
            state
                .domains
                .ui
                .state
                .channels
                .personal
                .boards
                .get(&target)
                .is_none_or(|b| b.definition_revision <= d.revision)
        })
    {
        return Task::done(DomainMessage::Ui(
            ChannelsMessage::Scoped(
                channels.epoch,
                Box::new(ChannelsMessage::PersonalPlayback(Message::Context(
                    id,
                    Ok(Context {
                        mode: NegotiatedChannelModeResponse {
                            mode: c.mode.clone(),
                            sessions: c
                                .sessions
                                .values()
                                .cloned()
                                .map(ChannelSessionDocument::Personal)
                                .collect(),
                        },
                        definition: definition.clone(),
                        device_id: c.device_id,
                    }),
                ))),
            )
            .into(),
        ));
    }
    let auth = state.domains.auth.state.auth_service.clone();
    super::task(
        channels.epoch,
        async move {
            let (mode, definition) =
                futures::try_join!(api.mode(), api.definition(target))?;
            let ChannelDocument::Personal(definition) = definition else {
                return Err(invalid());
            };
            if definition.id != target {
                return Err(invalid());
            }
            let device_id =
                auth.current_device_id().await.map_err(|_| invalid())?;
            if device_id.is_nil() {
                return Err(invalid());
            }
            api.check_current()?;
            Ok(Context {
                mode,
                definition,
                device_id,
            })
        },
        move |context| {
            ChannelsMessage::PersonalPlayback(Message::Context(id, context))
        },
    )
}
/// One failed title need not defer every other programme in the turn.
/// Replay already uses NextItem. An unresolved command must settle first.
pub(super) fn can_skip_failed_title(
    state: &State,
    session: &PersonalChannelSessionV2,
) -> bool {
    let channels = &state.domains.ui.state.channels;
    let c = &channels.personal_playback;
    channels.personal.item_navigation
        && c.error.is_some()
        && !c.sending
        && c.pending.is_none()
        && c.preparing.is_none()
        && c.connected.is_none()
        && c.transition.is_none()
        && c.queue.is_empty()
        && channels
            .personal_runtime
            .as_ref()
            .is_some_and(|rt| rt.commands.pending.is_none())
        && session.status == PersonalSessionStatus::NeedsAttention
        && session.ticket.as_ref().is_some_and(|active| {
            bridge::retained_ticket(state) == Some(active)
                && active.ticket.lease_epoch.is_none()
                && state.domains.player.state.current_media_id
                    == Some(active.ticket.media_id)
                && active.ticket.server_generation
                    == authoritative_mode(channels).generation
        })
}

/// The recovery view has just matched the request, player attempt and session.
/// Do not manufacture progress for a file that failed to play.
pub(super) fn skip_failed_title(state: &mut State) -> Task<DomainMessage> {
    let Some(ticket) = bridge::retained_ticket(state).cloned() else {
        return Task::none();
    };
    let c = &mut state.domains.ui.state.channels.personal_playback;
    c.failed_control = None;
    c.context_valid = false;
    update(
        state,
        Message::Engine(PersonalChannelCommand::NextItem {
            ticket,
            observation: None,
        }),
    )
}

pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> Task<DomainMessage> {
    match message {
        Message::Engine(command) => {
            if matches!(
                command,
                PersonalChannelCommand::Pause { .. }
                    | PersonalChannelCommand::Exit { .. }
                    | PersonalChannelCommand::SkipTurn { .. }
                    | PersonalChannelCommand::NextItem { .. }
                    | PersonalChannelCommand::PreviousItem { .. }
                    | PersonalChannelCommand::Resume { .. }
            ) {
                super::remote_playback::independent_input(state);
            }
            let Some(ticket) = bridge::retained_ticket(state).cloned() else {
                return Task::none();
            };
            if matches!(command, PersonalChannelCommand::Exit { .. }) {
                let c = &state.domains.ui.state.channels.personal_playback;
                if c.pending.as_ref().is_some_and(|p| p.is_exit_for(&ticket))
                    || c.preparing
                        .as_ref()
                        .is_some_and(|q| q.capture.is_exit_for(&ticket))
                    || c.queue.iter().any(|q| q.capture.is_exit_for(&ticket))
                {
                    // Back is also recovery of this exact captured Exit. Do not
                    // create a second request or replace its confirmed sample.
                    return update(state, Message::Retry);
                }
            }
            let checkpoint =
                matches!(command, PersonalChannelCommand::Checkpoint { .. });
            let capture =
                match bridge::Capture::engine(state, Uuid::new_v4(), command) {
                    Ok(capture) => capture,
                    Err(error) => {
                        state
                            .domains
                            .ui
                            .state
                            .channels
                            .personal_playback
                            .error = Some(error);
                        return Task::none();
                    }
                };
            enqueue(
                state,
                Queued {
                    capture,
                    target: ticket.ticket.channel_id,
                    checkpoint,
                    ticket: Some(ticket),
                    intent: None,
                    receiver: false,
                },
            )
        }
        Message::Context(id, context) => {
            let current_capture = state
                .domains
                .ui
                .state
                .channels
                .personal_playback
                .preparing
                .as_ref()
                .is_some_and(|q| {
                    q.capture.command_id == id
                        && q.capture.is_current(state)
                        && (!q.receiver
                            || super::remote_playback::receiver_allowed(
                                &state.domains.ui.state.channels,
                                id,
                            ))
                        && !super::remote_playback::cancelled(state, id)
                });
            let channels = &mut state.domains.ui.state.channels;
            let c = &mut channels.personal_playback;
            if c.preparing
                .as_ref()
                .is_none_or(|q| q.capture.command_id != id)
            {
                return Task::none();
            }
            let queued = c.preparing.take().unwrap();
            c.sending = false;
            if !current_capture {
                log::info!("Channel control {id}: discard stale context");
                c.retire_home(id);
                let done = result(state, id, Err(invalid()));
                return Task::batch([done, drain(state)]);
            }
            let context = match context {
                Ok(context) => context,
                Err(error) => {
                    log::warn!(
                        "Channel control {id}: context failed, delivery={:?}",
                        error.delivery
                    );
                    c.error = Some(error.clone());
                    let user_intent = queued.capture.is_user_intent();
                    // Context reads precede preparation of this mutation. A
                    // ReadOnly failure is still positive non-dispatch of Exit.
                    let not_dispatched = matches!(
                        error.delivery,
                        PersonalDelivery::NotDispatched
                            | PersonalDelivery::ReadOnly
                    );
                    if not_dispatched {
                        if !queued.checkpoint {
                            c.failed_control = Some(queued.capture);
                        }
                        c.retire_home(id);
                    } else if !queued.checkpoint {
                        c.preparing = Some(queued);
                    }
                    c.context_valid = false;
                    if not_dispatched {
                        super::remote_playback::failed(
                            channels, id, &error, false,
                        );
                    }
                    let done = if user_intent {
                        result(state, id, Err(error))
                    } else {
                        Task::none()
                    };
                    return Task::batch([done, drain(state)]);
                }
            };
            let finite_active = context.mode.mode.active_channel_id.is_some_and(|id| context.mode.sessions.iter().any(|s| matches!(s, ChannelSessionDocument::Finite(s) if s.channel_id == id)));
            if matches!(
                queued.intent,
                Some(personal::PlaybackIntent::TakeOver(_))
            ) && context.mode.mode != c.mode
            {
                c.retire_home(id);
                return result(state, id, Err(invalid()));
            }
            // A cold start on a different device must never issue an Exit
            // against the old selection. Its one claim checks the target revision.
            let another_screen =
                super::tuning::foreign(&context.mode.mode, context.device_id);
            let target_only = matches!(
                queued.intent,
                Some(personal::PlaybackIntent::TakeOver(_))
            ) || (another_screen
                && matches!(
                    queued.intent,
                    Some(
                        personal::PlaybackIntent::PlayIfIdle(_, _)
                            | personal::PlaybackIntent::Play(_)
                            | personal::PlaybackIntent::Resume(_)
                    )
                ));
            if finite_active && queued.capture.is_user_intent() && !target_only
            {
                let Some(
                    intent @ (personal::PlaybackIntent::Play(_)
                    | personal::PlaybackIntent::Resume(_)
                    | personal::PlaybackIntent::PlayIfIdle(_, _)),
                ) = queued.intent
                else {
                    c.retire_home(id);
                    return result(state, id, Err(invalid()));
                };
                let channels = &mut state.domains.ui.state.channels;
                channels.mode = ChannelModeResponse {
                    mode: context.mode.mode,
                    sessions: context
                        .mode
                        .sessions
                        .into_iter()
                        .filter_map(|s| match s {
                            ChannelSessionDocument::Finite(s) => Some(s),
                            _ => None,
                        })
                        .collect(),
                };
                channels.device_id = context.device_id;
                let Some(authority) = channels.personal.authority.clone()
                else {
                    channels.personal_playback.retire_home(id);
                    return Task::none();
                };
                return exit_finite(
                    state,
                    authority,
                    id,
                    intent,
                    queued.receiver,
                );
            }
            if context.mode.mode.revision < c.mode.revision {
                c.retire_home(id);
                return result(state, id, Err(invalid()));
            }
            c.mode = context.mode.mode;
            c.device_id = context.device_id;
            c.context_valid = true;
            c.replace_sessions(context.mode.sessions);
            let session_revision = if target_only {
                c.sessions.get(&queued.target).map(|s| s.revision)
            } else {
                c.mode
                    .active_channel_id
                    .and_then(|id| c.sessions.get(&id))
                    .or_else(|| c.sessions.get(&queued.target))
                    .map(|s| s.revision)
            };
            let active_ticket = c
                .mode
                .active_channel_id
                .and_then(|id| c.sessions.get(&id))
                .and_then(|s| s.ticket.clone());
            let definition_revision = Some(context.definition.revision);
            c.definitions.insert(queued.target, context.definition);
            let Some(runtime) = &mut channels.personal_runtime else {
                c.retire_home(id);
                return result(state, id, Err(invalid()));
            };
            let capture = queued.capture.omit_acknowledged_checkpoint(
                c.acknowledged_checkpoint.as_ref(),
            );
            let failed_control = capture.clone();
            let pending = match capture.prepare(
                runtime,
                bridge::Context {
                    active_personal: c
                        .mode
                        .active_channel_id
                        .filter(|id| c.sessions.contains_key(id)),
                    device_id: context.device_id,
                    mode: c.mode.clone(),
                    session_revision,
                    definition_revision,
                    item_replay: channels.personal.item_navigation
                        && c.sessions.get(&queued.target).is_some_and(|s| {
                            s.ticket.is_some() && s.replaying_item()
                        }),
                    active_ticket,
                },
            ) {
                Ok(pending) => pending,
                Err(error) => {
                    log::warn!(
                        "Channel control {id}: preparation failed, delivery={:?}",
                        error.delivery
                    );
                    c.error = Some(error.clone());
                    c.failed_control = Some(failed_control);
                    c.retire_home(id);
                    super::remote_playback::failed(channels, id, &error, false);
                    return result(state, id, Err(error));
                }
            };
            c.pending_target = Some(queued.target);
            c.pending = Some(pending);
            c.failed_control = None;
            update(state, Message::Retry)
        }
        Message::RecoverControl { skip } => {
            let Some(ticket) = bridge::retained_ticket(state).cloned() else {
                return Task::none();
            };
            let channels = &mut state.domains.ui.state.channels;
            let c = &mut channels.personal_playback;
            if c.sending || (skip && c.recovery_needs_retry()) {
                return Task::none();
            }
            if c.pending.is_some() {
                c.recovery_after_settlement = Some(skip);
                return update(state, Message::Retry);
            }
            c.pending_target = None;
            c.preparing = None;
            c.queue.clear();
            c.failed_control = None;
            c.error = None;
            c.context_valid = false;
            if let Some(runtime) = channels.personal_runtime.as_mut() {
                runtime.discard_pending();
            }
            let Some(authority) = channels.personal.authority.clone() else {
                return Task::none();
            };
            control(
                state,
                authority,
                Uuid::new_v4(),
                if skip {
                    personal::PlaybackIntent::NextTurn(ticket.ticket.channel_id)
                } else {
                    personal::PlaybackIntent::Exit(ticket.ticket.channel_id)
                },
            )
        }
        Message::Retry => {
            if let Some(b) = state
                .domains
                .ui
                .state
                .channels
                .personal_playback
                .connected
                .as_mut()
            {
                b.submit = true;
                return submit_connected(state);
            }
            if let Some(id) = state
                .domains
                .ui
                .state
                .channels
                .personal_playback
                .finite_exit_id
            {
                if state
                    .domains
                    .ui
                    .state
                    .channels
                    .commands
                    .pending
                    .as_ref()
                    .is_some_and(|r| r.command_id == id)
                {
                    return super::retry_command(state);
                }
                return Task::none();
            }
            let channels = &state.domains.ui.state.channels;
            if channels
                .personal_playback
                .failed_control
                .as_ref()
                .is_some_and(|capture| {
                    !super::remote_playback::original_retriable(
                        channels,
                        capture.command_id,
                    )
                })
            {
                return Task::none();
            }
            let channels = &mut state.domains.ui.state.channels;
            let c = &mut channels.personal_playback;
            if c.sending {
                return Task::none();
            }
            if c.preparing.is_some() {
                c.sending = true;
                return context_task(state);
            }
            if c.pending.is_none()
                && let Some(capture) = c.failed_control.take()
            {
                c.context_valid = false;
                let target = capture.channel_id();
                return enqueue(
                    state,
                    Queued {
                        capture,
                        target,
                        checkpoint: false,
                        ticket: None,
                        intent: None,
                        receiver: false,
                    },
                );
            }
            if c.pending.is_none() && c.error.is_some() {
                c.context_valid = false;
                let Some(authority) = channels.personal.authority.clone()
                else {
                    return Task::none();
                };
                let Some(ticket) = bridge::retained_ticket(state).cloned()
                else {
                    return drain(state);
                };
                // A fresh Resume can advance a saved near-end cursor. Keep
                // Retry bound to the interrupted delivery, including on the
                // following context read. Only a settled selection failure
                // with no ticket needs to ask the scheduler to resume.
                let id = ticket.ticket.channel_id;
                let resume = state
                    .domains
                    .ui
                    .state
                    .channels
                    .personal_playback
                    .sessions
                    .get(&id)
                    .is_some_and(|session| {
                        session.id == ticket.ticket.session_id
                            && session.status
                                == PersonalSessionStatus::NeedsAttention
                            && session.ticket.is_none()
                    });
                let intent = if resume {
                    personal::PlaybackIntent::Resume(id)
                } else {
                    personal::PlaybackIntent::Retry(id)
                };
                return control(state, authority, Uuid::new_v4(), intent);
            }
            let (Some(pending), Some(runtime)) =
                (&c.pending, &channels.personal_runtime)
            else {
                return drain(state);
            };
            c.sending = true;
            let operation = pending.command_id();
            let work = pending.submit(runtime);
            let epoch = channels.epoch;
            super::remote_playback::submitted(channels, operation);
            log::info!(
                "Channel control {}: submitting retained POST /api/v1/channel-mode/commands",
                operation
            );
            work.map(move |completion| {
                DomainMessage::Ui(
                    ChannelsMessage::Scoped(
                        epoch,
                        Box::new(ChannelsMessage::PersonalPlayback(
                            Message::Completed(completion),
                        )),
                    )
                    .into(),
                )
            })
        }
        Message::Completed(completion) => {
            if let Ok(response) = &completion.result {
                super::remote_playback::observe_personal(
                    &mut state.domains.ui.state.channels,
                    completion.command_id,
                    response,
                );
            }
            let media = completion
                .result
                .as_ref()
                .ok()
                .and_then(|r| r.directive.as_ref())
                .map(|t| t.ticket.media_id);
            if let Some(media) = media.filter(|id| {
                !super::remote_playback::cancelled(state, completion.command_id)
                    && !super::playback_metadata::cached(state, id)
            }) {
                if let Some(ticket) = completion
                    .result
                    .as_ref()
                    .ok()
                    .and_then(|r| r.directive.as_ref())
                {
                    super::remote_playback::metadata(
                        &mut state.domains.ui.state.channels,
                        ticket.ticket.directive_id,
                        true,
                    );
                }
                let epoch = state.domains.ui.state.channels.epoch;
                return super::playback_metadata::fetch(state, media).map(
                    move |result| {
                        DomainMessage::Ui(
                            ChannelsMessage::Scoped(
                                epoch,
                                Box::new(ChannelsMessage::PersonalPlayback(
                                    Message::MetadataReady(
                                        completion.clone(),
                                        result,
                                    ),
                                )),
                            )
                            .into(),
                        )
                    },
                );
            }
            complete(state, completion)
        }
        Message::MetadataReady(completion, response) => {
            if let Some(ticket) = completion
                .result
                .as_ref()
                .ok()
                .and_then(|r| r.directive.as_ref())
            {
                super::remote_playback::metadata(
                    &mut state.domains.ui.state.channels,
                    ticket.ticket.directive_id,
                    false,
                );
            }
            if state
                .domains
                .ui
                .state
                .channels
                .personal_playback
                .pending
                .as_ref()
                .is_none_or(|p| p.command_id() != completion.command_id)
            {
                return Task::none();
            }
            super::playback_metadata::install(state, response);
            complete(state, completion)
        }
        Message::ReturnToChannel => {
            if !state
                .domains
                .ui
                .state
                .channels
                .personal_playback
                .can_return(state)
            {
                return Task::none();
            }
            state
                .domains
                .ui
                .state
                .channels
                .personal_playback
                .failed_control = None;
            let stopped = crate::domains::player::update::update_player(
                state,
                crate::domains::player::messages::PlayerMessage::ResetAfterStop,
            );
            let mut tasks = vec![stopped.task];
            for event in stopped.events {
                tasks.push(
                    crate::common::messages::cross_domain::handle_event(
                        state, event,
                    ),
                );
            }
            if matches!(
                state.domains.ui.state.view,
                ViewState::Player
                    | ViewState::LoadingVideo { .. }
                    | ViewState::VideoError { .. }
            ) {
                let layer =
                    super::super::shell_ui::navigation::stopped_layer(state);
                tasks.push(super::super::shell_ui::navigation::playback_ended(
                    state, layer,
                ));
            }
            Task::batch(tasks)
        }
    }
}
fn complete(
    state: &mut State,
    completion: bridge::Completion,
) -> Task<DomainMessage> {
    let channels = &mut state.domains.ui.state.channels;
    let c = &mut channels.personal_playback;
    let Some(pending) = c
        .pending
        .clone()
        .filter(|p| p.command_id() == completion.command_id)
    else {
        if let Err(error) = &completion.result {
            super::remote_playback::failed(
                channels,
                completion.command_id,
                error,
                true,
            );
        }
        return super::remote_playback::cleanup(state);
    };
    c.sending = false;
    let Some(mut runtime) = channels.personal_runtime.take() else {
        return Task::none();
    };
    let acknowledged = match &completion.result {
        Ok(response) => pending.acknowledge(
            &mut runtime,
            state,
            response.clone(),
            state
                .domains
                .ui
                .state
                .channels
                .personal_playback
                .mode
                .revision,
        ),
        Err(error) => {
            pending.failed(&mut runtime, &completion);
            Err(error.clone())
        }
    };
    if let Err(error) = &acknowledged {
        runtime.failed(error);
    }
    let still_pending = runtime.commands.pending.is_some();
    state.domains.ui.state.channels.personal_runtime = Some(runtime);
    let c = &mut state.domains.ui.state.channels.personal_playback;
    if !still_pending
        && c.home_playback.as_ref().is_some_and(|(operation, _, _)| {
            *operation == Some(completion.command_id)
        })
    {
        c.home_playback = None;
    }
    match acknowledged {
        Err(error) => {
            log::warn!(
                "Channel control {}: completion failed, code={:?}, status={:?}, delivery={:?}, retained={still_pending}",
                completion.command_id,
                error.code,
                error.status,
                error.delivery
            );
            c.error = Some(error.clone());
            c.context_valid = false;
            if !still_pending {
                c.failed_control = Some(pending.capture());
                c.pending = None;
                c.pending_target = None;
            }
            let done = if pending.is_user_intent() {
                result(state, completion.command_id, Err(error.clone()))
            } else {
                Task::none()
            };
            super::remote_playback::failed(
                &mut state.domains.ui.state.channels,
                completion.command_id,
                &error,
                still_pending,
            );
            let ownership = if pending.capture().is_current(state) {
                super::remote_playback::displaced(state)
            } else {
                Task::none()
            };
            Task::batch([
                done,
                ownership,
                drain(state),
                super::remote_playback::cleanup(state),
            ])
        }
        Ok(None) => {
            log::warn!(
                "Channel control {}: response did not settle original request",
                completion.command_id
            );
            c.error = Some(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
            Task::none()
        }
        Ok(Some(ack)) => {
            c.pending = None;
            c.error = None;
            let target = c.pending_target.take();
            log::info!(
                "Channel control {}: acknowledged, applicable={}",
                completion.command_id,
                ack.response.receipt.directive_current
            );
            // Even a receipt which cannot affect this player settles the server revisions.
            if ack.response.mode.revision >= c.mode.revision {
                c.mode = ack.response.mode.clone();
                if let Some(session) = &ack.response.session {
                    c.retain_session(session.clone());
                }
                c.context_valid = true;
            }
            let latest_mode = c.mode.clone();
            if latest_mode.revision
                >= state.domains.ui.state.channels.mode.mode.revision
            {
                state.domains.ui.state.channels.mode.mode = latest_mode;
            }
            if let Some(session) =
                ack.response.session.as_ref().filter(|s| {
                    s.status == PersonalSessionStatus::NeedsAttention
                })
            {
                let interruption = session.ticket.as_ref().and_then(|ticket| {
                    super::interrupted_stream(
                        &state.domains.player.state,
                        ticket.ticket.directive_id,
                    )
                });
                let notice = session
                    .future
                    .notices
                    .iter()
                    .find(|n| n.code == "channel_next_selection_failed")
                    .or_else(|| session.future.notices.first());
                state.domains.ui.state.channels.personal_playback.error = Some(PersonalChannelError {
                    code: ferrex_player_api::channels::PersonalChannelCode::OtherServer(
                        if interruption.is_some() { "channel_stream_interrupted".into() }
                        else {notice.map(|n| n.code.clone()).unwrap_or_else(|| "channel_load_not_confirmed".into())}),
                    delivery: PersonalDelivery::ReadOnly, status: Some(200),
                    message: interruption.map(str::to_owned).or_else(|| notice.map(|n| n.message.clone())).or_else(|| Some("The next item could not start. Retry, skip, or exit the channel.".into())),
                });
            }

            super::remote_playback::accepted_personal(
                &mut state.domains.ui.state.channels,
                completion.command_id,
                &ack.response,
            );
            if super::remote_playback::cancelled(state, completion.command_id) {
                return super::remote_playback::cleanup(state);
            }
            if let Some(skip) = state
                .domains
                .ui
                .state
                .channels
                .personal_playback
                .recovery_after_settlement
                .take()
            {
                return update(state, Message::RecoverControl { skip });
            }
            if !ack.may_apply(state) {
                let done = if pending.is_user_intent() {
                    target
                        .and_then(|id| {
                            state
                                .domains
                                .ui
                                .state
                                .channels
                                .personal
                                .boards
                                .get(&id)
                                .cloned()
                        })
                        .map_or_else(Task::none, |board| {
                            result(state, completion.command_id, Ok(board))
                        })
                } else {
                    Task::none()
                };
                return Task::batch([done, drain(state)]);
            }
            if let Some(observation) = pending.checkpoint_observation() {
                state
                    .domains
                    .ui
                    .state
                    .channels
                    .personal_playback
                    .acknowledged_checkpoint = Some(observation);
            }
            if let Some(ticket) = &ack.response.directive {
                super::super::playback_ui::ordinary::retain_identified_item(
                    state,
                    ticket.ticket.media_id,
                );
            }
            let c = &mut state.domains.ui.state.channels.personal_playback;
            c.mode = ack.response.mode.clone();
            if let Some(session) = &ack.response.session {
                c.retain_session(session.clone());
            }
            let session = target.and_then(|id| c.sessions.get(&id)).cloned();
            let definition =
                target.and_then(|id| c.definitions.get(&id)).cloned();
            let mode = c.mode.clone();
            state.domains.ui.state.channels.mode.mode = mode.clone();
            let board = definition.as_ref().map(|definition| {
                let labels = state
                    .domains
                    .ui
                    .state
                    .channels
                    .personal
                    .boards
                    .get(&definition.id)
                    .map(|b| {
                        b.sources
                            .iter()
                            .map(|s| (s.target.clone(), s.title.clone()))
                            .collect()
                    })
                    .unwrap_or_default();
                personal::commands::board(definition, session.as_ref(), &labels)
            });
            state.domains.ui.state.channels.ordinary_selected = false;
            let projection = match board {
                Some(board) if pending.is_user_intent() => {
                    result(state, completion.command_id, board)
                }
                Some(Ok(board)) => {
                    let authority = state
                        .domains
                        .ui
                        .state
                        .channels
                        .personal
                        .authority
                        .clone()
                        .unwrap();
                    super::personal_root::update(
                        state,
                        personal::Message::RuntimeSnapshot { authority, board },
                    )
                }
                _ => Task::none(),
            };
            let continue_kind = state
                .domains
                .ui
                .state
                .channels
                .personal_playback
                .continuation_fence
                .as_ref()
                .is_some_and(|f| f.matches(state));
            let (applied, load_failure) =
                ack.apply(state, &mode, session.as_ref());
            let playback_exited = applied
                .events
                .iter()
                .any(|event| matches!(event, CrossDomainEvent::PlaybackExited));
            let mut tasks = vec![projection, applied.task];
            for event in applied.events {
                tasks.push(
                    crate::common::messages::cross_domain::handle_event(
                        state, event,
                    ),
                );
            }
            if let Some(capture) = load_failure {
                tasks.push(enqueue(
                    state,
                    Queued {
                        capture,
                        target: target.unwrap(),
                        checkpoint: false,
                        ticket: session.as_ref().and_then(|s| s.ticket.clone()),
                        intent: None,
                        receiver: false,
                    },
                ));
            }
            tasks.push(drain(state));
            if !continue_kind && mode.active_channel_id.is_none() {
                let cancelled = state
                    .domains
                    .ui
                    .state
                    .channels
                    .personal_playback
                    .transition
                    .take();
                if let Some(Transition::Party(token)) = cancelled {
                    tasks.push(crate::remote::party::resume_after_channel(
                        state, token, false,
                    ));
                } else if let Some(Transition::Finite(command, _)) = cancelled {
                    super::retire_home_transition(state, &command);
                }
                state
                    .domains
                    .ui
                    .state
                    .channels
                    .personal_playback
                    .continuation_fence = None;
                if playback_exited
                    && matches!(
                        state.domains.ui.state.view,
                        ViewState::Player
                            | ViewState::LoadingVideo { .. }
                            | ViewState::VideoError { .. }
                    )
                {
                    let layer =
                        super::super::shell_ui::navigation::stopped_layer(
                            state,
                        );
                    tasks.push(
                        super::super::shell_ui::navigation::playback_ended(
                            state, layer,
                        ),
                    );
                }
            }
            if continue_kind && mode.active_channel_id.is_none() {
                let next = match state
                    .domains
                    .ui
                    .state
                    .channels
                    .personal_playback
                    .transition
                    .take()
                {
                    Some(Transition::Finite(command, id)) => {
                        Some(DomainMessage::Ui(
                            id.map_or_else(
                                || ChannelsMessage::Command(command.clone()),
                                |id| {
                                    ChannelsMessage::CommandWithId(
                                        id,
                                        command.clone(),
                                    )
                                },
                            )
                            .into(),
                        ))
                    }
                    Some(Transition::Ordinary(start, starter, point)) => {
                        use crate::domains::ui::playback_ui::PlaybackMessage;
                        // A cold Home bookmark still needs verification
                        // after the channel closes. A manual jump does not.
                        Some(DomainMessage::Ui(
                            PlaybackMessage::AfterChannel {
                                starter,
                                point,
                                start: Box::new(start),
                            }
                            .into(),
                        ))
                    }
                    Some(Transition::Party(token)) => {
                        use crate::remote::party;
                        tasks.push(party::resume_after_channel(
                            state, token, true,
                        ));
                        // The party can end or change its mind meanwhile.
                        if !party::opening(state) {
                            tasks.push(super::super::playback_ui::update::nothing_follows(state));
                        }
                        None
                    }
                    transition => {
                        state
                            .domains
                            .ui
                            .state
                            .channels
                            .personal_playback
                            .transition = transition;
                        None
                    }
                };
                if let Some(next) = next {
                    tasks.push(Task::done(next));
                }
            }
            Task::batch(tasks)
        }
    }
}

#[cfg(test)]
#[path = "personal_playback_return_tests.rs"]
mod return_tests;

pub(crate) fn connected_inputs(
    state: &State,
) -> (
    Option<ferrex_core::api::types::companion::connected::PlaybackContext>,
    Option<
        ferrex_core::api::types::companion::connected::IdentifiedObservation,
    >,
) {
    use ferrex_core::api::types::companion::connected::{
        IdentifiedObservation, PlaybackContext,
    };
    let c = &state.domains.ui.state.channels.personal_playback;
    let ticket = bridge::retained_ticket(state).cloned();
    let context = ticket.and_then(|ticket| {
        if !c.context_valid
            || c.device_id.is_nil()
            || c.mode.device_id != Some(c.device_id)
            || c.mode.active_channel_id != Some(ticket.ticket.channel_id)
        {
            return None;
        }
        let session =
            c.sessions.get(&ticket.ticket.channel_id).filter(|s| {
                s.id == ticket.ticket.session_id
                    && s.ticket.as_ref() == Some(&ticket)
            })?;
        Some(PlaybackContext::PersonalChannel {
            mode_revision: c.mode.revision,
            session_revision: session.revision,
            ticket,
        })
    });
    let observation = state
        .domains
        .ui
        .state
        .channels
        .personal_runtime
        .as_ref()
        .and_then(|r| r.commands.pending.as_ref())
        .filter(|r| {
            matches!(r.command, PersonalChannelCommand::Checkpoint { .. })
        })
        .cloned()
        .map(|request| IdentifiedObservation::PersonalChannel { request });
    (context, observation)
}
pub(crate) fn can_receive_connected(state: &State) -> bool {
    crate::companion_receiver_root::normal::capacity(
        &state.domains.ui.state.channels.personal_playback.connected,
    )
}
pub(crate) fn hold_connected_eof(
    state: &mut State,
    eof: ferrex_player_playback::companion_receiver::NativeEofBoundary,
    context: ferrex_core::api::types::companion::connected::PlaybackContext,
) -> Result<(), ferrex_player_playback::companion_receiver::NativeEofBoundary> {
    if state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .connected
        .is_some()
    {
        return Err(eof);
    }
    let mut b = crate::companion_receiver_root::normal::Boundary::new(
        crate::companion_receiver_root::normal::Purpose::Eof,
        context,
    );
    b.original_native = Some(eof.readback().binding.clone());
    b.original_owner = Some(eof.owner());
    b.native = Some(eof);
    state.domains.ui.state.channels.personal_playback.connected = Some(b);
    Ok(())
}
fn freeze_connected(
    state: &mut State,
    context: ferrex_core::api::types::companion::connected::PlaybackContext,
    purpose: crate::companion_receiver_root::normal::Purpose,
    generation: u64,
    position: ferrex_core::api::types::companion::connected::ConfirmedPosition,
    next_turn: bool,
) -> Option<crate::domains::companion_receiver::runtime::SourceObservationInput>
{
    use crate::companion_receiver_root::normal::{Boundary, Purpose};
    use ferrex_core::api::types::companion::connected::{
        IdentifiedObservation, PlaybackContext,
    };
    let PlaybackContext::PersonalChannel { ticket, .. } = context.clone()
    else {
        return None;
    };
    let c = &state.domains.ui.state.channels.personal_playback;
    if let Some(b) = &c.connected {
        if b.purpose != purpose || b.context != context {
            return None;
        }
        if b.observation.is_some() {
            return b.source_input();
        }
    }
    if !c.queue.is_empty()
        || c.preparing.is_some()
        || c.pending.is_some()
        || c.sending
        || c.transition.is_some()
        || !c.context_valid
    {
        return None;
    }
    let session = c.sessions.get(&ticket.ticket.channel_id).filter(|s| {
        s.id == ticket.ticket.session_id && s.ticket.as_ref() == Some(&ticket)
    })?;
    let input = bridge::Context {
        active_personal: Some(ticket.ticket.channel_id),
        device_id: c.device_id,
        mode: c.mode.clone(),
        session_revision: Some(session.revision),
        definition_revision: c
            .definitions
            .get(&ticket.ticket.channel_id)
            .map(|d| d.revision),
        active_ticket: Some(ticket.clone()),
        item_replay: session.replaying_item(),
    };
    let observation = PersonalChannelPlaybackObservation {
        ticket: ticket.clone(),
        local_engine_generation: generation,
        event_sequence: position.event_sequence,
        position_ms: position.position_ms,
        duration_ms: position.duration_ms,
    };
    let command = if purpose == Purpose::Eof {
        PersonalChannelCommand::CompleteItem {
            ticket: ticket.clone(),
            reason: PersonalCompletionReason::Eof,
            observation,
        }
    } else if next_turn {
        PersonalChannelCommand::SkipTurn {
            ticket: ticket.clone(),
            observation: Some(observation),
        }
    } else {
        PersonalChannelCommand::Checkpoint { observation }
    };
    let capture = bridge::connected_capture(
        state,
        Uuid::new_v4(),
        command,
        ticket.clone(),
    )
    .ok()?;
    let channels = &mut state.domains.ui.state.channels;
    let runtime = channels.personal_runtime.as_mut()?;
    let pending = capture.prepare(runtime, input).ok()?;
    let (request, bytes) = pending.connected_packet(runtime)?;
    let c = &mut channels.personal_playback;
    let mut b = c
        .connected
        .take()
        .unwrap_or_else(|| Boundary::new(purpose, context));
    b.observation = Some(IdentifiedObservation::PersonalChannel { request });
    b.bytes = bytes;
    let result = b.source_input();
    c.pending_target = Some(ticket.ticket.channel_id);
    c.pending = Some(pending);
    c.connected = Some(b);
    result
}
pub(crate) fn stage_connected_source(
    state: &mut State,
    source: &crate::domains::companion_receiver::driver::PausedSource,
) -> Option<crate::domains::companion_receiver::runtime::SourceObservationInput>
{
    freeze_connected(
        state,
        source.snapshot().context.clone()?,
        crate::companion_receiver_root::normal::Purpose::Source(
            source.operation(),
        ),
        source.native_binding().generation.get(),
        source.snapshot().position.clone()?,
        matches!(
            source.action(),
            ferrex_core::api::types::companion::connected::Action::NextTurn
        ),
    )
}
pub(crate) fn stage_connected_transfer(
    state: &mut State,
    source: &dyn crate::domains::companion_receiver::driver::TransferCheckpoint,
) -> Option<crate::domains::companion_receiver::runtime::SourceObservationInput>
{
    freeze_connected(
        state,
        source.snapshot().context.clone()?,
        crate::companion_receiver_root::normal::Purpose::Transfer(
            source.operation(),
        ),
        source.native_binding().generation.get(),
        source.snapshot().position.clone()?,
        false,
    )
}
pub(crate) fn take_connected_eof(
    state: &mut State,
) -> Option<crate::domains::companion_receiver::runtime::EofInput> {
    use crate::companion_receiver_root::normal::Purpose;
    use ferrex_core::api::types::companion::connected::ConfirmedPosition;
    let b = state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .connected
        .as_ref()?;
    if b.purpose != Purpose::Eof {
        return None;
    }
    if b.observation.is_none() {
        let frame = &b.native.as_ref()?.readback().snapshot;
        let position = ConfirmedPosition {
            event_sequence: frame.last_sequence?.get(),
            position_ms: frame.position.as_millis().min(u64::MAX as u128)
                as u64,
            duration_ms: frame
                .duration
                .map(|d| d.as_millis().min(u64::MAX as u128) as u64),
        };
        let generation = frame.generation.get();
        let context = b.context.clone();
        freeze_connected(
            state,
            context,
            Purpose::Eof,
            generation,
            position,
            false,
        );
    }
    state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .connected
        .as_mut()?
        .take_eof()
}
pub(crate) fn restore_connected_eof(
    state: &mut State,
    input: crate::domains::companion_receiver::runtime::EofInput,
) {
    if let Some(b) = state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .connected
        .as_mut()
    {
        b.returned_eof = Some(input)
    }
}
pub(crate) fn accept_connected_packet(
    state: &mut State,
    value: crate::companion_receiver_root::normal::Accepted,
) {
    crate::companion_receiver_root::normal::retain_accepted(
        &mut state.domains.ui.state.channels.personal_playback.connected,
        value,
    );

    prepare_historical(state);
}
fn prepare_historical(state: &mut State) {
    let c = &state.domains.ui.state.channels.personal_playback;
    let Some(b) = c.connected.as_ref().filter(|b| {
        b.historical
            && b.accepted.as_ref().is_some_and(|value| {
                crate::companion_receiver_root::normal::scope_current(
                    state,
                    &value.scope,
                )
            })
    }) else {
        return;
    };
    let Some(ferrex_core::api::types::companion::connected::IdentifiedObservation::PersonalChannel{request})=b.observation.clone()else{return};
    if c.pending.is_some()
        || c.preparing.is_some()
        || c.connected_factual_prepared.is_some()
    {
        return;
    }
    let Ok(api) = state.api_service.personal_channel_api() else {
        return;
    };
    let Ok(prepared) = api.prepare_command(&request) else {
        return;
    };
    if prepared.body() != b.bytes {
        return;
    }
    let channels = &mut state.domains.ui.state.channels;
    let Some(runtime) = channels.personal_runtime.as_mut() else {
        return;
    };
    if runtime.commands.pending.is_some() {
        return;
    }
    if runtime.commands.begin(request).is_ok() {
        channels.personal_playback.connected_factual_prepared =
            Some((api, prepared));
    }
}
pub(crate) fn delegate_connected_eof(
    state: &mut State,
    value: crate::domains::companion_receiver::driver::NormalEofDelegation,
) {
    crate::companion_receiver_root::normal::retain_delegate(
        &mut state.domains.ui.state.channels.personal_playback.connected,
        value,
    )
}
pub(crate) fn submit_connected(state: &mut State) -> Task<DomainMessage> {
    prepare_historical(state);
    if state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .connected
        .as_ref()
        .and_then(|b| b.accepted.as_ref())
        .is_some_and(|value| {
            !crate::companion_receiver_root::normal::scope_current(
                state,
                &value.scope,
            )
        })
    {
        return Task::none();
    }
    use crate::companion_receiver_root::normal::{self, Owner, Response};
    if state.endpoint.draining() {
        return Task::none();
    }
    let channels = &mut state.domains.ui.state.channels;
    let c = &mut channels.personal_playback;
    let Some(b) = c.connected.as_ref() else {
        return Task::none();
    };
    if !b.submit || b.receipt.is_some() || c.sending {
        return Task::none();
    }
    if let Some((api, prepared)) = c.connected_factual_prepared.clone() {
        if !b.historical || b.accepted.is_none() {
            return Task::none();
        }
        c.sending = true;
        c.connected.as_mut().unwrap().submit = false;
        let command = prepared.command_id();
        return Task::perform(
            async move {
                api.execute_receipt_only(&prepared).await.and_then(ferrex_player_api::channels::normalize_personal_command_response)
            },
            move |value| {
                normal::completed(
                    Owner::Personal,
                    command,
                    Response::Personal(value),
                )
            },
        );
    }
    let (Some(pending), Some(runtime)) =
        (&c.pending, &channels.personal_runtime)
    else {
        return Task::none();
    };
    c.sending = true;
    let task = if b.accepted.is_some() {
        let Some(api) = c.api.clone() else {
            return Task::none();
        };
        pending.submit_receipt_only(api)
    } else {
        pending.submit(runtime)
    };
    c.connected.as_mut().unwrap().submit = false;
    task.map(|completion| {
        normal::completed(
            Owner::Personal,
            completion.command_id,
            Response::Personal(completion.result),
        )
    })
}
pub(crate) fn complete_connected(
    state: &mut State,
    command: Uuid,
    response: crate::companion_receiver_root::normal::Response,
) -> Task<DomainMessage> {
    use crate::companion_receiver_root::normal::Response;
    use crate::domains::companion_receiver::journal::NormalObservationReceipt;
    let Response::Personal(response) = response else {
        return Task::none();
    };
    let fence=state.domains.ui.state.channels.personal_playback.connected.as_ref().and_then(crate::companion_receiver_root::normal::Boundary::continuation_fence);
    let native_current =
        crate::companion_receiver_root::normal::continuation_current(
            state, fence,
        );
    let channels = &mut state.domains.ui.state.channels;
    let c = &mut channels.personal_playback;
    if c.connected
        .as_ref()
        .is_none_or(|b| b.command() != Some(command))
    {
        return Task::none();
    };
    c.sending = false;
    let response = match response {
        Ok(value) => value,
        Err(error) => {
            c.error = Some(error);
            return Task::none();
        }
    };
    let Some(runtime) = channels.personal_runtime.as_mut() else {
        return Task::none();
    };
    let historical = c
        .connected
        .as_ref()
        .is_some_and(|b| b.historical && b.accepted.is_some());
    let acknowledged = if historical {
        let mut quiet = response.clone();
        quiet.directive = None;
        runtime
            .acknowledge(quiet, response.receipt.mode_revision)
            .map(|value| value.map(|_| response))
    } else if let Some(pending) = &c.pending {
        pending.acknowledge_connected(runtime, response)
    } else {
        return Task::none();
    };
    let response = match acknowledged {
        Ok(Some(value)) => value,
        _ => {
            c.error = Some(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
            return Task::none();
        }
    };
    if native_current
        && c.connected.as_ref().is_some_and(|b| b.delegate.is_some())
        && response.mode.revision >= c.mode.revision
    {
        c.mode = response.mode.clone();
        if let Some(session) = response.session.clone() {
            c.retain_session(session);
        }
    }
    let b = c.connected.as_mut().unwrap();
    if b.delegate.is_some() {
        c.connected_response = Some(response.clone());
    }
    b.receipt = Some(NormalObservationReceipt::PersonalChannel {
        receipt: response.receipt,
    });
    b.request_ack();
    Task::none()
}
pub(crate) fn take_connected_ack(
    state: &mut State,
) -> Option<(Uuid, crate::companion_receiver_root::normal::Ack)> {
    let b = state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .connected
        .as_mut()?;
    let command = b.command()?;
    Some((command, b.ack.take()?))
}
pub(crate) fn restore_connected_ack(
    state: &mut State,
    ack: crate::companion_receiver_root::normal::Ack,
) {
    if let Some(b) = state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .connected
        .as_mut()
    {
        b.ack = Some(ack)
    }
}
pub(crate) fn connected_ack_submitted(state: &mut State) {
    if let Some(b) = state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .connected
        .as_mut()
    {
        b.ack_submitted = true
    }
}
pub(crate) fn connected_ack_returned(
    state: &mut State,
    command: Uuid,
    ready: bool,
) -> Task<DomainMessage> {
    if !ready {
        return Task::none();
    }
    let Some(b) = state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .connected
        .as_ref()
        .filter(|b| b.command() == Some(command) && b.receipt.is_some())
    else {
        return Task::none();
    };
    if b.original_scope.as_ref().is_some_and(|scope| {
        !crate::companion_receiver_root::normal::scope_current(state, scope)
    }) {
        state.domains.ui.state.error_message = Some(
            "Playback ended. Original continuation needs reconciliation."
                .into(),
        );
        return Task::none();
    }
    let fence = b.continuation_fence();
    let Some(ferrex_core::api::types::companion::connected::IdentifiedObservation::PersonalChannel{request})=b.observation.clone()else{return Task::none()};
    let current = crate::companion_receiver_root::normal::continuation_current(
        state, fence,
    ) && !state.endpoint.draining();
    let c = &mut state.domains.ui.state.channels.personal_playback;
    c.connected = None;
    c.connected_factual_prepared = None;
    c.error = None;
    let response = c.connected_response.take();
    let pending = c.pending.take();
    c.pending_target = None;
    if current && let (Some(pending), Some(response)) = (pending, response) {
        let target = response.mode.active_channel_id;
        let ticket = response.session.as_ref().and_then(|s| s.ticket.clone());
        let (result, failure) =
            pending.apply_connected_eof(state, request, response);
        let applied =
            crate::companion_receiver_root::normal::finish(state, result);
        let failed = if let (Some(capture), Some(target)) = (failure, target) {
            enqueue(
                state,
                Queued {
                    capture,
                    target,
                    checkpoint: false,
                    ticket,
                    intent: None,
                    receiver: false,
                },
            )
        } else {
            Task::none()
        };
        return Task::batch([applied, failed]);
    }
    Task::none()
}

impl Controller {
    pub(crate) fn defer_connected_eof(
        &mut self,
        eof: crate::companion_receiver_root::normal::DeferredEof,
    ) {
        self.connected_eof = Some(eof)
    }
}
pub(crate) fn replay_connected_eof(state: &mut State) {
    if state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .connected
        .is_some()
    {
        return;
    }
    let context = state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .connected_eof
        .as_ref()
        .and_then(|eof| {
            crate::companion_receiver_root::normal::deferred_context(state, eof)
        });
    let Some(context) = context else { return };
    if let Some(eof) = state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .connected_eof
        .take()
    {
        if let Err(native) = hold_connected_eof(state, eof.native, context) {
            state
                .domains
                .ui
                .state
                .channels
                .personal_playback
                .connected_eof =
                Some(crate::companion_receiver_root::normal::DeferredEof {
                    native,
                    context: eof.context,
                });
        }
    }
}

pub(crate) fn adopt_connected_start(
    state: &mut State,
    mode: NegotiatedChannelModeResponse,
    definition: PersonalChannelDefinitionV2,
    device: Uuid,
    ticket: &PersonalChannelPlaybackTicket,
) -> bool {
    if device.is_nil()
        || mode.mode.device_id != Some(device)
        || mode.mode.active_channel_id != Some(ticket.ticket.channel_id)
        || definition.id != ticket.ticket.channel_id
        || bridge::retained_ticket(state) != Some(ticket)
    {
        return false;
    }
    let c = &mut state.domains.ui.state.channels.personal_playback;
    if c.pending.is_some()
        || c.preparing.is_some()
        || !c.queue.is_empty()
        || c.sending
        || mode.mode.revision < c.mode.revision
    {
        return false;
    }
    if !mode.sessions.iter().any(|s|matches!(s,ChannelSessionDocument::Personal(s) if s.id==ticket.ticket.session_id&&s.ticket.as_ref()==Some(ticket))){return false}
    c.mode = mode.mode;
    c.device_id = device;
    c.context_valid = true;
    c.replace_sessions(mode.sessions);
    c.definitions.insert(definition.id, definition);
    true
}

fn install_home_operation(state: &mut State, id: Uuid) {
    let origin = state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .home_playback
        .as_mut()
        .filter(|(operation, _, _)| {
            operation.is_none_or(|operation| operation == id)
        })
        .map(|(operation, _, origin)| {
            *operation = Some(id);
            origin.clone()
        });
    if let Some(origin) = origin {
        super::super::playback_ui::origin::start(state, origin);
    }
}
pub(crate) fn retire_home_operation(state: &mut State, id: Uuid) {
    state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .retire_home(id);
}

/// Server-only cleanup of a cancelled committed Resume. No native suspension/reset.
pub(super) fn cancelled_cleanup(
    state: &mut State,
    channel: Uuid,
    command_id: Uuid,
) -> Task<DomainMessage> {
    let capture = bridge::Capture::quiet_exit(state, channel, command_id);
    state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .context_valid = false;
    enqueue(
        state,
        Queued {
            capture,
            target: channel,
            checkpoint: false,
            ticket: None,
            intent: None,
            receiver: false,
        },
    )
}
