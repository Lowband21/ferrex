//! Typed routing values only. Existing SDK Controllers own all pending work.
use crate::domains::companion_receiver::{
    driver::NormalEofDelegation,
    journal::{NormalObservationReceipt, Scope},
    runtime::{EofInput, SourceObservationInput},
};
use crate::{common::messages::DomainMessage, state::State};
use ferrex_core::{
    api::types::{channels::*, companion::connected::*},
    domain::watch::*,
};
use ferrex_player_api::channels::{FiniteObservationResponse, PersonalResult};
use ferrex_player_playback::companion_receiver::NativeEofBoundary;
use iced::Task;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

pub(crate) struct Once<T>(Arc<Mutex<Option<T>>>);
impl<T> Once<T> {
    pub fn new(value: T) -> Self {
        Self(Arc::new(Mutex::new(Some(value))))
    }
    pub fn take(&self) -> Option<T> {
        self.0.lock().ok()?.take()
    }
}
impl<T> Clone for Once<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> std::fmt::Debug for Once<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OnceBoundary")
    }
}
#[derive(Debug, Clone)]
pub(crate) enum Event {
    Eof(Once<NativeEofBoundary>),
    Receipt(Once<Completion>),
    AckReturned(Once<AckReturn>),
    Capabilities(
        Once<(
            ferrex_player_api::channels::PersonalChannelApi,
            PersonalResult<bool>,
        )>,
    ),
    ChannelRead(Once<ChannelRead>),
}
#[derive(Debug, Clone)]
pub struct Message(Event);
impl Message {
    pub(crate) fn eof(value: Once<NativeEofBoundary>) -> Self {
        Self(Event::Eof(value))
    }
    pub(crate) fn receipt(value: Once<Completion>) -> Self {
        Self(Event::Receipt(value))
    }
    pub(crate) fn ack_returned(value: Once<AckReturn>) -> Self {
        Self(Event::AckReturned(value))
    }
    pub(crate) fn capabilities(
        value: Once<(
            ferrex_player_api::channels::PersonalChannelApi,
            PersonalResult<bool>,
        )>,
    ) -> Self {
        Self(Event::Capabilities(value))
    }
    pub(crate) fn channel_read(value: Once<ChannelRead>) -> Self {
        Self(Event::ChannelRead(value))
    }
    pub(crate) fn is_dispatched_return(&self) -> bool {
        matches!(self.0, Event::Receipt(_) | Event::AckReturned(_))
    }
}
#[derive(Debug)]
pub(crate) struct DeferredEof {
    pub native: NativeEofBoundary,
    pub context: Option<PlaybackContext>,
}
pub(crate) fn eof_context_matches(
    native: &NativeEofBoundary,
    context: &PlaybackContext,
) -> bool {
    use ferrex_player_playback::companion_receiver::ReceiverPlaybackContext as NativeContext;
    match (&native.readback().binding.context, context) {
        (
            NativeContext::Ordinary(native),
            PlaybackContext::Ordinary { binding },
        ) => native == binding,
        (
            NativeContext::FiniteChannel(native),
            PlaybackContext::FiniteChannel { ticket, .. },
        ) => crate::domains::ui::channels::playback_bridge::eof_ticket_matches(
            native, ticket,
        ),
        (
            NativeContext::PersonalChannel(native),
            PlaybackContext::PersonalChannel { ticket, .. },
        ) => native == ticket,
        _ => false,
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owner {
    Ordinary,
    Finite,
    Personal,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    Source(Uuid),
    Transfer(Uuid),
    Eof,
}
#[derive(Debug)]
pub(crate) enum Response {
    Ordinary(PersonalResult<OrdinaryViewingReceipt>),
    Finite(PersonalResult<FiniteObservationResponse>),
    Personal(PersonalResult<PersonalChannelCommandResponse>),
}
#[derive(Debug)]
pub(crate) struct Completion {
    pub owner: Owner,
    pub command: Uuid,
    pub response: Response,
}
#[derive(Debug)]
pub(crate) struct AckReturn {
    pub owner: Owner,
    pub command: Uuid,
    pub message: crate::domains::companion_receiver::shell::Message,
}
#[derive(Debug)]
pub(crate) struct ChannelRead {
    pub api: ferrex_player_api::channels::PersonalChannelApi,
    pub owner: ferrex_player_playback::companion_receiver::NativeOwnerIdentity,
    pub result: PersonalResult<(
        NegotiatedChannelModeResponse,
        Option<PersonalChannelDefinitionV2>,
        Uuid,
    )>,
}
#[derive(Debug)]
pub(crate) enum AckKind {
    Source(Uuid),
    Transfer(Uuid),
    AcceptedEof(Uuid),
    Delegated(NormalEofDelegation),
}
#[derive(Debug)]
pub(crate) struct Ack {
    pub kind: AckKind,
    pub receipt: NormalObservationReceipt,
}
#[derive(Debug)]
pub(crate) struct Accepted {
    pub purpose: Purpose,
    pub operation: Uuid,
    pub scope: Scope,
    pub observation: IdentifiedObservation,
    pub bytes: Vec<u8>,
}
/// Bounded marker attached to an existing SDK pending owner, not another queue.
#[derive(Debug)]
pub(crate) struct Boundary {
    pub purpose: Purpose,
    pub context: PlaybackContext,
    pub observation: Option<IdentifiedObservation>,
    pub bytes: Vec<u8>,
    pub native: Option<NativeEofBoundary>,
    pub returned_eof: Option<EofInput>,
    pub accepted: Option<Accepted>,
    pub delegate: Option<NormalEofDelegation>,
    pub receipt: Option<NormalObservationReceipt>,
    pub ack: Option<Ack>,
    pub ack_submitted: bool,
    pub submit: bool,
    pub sample: Option<(u64, u64)>,
    pub original_native:
        Option<ferrex_player_playback::companion_receiver::NativeBinding>,
    pub original_owner:
        Option<ferrex_player_playback::companion_receiver::NativeOwnerIdentity>,
    pub held_accepted: Option<Accepted>,
    pub held_delegate: Option<NormalEofDelegation>,
    pub historical: bool,
    pub original_scope: Option<Scope>,
}
impl Boundary {
    pub fn new(purpose: Purpose, context: PlaybackContext) -> Self {
        Self {
            purpose,
            context,
            observation: None,
            bytes: vec![],
            native: None,
            returned_eof: None,
            accepted: None,
            delegate: None,
            receipt: None,
            ack: None,
            ack_submitted: false,
            submit: false,
            sample: None,
            original_native: None,
            original_owner: None,
            held_accepted: None,
            held_delegate: None,
            historical: false,
            original_scope: None,
        }
    }
    pub fn command(&self) -> Option<Uuid> {
        self.observation.as_ref().map(command)
    }
    pub fn source_input(&self) -> Option<SourceObservationInput> {
        Some(SourceObservationInput {
            operation: match self.purpose {
                Purpose::Source(id) | Purpose::Transfer(id) => id,
                Purpose::Eof => return None,
            },
            observation: self.observation.clone()?,
            normal_request_bytes: self.bytes.clone(),
        })
    }
    pub fn take_eof(&mut self) -> Option<EofInput> {
        if let Some(value) = self.returned_eof.take() {
            return Some(value);
        }
        // Busy SDK work may not have prepared its request yet. Keep the original
        // once-seal until every packet prerequisite has been admitted/copied.
        let eof = self.observation.clone()?;
        let context = self.context.clone();
        let normal_request_bytes = self.bytes.clone();
        let native = self.native.take()?;
        Some(EofInput {
            native,
            context,
            eof,
            normal_request_bytes,
        })
    }
    pub fn matches(&self, value: &Accepted) -> bool {
        self.observation.as_ref() == Some(&value.observation)
            && self.bytes == value.bytes
    }
    pub fn continuation_fence(
        &self,
    ) -> Option<(
        ferrex_player_playback::companion_receiver::NativeBinding,
        ferrex_player_playback::companion_receiver::NativeOwnerIdentity,
        Scope,
    )> {
        if self.purpose != Purpose::Eof || self.accepted.is_some() {
            return None;
        }
        Some((
            self.original_native.clone()?,
            self.original_owner?,
            self.original_scope.clone()?,
        ))
    }
    pub fn request_ack(&mut self) {
        if self.ack_submitted || self.ack.is_some() {
            return;
        }
        let Some(receipt) = self.receipt.clone() else {
            return;
        };
        let kind = if let Some(delegate) = self.delegate.take() {
            AckKind::Delegated(delegate)
        } else if let Some(value) = &self.accepted {
            match value.purpose {
                Purpose::Source(_) => AckKind::Source(value.operation),
                Purpose::Transfer(_) => AckKind::Transfer(value.operation),
                Purpose::Eof => AckKind::AcceptedEof(value.operation),
            }
        } else {
            return;
        };
        self.ack = Some(Ack { kind, receipt });
    }
}
pub(crate) fn command(value: &IdentifiedObservation) -> Uuid {
    match value {
        IdentifiedObservation::Ordinary { request } => request.command_id,
        IdentifiedObservation::FiniteChannel { request } => request.command_id,
        IdentifiedObservation::PersonalChannel { request } => {
            request.command_id
        }
    }
}
pub(crate) fn owner(value: &IdentifiedObservation) -> Owner {
    match value {
        IdentifiedObservation::Ordinary { .. } => Owner::Ordinary,
        IdentifiedObservation::FiniteChannel { .. } => Owner::Finite,
        IdentifiedObservation::PersonalChannel { .. } => Owner::Personal,
    }
}
pub(crate) fn completed(
    owner: Owner,
    command: Uuid,
    response: Response,
) -> DomainMessage {
    DomainMessage::CompanionBoundary(Message::receipt(Once::new(Completion {
        owner,
        command,
        response,
    })))
}
pub(crate) fn eof(value: NativeEofBoundary) -> DomainMessage {
    DomainMessage::CompanionBoundary(Message::eof(Once::new(value)))
}
pub(crate) fn scope_current(state: &State, scope: &Scope) -> bool {
    crate::common::messages::ContentTaskAuthority::capture(state)
        .is_some_and(|current| current.is_current(state))
        && state.content_access.as_ref().is_some_and(|grant| {
            grant.account_id == scope.account_id
                && grant.server_id == scope.server_id
        })
        && ferrex_player_api::ApiClient::normalize_endpoint(&state.server_url)
            .ok()
            .as_deref()
            == Some(scope.origin.as_str())
}
pub(crate) fn inputs(
    state: &State,
) -> (Option<PlaybackContext>, Option<IdentifiedObservation>) {
    use crate::domains::ui::{channels, playback_ui::ordinary};
    if channels::playback_bridge::personal::retained_ticket(state).is_some() {
        channels::personal_playback::connected_inputs(state)
    } else if matches!(
        state.domains.player.state.playback_context,
        ferrex_player_playback::channel_mode::PlaybackContext::Channel(_)
    ) {
        channels::connected_inputs(state)
    } else {
        ordinary::connected_inputs(state)
    }
}
pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> Task<DomainMessage> {
    use crate::domains::ui::{channels, playback_ui::ordinary};
    match message.0 {
        Event::Capabilities(value) => {
            if let Some((api, result)) = value.take() {
                let c = &mut state.domains.ui.state.channels;
                c.connected_capability_loading = false;
                if api.check_current().is_ok() {
                    c.connected_capability =
                        Some((api, result.unwrap_or(false)));
                }
            }
            super::pump(state)
        }
        Event::ChannelRead(value) => {
            let Some(value) = value.take() else {
                return Task::none();
            };
            super::channel_read(state, value)
        }
        Event::Eof(value) => {
            let Some(eof) = value.take() else {
                return Task::none();
            };
            let context = inputs(state)
                .0
                .filter(|context| eof_context_matches(&eof, context));
            let original_context = context.clone();
            if !state.domains.player.state.admits_companion_eof(&eof) {
                defer_eof(state, eof, original_context);
                return Task::none();
            }
            let result = match context {
                Some(context @ PlaybackContext::Ordinary { .. }) => {
                    ordinary::connected::hold_eof(state, eof, context)
                }
                Some(context @ PlaybackContext::FiniteChannel { .. }) => {
                    channels::hold_connected_eof(state, eof, context)
                }
                Some(context @ PlaybackContext::PersonalChannel { .. }) => {
                    channels::personal_playback::hold_connected_eof(
                        state, eof, context,
                    )
                }
                None => {
                    defer_eof(state, eof, original_context.clone());
                    return super::pump(state);
                }
            };
            if let Err(eof) = result {
                defer_eof(state, eof, original_context.clone());
                state.domains.ui.state.error_message = Some(
                    "Playback ended. Original completion needs reconciliation."
                        .into(),
                );
            }
            super::pump(state)
        }
        Event::Receipt(value) => {
            let Some(value) = value.take() else {
                return Task::none();
            };
            let task = match value.owner {
                Owner::Ordinary => ordinary::connected::complete(
                    state,
                    value.command,
                    value.response,
                ),
                Owner::Finite => channels::complete_connected(
                    state,
                    value.command,
                    value.response,
                ),
                Owner::Personal => {
                    channels::personal_playback::complete_connected(
                        state,
                        value.command,
                        value.response,
                    )
                }
            };
            Task::batch([task, super::pump(state)])
        }
        Event::AckReturned(value) => {
            let Some(value) = value.take() else {
                return Task::none();
            };
            let task = super::receiver_update(state, value.message);
            let ready=state.domains.ui.state.companion_receiver.as_ref().is_some_and(|r|r.status()==crate::domains::companion_receiver::runtime::RuntimeStatus::Ready);
            let next = match value.owner {
                Owner::Ordinary => ordinary::connected::ack_returned(
                    state,
                    value.command,
                    ready,
                ),
                Owner::Finite => channels::connected_ack_returned(
                    state,
                    value.command,
                    ready,
                ),
                Owner::Personal => {
                    channels::personal_playback::connected_ack_returned(
                        state,
                        value.command,
                        ready,
                    )
                }
            };
            Task::batch([task, next, super::pump(state)])
        }
    }
}

/// A single original native return stays on its existing SDK owner while busy.
pub(crate) fn defer_eof(
    state: &mut State,
    eof: NativeEofBoundary,
    context: Option<PlaybackContext>,
) {
    use ferrex_player_playback::companion_receiver::ReceiverPlaybackContext;
    match &eof.readback().binding.context {
        ReceiverPlaybackContext::Ordinary(_) => {
            state.ordinary_playback.connected_eof = Some(DeferredEof {
                native: eof,
                context,
            })
        }
        ReceiverPlaybackContext::FiniteChannel(_) => {
            state.domains.ui.state.channels.connected_eof = Some(DeferredEof {
                native: eof,
                context,
            })
        }
        ReceiverPlaybackContext::PersonalChannel(_) => state
            .domains
            .ui
            .state
            .channels
            .personal_playback
            .defer_connected_eof(DeferredEof {
                native: eof,
                context,
            }),
    }
}
pub(crate) fn context_for(
    value: &IdentifiedObservation,
) -> Option<PlaybackContext> {
    Some(match value {
        IdentifiedObservation::Ordinary { request } => {
            PlaybackContext::Ordinary {
                binding: request.binding.clone(),
            }
        }
        IdentifiedObservation::FiniteChannel { request } => {
            let ticket = match &request.command {
                ChannelCommand::Checkpoint { observation } => {
                    observation.ticket.clone()
                }
                ChannelCommand::Advance { ticket, .. } => ticket.clone(),
                _ => return None,
            };
            PlaybackContext::FiniteChannel {
                mode_revision: request.expected_mode_revision,
                session_revision: request.expected_session_revision?,
                ticket,
            }
        }
        IdentifiedObservation::PersonalChannel { request } => {
            let ticket = match &request.command {
                PersonalChannelCommand::Checkpoint { observation } => {
                    observation.ticket.clone()
                }
                PersonalChannelCommand::CompleteItem { ticket, .. }
                | PersonalChannelCommand::SkipTurn { ticket, .. } => {
                    ticket.clone()
                }
                _ => return None,
            };
            PlaybackContext::PersonalChannel {
                mode_revision: request.expected_mode_revision,
                session_revision: request.expected_session_revision?,
                ticket,
            }
        }
    })
}
pub(crate) fn retain_accepted(slot: &mut Option<Boundary>, value: Accepted) {
    if slot.is_none() {
        if let Some(context) = context_for(&value.observation) {
            let mut b = Boundary::new(value.purpose, context);
            b.historical = true;
            b.observation = Some(value.observation.clone());
            b.bytes = value.bytes.clone();
            *slot = Some(b);
        }
    }
    if let Some(b) = slot {
        if b.matches(&value) && b.accepted.is_none() {
            b.accepted = Some(value);
            b.submit = true;
            b.ack_submitted = false;
            b.request_ack();
        } else {
            b.held_accepted = Some(value);
        }
    }
}
pub(crate) fn retain_delegate(
    slot: &mut Option<Boundary>,
    value: NormalEofDelegation,
) {
    if slot.is_none() {
        if let Some(context) = context_for(value.eof()) {
            let mut b = Boundary::new(Purpose::Eof, context);
            b.observation = Some(value.eof().clone());
            b.bytes = value.normal_request_bytes().to_vec();
            *slot = Some(b);
        }
    }
    if let Some(b) = slot {
        if b.observation.as_ref() == Some(value.eof())
            && b.bytes == value.normal_request_bytes()
            && b.delegate.is_none()
        {
            b.original_scope = Some(value.scope().clone());
            b.delegate = Some(value);
            b.submit = true;
            b.request_ack();
        } else {
            b.held_delegate = Some(value);
        }
    }
}
pub(crate) fn capacity(slot: &Option<Boundary>) -> bool {
    slot.as_ref().is_none_or(|b| {
        b.accepted.is_none()
            && b.delegate.is_none()
            && b.held_accepted.is_none()
            && b.held_delegate.is_none()
            && !b.ack_submitted
    })
}

pub(crate) fn continuation_current(
    state: &mut State,
    fence: Option<(
        ferrex_player_playback::companion_receiver::NativeBinding,
        ferrex_player_playback::companion_receiver::NativeOwnerIdentity,
        Scope,
    )>,
) -> bool {
    let Some((native, owner, scope)) = fence else {
        return false;
    };
    scope_current(state,&scope) && state.domains.player.state.native_owner_identity()==Some(owner)
        &&state.domains.player.state.companion_readback().is_ok_and(|current|native.admits_current(&current.binding)&&current.snapshot.state==ferrex_player_playback::contract::PlaybackState::Ended&&current.snapshot.end_reason==Some(ferrex_player_playback::contract::EndReason::Eof))
}

pub(crate) fn finish(
    state: &mut State,
    result: crate::common::messages::DomainUpdateResult,
) -> Task<DomainMessage> {
    let mut tasks = vec![result.task];
    for event in result.events {
        tasks.push(crate::common::messages::cross_domain::handle_event(
            state, event,
        ));
    }
    Task::batch(tasks)
}

pub(crate) fn deferred_context(
    state: &State,
    eof: &DeferredEof,
) -> Option<PlaybackContext> {
    if !state.domains.player.state.admits_companion_eof(&eof.native) {
        return None;
    }
    eof.context
        .clone()
        .or_else(|| inputs(state).0)
        .filter(|context| eof_context_matches(&eof.native, context))
}
