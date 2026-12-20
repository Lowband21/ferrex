//! Device-local channel operations used by the live remote adapter. No ticket crosses the link.
use super::*;
#[derive(Debug, Clone, Default)]
pub(crate) struct Operation {
    pub id: Uuid,
    pub channel: Uuid,
    pub personal: bool,
    pub exiting: bool,
    pub start_paused: bool,
    pub settled: bool,
    pub cancelled: bool,
    pub submitted: bool,
    pub cleanup_id: Option<Uuid>,
    pub cleanup_settled: bool,
    pub(super) cleanup_receipt: Option<CleanupReceipt>,
    pub directive_id: Option<Uuid>,
    pub(super) receipt: Option<Ownership>,
    pub(super) original: Option<Cleanup>,
    pub(super) original_sending: bool,
    pub(super) original_uncertain: bool,
    pub(super) replay_requested: bool,
    pub(super) no_effect: bool,
    pub(super) failure: Option<String>,
    pub(super) cleanup: Option<Cleanup>,
    pub(super) cleanup_sending: bool,
    pub(super) cleanup_uncertain: bool,
    pub(super) superseded: bool,
    pub(super) metadata_pending: std::cell::Cell<bool>,
    pub(super) native_pending: std::cell::Cell<bool>,
    pub(super) native_attempt: Option<u64>,
    pub(super) receipt_observed: std::cell::Cell<bool>,
    pub(super) cleanup_history: Vec<Cleanup>,
    pub(super) cleanup_context: Option<Ownership>,
    pub(super) source_continuation:
        Option<playback_bridge::personal::SourceContinuation>,
}
#[derive(Debug, Clone)]
pub(super) struct Ownership {
    mode: ChannelMode,
    session_revision: Option<u64>,
}
#[derive(Debug, Clone)]
pub(super) enum Cleanup {
    Finite(ChannelCommandRequest),
    Personal(
        ferrex_player_api::channels::PersonalChannelApi,
        ferrex_player_api::channels::PreparedPersonal<
            NegotiatedChannelCommandResponse,
        >,
    ),
}
#[derive(Debug, Clone)]
pub(super) struct CleanupReceipt {
    mode: ChannelMode,
    release_revision: u64,
    released: bool,
}
/// Factual settlement of the original ID, independent of the cached remote Err.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CancellationStatus {
    Pending,
    NoEffect,
    Released,
    Superseded,
    Failed(String),
}
fn cleanup_superseded(op: &Operation, current: &ChannelMode) -> bool {
    op.cleanup_receipt.as_ref().is_some_and(|receipt| {
        let newest = if current.revision >= receipt.mode.revision {
            current
        } else {
            &receipt.mode
        };
        newest.revision >= receipt.release_revision
            && newest.active_channel_id.is_some()
    })
}
fn operation(channels: &ChannelsState, id: Uuid) -> Option<&Operation> {
    channels
        .remote_operation
        .as_ref()
        .filter(|op| op.id == id)
        .or_else(|| channels.retained_remote_operations.get(&id))
}
fn operation_mut(
    channels: &mut ChannelsState,
    id: Uuid,
) -> Option<&mut Operation> {
    if channels
        .remote_operation
        .as_ref()
        .is_some_and(|op| op.id == id)
    {
        channels.remote_operation.as_mut()
    } else {
        channels.retained_remote_operations.get_mut(&id)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChannelRemoteStatus {
    Pending,
    Exited,
    Playing,
    Paused,
}
#[derive(Debug, Clone)]
pub(crate) enum Message {
    CleanupCompleted {
        original_id: Uuid,
        response: ferrex_player_api::channels::PersonalResult<CleanupReceipt>,
    },
    CleanupRead {
        original_id: Uuid,
        response: ferrex_player_api::channels::PersonalResult<
            NegotiatedChannelModeResponse,
        >,
    },
    QueueContext {
        target: QueueTarget,
        response: ferrex_player_api::channels::PersonalResult<(
            ChannelDocument,
            ChannelSessionDocument,
        )>,
    },
    Context {
        id: Uuid,
        response:
            Result<(ChannelModeResponse, Vec<ChannelDefinition>, Uuid), String>,
    },
}
pub(crate) fn queue_session(state: &State) -> Option<ChannelSessionDocument> {
    if let Some(ticket) = playback_bridge::personal::retained_ticket(state) {
        return state
            .domains
            .ui
            .state
            .channels
            .personal_playback
            .queue_session(ticket.ticket.channel_id)
            .map(ChannelSessionDocument::Personal);
    }
    let engine::PlaybackContext::Channel(ticket) =
        &state.domains.player.state.playback_context
    else {
        return None;
    };
    state
        .domains
        .ui
        .state
        .channels
        .mode
        .sessions
        .iter()
        .find(|s| s.id == ticket.session_id)
        .cloned()
        .map(ChannelSessionDocument::Finite)
}
pub(crate) fn descriptor(state: &State) -> Option<(Uuid, bool, String)> {
    let session = queue_session(state)?;
    let (id, personal) = match session {
        ChannelSessionDocument::Finite(s) => (s.channel_id, false),
        ChannelSessionDocument::Personal(s) => (s.channel_id, true),
    };
    let channels = &state.domains.ui.state.channels;
    let title = if personal {
        channels.personal_playback.definition(id).map(|d| d.title)
    } else {
        channels
            .definitions
            .iter()
            .find(|d| d.id == id)
            .map(|d| d.preview.request.title.clone())
    }
    .unwrap_or_else(|| "Channel".into());
    Some((id, personal, title))
}
pub(crate) fn prepare_native(
    state: &mut State,
    ticket: &ChannelPlaybackTicket,
) {
    let channels = &state.domains.ui.state.channels;
    state.domains.player.state.start_paused = channels
        .remote_operation
        .iter()
        .chain(channels.retained_remote_operations.values())
        .any(|op| {
            !op.cancelled
                && !op.exiting
                && op.directive_id == Some(ticket.directive_id)
                && op.start_paused
        });
}
pub(super) fn submitted(channels: &mut ChannelsState, id: Uuid) {
    let original = channels
        .commands
        .pending
        .as_ref()
        .filter(|r| r.command_id == id)
        .map(|r| Cleanup::Finite(r.clone()))
        .or_else(|| {
            channels
                .personal_runtime
                .as_ref()
                .and_then(|runtime| runtime.retained_request(id))
                .map(|(api, prepared)| Cleanup::Personal(api, prepared))
        });
    if let Some(op) = operation_mut(channels, id) {
        op.submitted = true;
        op.original_sending = true;
        if op.original.is_none() {
            op.original = original;
        }
    }
}
/// Factual personal receipt admission can precede metadata hydration. The saved
/// immutable request validates it even after the visible controller was replaced.
pub(super) fn observe_personal(
    channels: &mut ChannelsState,
    id: Uuid,
    response: &PersonalChannelCommandResponse,
) {
    let Some(op) = operation(channels, id) else {
        return;
    };
    let Some(Cleanup::Personal(_, prepared)) = &op.original else {
        return;
    };
    let Ok(request) = serde_json::from_slice::<PersonalChannelCommandRequest>(
        prepared.body(),
    ) else {
        return;
    };
    let mut port =
        ferrex_player_api::channels::PersonalChannelCommandPort::default();
    if port.begin(request).is_ok()
        && response.receipt.command_id == id
        && port.acknowledge(response, 0).is_ok_and(|matched| matched)
    {
        accepted_personal(channels, id, response);
    }
}
pub(super) fn accepted_personal(
    channels: &mut ChannelsState,
    id: Uuid,
    response: &PersonalChannelCommandResponse,
) {
    if response.receipt.command_id != id {
        return;
    }
    if response.receipt.mode_revision != response.mode.revision {
        if let Some(op) = operation_mut(channels, id) {
            op.original_sending = false;
            if response.receipt.replayed
                && response.mode.revision > response.receipt.mode_revision
            {
                op.settled = true;
                op.superseded = true;
                op.failure = None;
            }
        }
        return;
    }
    accepted(
        channels,
        id,
        &response.mode,
        response.session.as_ref().map(|s| s.revision),
        response.directive.as_ref().map(|t| t.ticket.directive_id),
    );
}
pub(super) fn settled(channels: &mut ChannelsState, id: Uuid) {
    if let Some(op) = operation_mut(channels, id) {
        op.settled = true;
    }
}
pub(super) fn accepted(
    channels: &mut ChannelsState,
    id: Uuid,
    mode: &ChannelMode,
    session_revision: Option<u64>,
    directive: Option<Uuid>,
) {
    if let Some(op) = operation_mut(channels, id) {
        op.settled = true;
        op.original_sending = false;
        op.failure = None;
        op.directive_id = directive;
        op.native_pending.set(directive.is_some() && !op.cancelled);
        op.receipt = Some(Ownership {
            mode: mode.clone(),
            session_revision,
        });
    }
}
pub(super) fn failed(
    channels: &mut ChannelsState,
    id: Uuid,
    error: &ferrex_player_api::channels::PersonalChannelError,
    retained: bool,
) {
    if let Some(op) = operation_mut(channels, id) {
        op.original_sending = false;
        op.original_uncertain |= error.delivery
            == ferrex_player_api::channels::PersonalDelivery::Uncertain;
        op.failure = Some(error.to_string());
        if !retained && !op.original_uncertain {
            op.no_effect = true;
        }
    }
}

fn begin(
    state: &mut State,
    channel: Uuid,
    personal: bool,
    exiting: bool,
    start_paused: bool,
    id: Uuid,
) -> Task<DomainMessage> {
    if operation(&state.domains.ui.state.channels, id).is_some() {
        return Task::none();
    }
    // A different explicit remote action also supersedes an older source's native intent.
    independent_input(state);
    let source = if exiting
        && matches!(&state.domains.player.state.playback_context,
        engine::PlaybackContext::Channel(ticket) if ticket.channel_id == channel)
    {
        playback_bridge::personal::SourceContinuation::capture(state)
    } else {
        None
    };
    let channels = &mut state.domains.ui.state.channels;
    // Never evict a cancellation while HTTP or metadata callbacks may still exist.
    // Overflow refuses a new remote action; independent local playback remains available.
    retire_observed(channels);
    if channels.retained_remote_operations.len() >= 64 {
        channels.error = Some("Too many unresolved channel actions. Resolve them before another move.".into());
        return Task::none();
    }
    if let Some(previous) = channels.remote_operation.take() {
        channels
            .retained_remote_operations
            .insert(previous.id, previous);
        retire_observed(channels);
    }
    channels.remote_operation = Some(Operation {
        id,
        channel,
        personal,
        exiting,
        start_paused,
        settled: false,
        cancelled: false,
        source_continuation: source,
        ..Default::default()
    });
    if personal {
        let Some(authority) =
            state.domains.ui.state.channels.personal.authority.clone()
        else {
            state.domains.ui.state.channels.error =
                Some("Channel authority is unavailable.".into());
            return Task::none();
        };
        let work = personal_playback::control_with_origin(
            state,
            authority,
            id,
            if exiting {
                authoring::personal::PlaybackIntent::Exit(channel)
            } else {
                authoring::personal::PlaybackIntent::Resume(channel)
            },
            true,
        );
        arm_source(state, id);
        return work;
    }
    arm_source(state, id);
    let api = state.api_service.clone();
    let auth = state.domains.auth.state.auth_service.clone();
    task(
        state.domains.ui.state.channels.epoch,
        async move {
            let mode = api.channel_mode().await.map_err(|e| e.to_string())?;
            let definitions =
                api.list_channels().await.map_err(|e| e.to_string())?;
            let device =
                auth.current_device_id().await.map_err(|e| e.to_string())?;
            Ok((mode, definitions, device))
        },
        move |response| {
            ChannelsMessage::RemotePlayback(Message::Context { id, response })
        },
    )
}
pub(crate) fn exit(
    state: &mut State,
    channel_id: Uuid,
    command_id: Uuid,
) -> Task<DomainMessage> {
    let personal = descriptor(state)
        .is_some_and(|(id, personal, _)| id == channel_id && personal);
    begin(state, channel_id, personal, true, false, command_id)
}
pub(crate) fn resume(
    state: &mut State,
    channel_id: Uuid,
    personal: bool,
    start_paused: bool,
    command_id: Uuid,
) -> Task<DomainMessage> {
    begin(state, channel_id, personal, false, start_paused, command_id)
}
pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> Task<DomainMessage> {
    let (id, response) = match message {
        Message::CleanupCompleted {
            original_id,
            mut response,
        } => {
            let channels = &mut state.domains.ui.state.channels;
            let current_mode =
                personal_playback::authoritative_mode(channels).clone();
            let Some(op) = operation_mut(channels, original_id) else {
                return Task::none();
            };
            op.cleanup_sending = false;
            ferrex_player_api::channels::retain_delivery_history(
                &mut response,
                &mut op.cleanup_uncertain,
            );
            match response {
                Ok(receipt)
                    if receipt.released
                        && op
                            .cleanup_context
                            .as_ref()
                            .or(op.receipt.as_ref())
                            .is_some_and(|original| {
                                receipt.release_revision
                                    > original.mode.revision
                            }) =>
                {
                    let mode = receipt.mode.clone();
                    op.cleanup_settled = true;
                    op.cleanup_receipt = Some(receipt);
                    // The receipt proves the historical release. A current active
                    // owner is a separate fact and never grants source restoration.
                    if cleanup_superseded(op, &current_mode) {
                        op.superseded = true;
                    }
                    op.failure = None;
                    if mode.revision >= channels.mode.mode.revision {
                        channels.mode.mode = mode;
                    }
                    return Task::none();
                }
                Ok(_) => {
                    op.failure = Some(
                        "Channel cleanup did not release ownership.".into(),
                    );
                    return Task::none();
                }
                Err(error) => {
                    op.failure = Some(error.to_string());
                }
            }
            // The original acquisition is settled. This read can prove only a newer
            // active owner; an empty read never substitutes for a cleanup receipt.
            let api = channels.personal_playback.api();
            let finite = state.api_service.clone();
            let epoch = channels.epoch;
            return task(
                epoch,
                async move {
                    if let Some(api) = api {
                        api.mode().await
                    } else {
                        finite.channel_mode().await.map(|r| NegotiatedChannelModeResponse { mode: r.mode,
                            sessions: r.sessions.into_iter().map(ChannelSessionDocument::Finite).collect() }).map_err(|e|
                    ferrex_player_api::channels::PersonalChannelError::from_http(e.into(), false))
                    }
                },
                move |response| {
                    ChannelsMessage::RemotePlayback(Message::CleanupRead {
                        original_id,
                        response,
                    })
                },
            );
        }
        Message::CleanupRead {
            original_id,
            response,
        } => {
            let Ok(response) = response else {
                return Task::none();
            };
            let mode = response.mode;
            let channels = &mut state.domains.ui.state.channels;
            let Some(op) = operation_mut(channels, original_id) else {
                return Task::none();
            };
            let Some(receipt) =
                op.cleanup_context.as_ref().or(op.receipt.as_ref())
            else {
                return Task::none();
            };
            let same_owner = mode.active_channel_id == Some(op.channel)
                && mode.device_id == receipt.mode.device_id
                && mode.generation == receipt.mode.generation;
            let session_revision =
                response.sessions.iter().find_map(|session| match session {
                    ChannelSessionDocument::Finite(s)
                        if !op.personal && s.channel_id == op.channel =>
                    {
                        Some(s.revision)
                    }
                    ChannelSessionDocument::Personal(s)
                        if op.personal && s.channel_id == op.channel =>
                    {
                        Some(s.revision)
                    }
                    _ => None,
                });
            let mut retry = false;
            if mode.active_channel_id.is_some()
                && mode.revision > receipt.mode.revision
                && !same_owner
            {
                op.superseded = true;
            } else if same_owner
                && !op.cleanup_uncertain
                && mode.revision > receipt.mode.revision
                && session_revision.is_some_and(|revision| {
                    receipt.session_revision.is_none_or(|old| revision >= old)
                })
            {
                // The old cleanup is positively rejected. Keep its exact bytes/ID;
                // the new request is correlated to the same acknowledged owner generation.
                if let Some(old) = op.cleanup.take() {
                    op.cleanup_history.push(old);
                }
                op.cleanup_id = Some(Uuid::new_v4());
                op.cleanup_context = Some(Ownership {
                    mode: mode.clone(),
                    session_revision,
                });
                op.failure = None;
                retry = true;
            }
            if mode.revision >= channels.mode.mode.revision {
                channels.mode.mode = mode;
            }
            return if retry {
                cleanup_one(state, original_id)
            } else {
                Task::none()
            };
        }
        Message::QueueContext { target, response } => {
            let channels = &mut state.domains.ui.state.channels;
            let channel = target.channel;
            channels.queue_reads.remove(&channel);
            if channels.queue_ready == Some(target) {
                channels.queue_ready = None;
            }
            match response {
                Ok((
                    ChannelDocument::Personal(definition),
                    ChannelSessionDocument::Personal(session),
                )) if definition.id == channel
                    && session.channel_id == channel =>
                {
                    channels
                        .personal_playback
                        .retain_queue(definition, session);
                    channels.queue_ready = Some(target);
                }
                Ok((
                    ChannelDocument::Finite(definition),
                    ChannelSessionDocument::Finite(session),
                )) if definition.id == channel
                    && session.channel_id == channel =>
                {
                    channels.queue_ready = Some(target);
                    channels.definitions.retain(|old| {
                        old.id != channel || old.revision > definition.revision
                    });
                    if !channels.definitions.iter().any(|old| old.id == channel)
                    {
                        channels.definitions.push(definition);
                    }
                    if channels.mode.sessions.iter().all(|old| {
                        old.channel_id != channel
                            || old.revision <= session.revision
                    }) {
                        channels
                            .mode
                            .sessions
                            .retain(|old| old.channel_id != channel);
                        channels.mode.sessions.push(session);
                    }
                }
                Err(error) => log::warn!(
                    "Channel queue read failed: code={:?} status={:?}",
                    error.code,
                    error.status
                ),
                _ => {
                    log::warn!("Channel queue response has mismatched identity")
                }
            }
            return Task::none();
        }
        Message::Context { id, response } => (id, response),
    };
    let Some(op) = operation(&state.domains.ui.state.channels, id)
        .cloned()
        .filter(|op| !op.cancelled)
    else {
        return Task::none();
    };
    let (mode, definitions, device) = match response {
        Ok(context) => context,
        Err(error) => {
            state.domains.ui.state.channels.error = Some(error);
            return Task::none();
        }
    };
    if mode.mode.revision < state.domains.ui.state.channels.mode.mode.revision {
        state.domains.ui.state.channels.error =
            Some("Channel state changed. Retry the move.".into());
        return Task::none();
    }
    let observation = playback_bridge::outgoing_observation(state);
    let channels = &mut state.domains.ui.state.channels;
    channels.mode = mode;
    channels.definitions = definitions;
    channels.device_id = device;
    let command = if op.exiting {
        ChannelCommand::Exit { observation }
    } else {
        ChannelCommand::Resume {
            channel_id: op.channel,
        }
    };
    send_command_with_id(state, command, Some(id))
}
pub(crate) fn status(
    state: &State,
    channel: Uuid,
) -> Result<ChannelRemoteStatus, String> {
    let id = state
        .domains
        .ui
        .state
        .channels
        .remote_operation
        .as_ref()
        .filter(|op| op.channel == channel)
        .ok_or("This channel action is no longer current.")?
        .id;
    status_for_command(state, channel, id)
}
pub(crate) fn cancellation_status(
    state: &State,
    channel: Uuid,
    id: Uuid,
) -> CancellationStatus {
    let Some(op) = operation(&state.domains.ui.state.channels, id)
        .filter(|op| op.channel == channel)
    else {
        return CancellationStatus::Failed(
            "This channel action is no longer retained.".into(),
        );
    };
    if !op.cancelled {
        return CancellationStatus::Pending;
    }
    if !op.submitted || op.no_effect {
        op.receipt_observed.set(true);
        return CancellationStatus::NoEffect;
    }
    if op.superseded
        || cleanup_superseded(
            op,
            personal_playback::authoritative_mode(
                &state.domains.ui.state.channels,
            ),
        )
    {
        op.receipt_observed.set(true);
        return CancellationStatus::Superseded;
    }
    if op.cleanup_settled
        || op.exiting
            && op
                .receipt
                .as_ref()
                .is_some_and(|r| r.mode.active_channel_id.is_none())
    {
        op.receipt_observed.set(true);
        return CancellationStatus::Released;
    }
    if !op.settled || op.cleanup_sending || op.cleanup_uncertain {
        return CancellationStatus::Pending;
    }
    if let Some(error) = &op.failure {
        return CancellationStatus::Failed(error.clone());
    }
    CancellationStatus::Pending
}
pub(crate) fn status_for_command(
    state: &State,
    channel: Uuid,
    id: Uuid,
) -> Result<ChannelRemoteStatus, String> {
    let channels = &state.domains.ui.state.channels;
    let op = operation(channels, id)
        .filter(|op| op.channel == channel)
        .ok_or("This channel action is no longer retained.")?;
    if op.cancelled {
        return match cancellation_status(state, channel, id) {
            CancellationStatus::NoEffect | CancellationStatus::Released => {
                Ok(ChannelRemoteStatus::Exited)
            }
            CancellationStatus::Pending => Ok(ChannelRemoteStatus::Pending),
            CancellationStatus::Superseded => {
                Err("A newer channel action superseded this move.".into())
            }
            CancellationStatus::Failed(error) => Err(error),
        };
    }
    if let Some(error) = &op.failure {
        return Err(error.clone());
    }
    if !op.settled {
        return Ok(ChannelRemoteStatus::Pending);
    }
    if op.exiting {
        return if op
            .receipt
            .as_ref()
            .is_some_and(|r| r.mode.active_channel_id.is_none())
        {
            op.receipt_observed.set(true);
            op.native_pending.set(false);
            Ok(ChannelRemoteStatus::Exited)
        } else {
            Err("Channel Exit did not release ownership.".into())
        };
    }
    // A pending/hydrating ticket plus an older Playing snapshot is not native
    // readiness for this acquisition. Require the installed rendering context.
    let player = &state.domains.player.state;
    if player.channel_suspended {
        return Ok(ChannelRemoteStatus::Pending);
    }
    let engine::PlaybackContext::Channel(ticket) = &player.playback_context
    else {
        return Ok(ChannelRemoteStatus::Pending);
    };
    if ticket.channel_id != channel
        || op.directive_id != Some(ticket.directive_id)
    {
        return Ok(ChannelRemoteStatus::Pending);
    }
    if op.personal
        && !matches!(&player.identified_playback,
        Some(engine::IdentifiedPlaybackBinding::PersonalChannel(installed))
            if installed.ticket.directive_id == ticket.directive_id)
    {
        return Ok(ChannelRemoteStatus::Pending);
    }
    use ferrex_player_playback::contract::PlaybackState;
    match state
        .domains
        .player
        .state
        .playback_snapshot()
        .map(|s| s.state)
    {
        Some(PlaybackState::Playing) => {
            op.receipt_observed.set(true);
            op.native_pending.set(false);
            Ok(ChannelRemoteStatus::Playing)
        }
        Some(PlaybackState::Paused) => {
            op.receipt_observed.set(true);
            op.native_pending.set(false);
            Ok(ChannelRemoteStatus::Paused)
        }
        Some(PlaybackState::Failed | PlaybackState::Terminated) => {
            Err("Channel playback could not start.".into())
        }
        _ => Ok(ChannelRemoteStatus::Pending),
    }
}

use ferrex_player_playback::channel_mode as engine;

/// Playback actions depend on the retained channel, never on a mounted board/read error.
pub(crate) fn queue_can_next(state: &State) -> bool {
    let channels = &state.domains.ui.state.channels;
    let player = &state.domains.player.state;
    let engine::PlaybackContext::Channel(ticket) = &player.playback_context
    else {
        return false;
    };
    if player.channel_suspended
        || player.current_media_id != Some(ticket.media_id)
    {
        return false;
    }
    if let Some(active) = playback_bridge::personal::retained_ticket(state) {
        return channels.personal_playback.lineup_available(active)
            && matches!(&player.identified_playback,
                Some(engine::IdentifiedPlaybackBinding::PersonalChannel(bound)) if bound == active)
            && playback_bridge::eof_ticket_matches(ticket, &active.ticket)
            && channels
                .personal_playback
                .session(active.ticket.channel_id)
                .is_some_and(|session| {
                    session.current_turn.is_some()
                        && session.ticket.as_ref() == Some(active)
                });
    }
    // Periodic progress writes shouldn't remove Next or close a confirmation.
    // The existing channel command queue serializes the next observation and
    // user action behind this checkpoint. Other operations still block input.
    let progress = |command: &ChannelCommand| {
        matches!(command,
        ChannelCommand::Checkpoint {observation} if
            playback_bridge::eof_ticket_matches(ticket, &observation.ticket)
            && observation.local_engine_generation == player.playback_generation.get())
    };
    let available = if let Some(request) = &channels.commands.pending {
        channels.busy
            && channels.error.is_none()
            && channels.connected_finite.is_none()
            && channels.refresh_request.is_none()
            && channels.queued_remote_commands.is_empty()
            && progress(&request.command)
            && channels.queued_commands.iter().all(progress)
    } else {
        !channels.busy
    };
    available
        && channels.mode.mode.active_channel_id == Some(ticket.channel_id)
        && channels.mode.sessions.iter().any(|s| {
            s.id == ticket.session_id
                && s.status != ChannelSessionStatus::Exhausted
                && s.ticket.as_ref().is_some_and(|current| {
                    playback_bridge::eof_ticket_matches(ticket, current)
                })
        })
}

/// Cancellation revokes the exact remote continuation before any delayed metadata/native effect.
pub(crate) fn cancel(
    state: &mut State,
    command_id: Uuid,
) -> Task<DomainMessage> {
    if let Some(op) =
        operation_mut(&mut state.domains.ui.state.channels, command_id)
    {
        op.cancelled = true;
        op.replay_requested = true;
        if op.cleanup.is_some() && !op.cleanup_sending {
            op.failure = None;
        }
    }
    let directive = operation(&state.domains.ui.state.channels, command_id)
        .and_then(|op| op.directive_id);
    let player = &mut state.domains.player.state;
    if directive.is_some()
        && matches!(&player.playback_context,
        engine::PlaybackContext::Channel(ticket) if Some(ticket.directive_id) == directive)
    {
        player.stop_native_playback();
        player.begin_playback_attempt();
        player.pending_source_attempt = None;
        player.channel_suspended = true;
        player.clear_external_playback();
    }
    if let Some(op) =
        operation_mut(&mut state.domains.ui.state.channels, command_id)
    {
        if op.native_attempt.is_none() {
            op.native_pending.set(false);
        }
    }
    cleanup(state)
}
/// The original marker and receipt survive visible-operation replacement and D's deadline.
pub(crate) fn cancel_and_exit(
    state: &mut State,
    channel: Uuid,
    original_id: Uuid,
    cleanup_id: Uuid,
) -> Task<DomainMessage> {
    if let Some(op) =
        operation_mut(&mut state.domains.ui.state.channels, original_id)
            .filter(|op| op.channel == channel)
    {
        if op.cleanup_id.is_none() {
            op.cleanup_id = Some(cleanup_id);
        }
    }
    cancel(state, original_id)
}
pub(super) fn cleanup(state: &mut State) -> Task<DomainMessage> {
    let ids: Vec<_> = {
        let channels = &state.domains.ui.state.channels;
        channels
            .remote_operation
            .iter()
            .chain(channels.retained_remote_operations.values())
            .filter(|op| {
                op.cancelled
                    && op.submitted
                    && op.settled
                    && !op.exiting
                    && !op.cleanup_settled
                    && !op.cleanup_sending
                    && !op.superseded
                    && op.failure.is_none()
            })
            .map(|op| op.id)
            .collect()
    };
    let mut tasks: Vec<_> =
        ids.into_iter().map(|id| cleanup_one(state, id)).collect();
    let retries: Vec<_> = {
        let channels = &state.domains.ui.state.channels;
        channels
            .remote_operation
            .iter()
            .chain(channels.retained_remote_operations.values())
            .filter(|op| {
                op.cancelled
                    && op.submitted
                    && !op.settled
                    && !op.no_effect
                    && !op.original_sending
                    && op.replay_requested
                    && op.original.is_some()
            })
            .map(|op| op.id)
            .collect()
    };
    for id in retries {
        tasks.push(replay_original(state, id));
    }
    Task::batch(tasks)
}
fn replay_original(state: &mut State, id: Uuid) -> Task<DomainMessage> {
    let channels = &mut state.domains.ui.state.channels;
    let epoch = channels.epoch;
    let Some(op) = operation_mut(channels, id) else {
        return Task::none();
    };
    let Some(request) = op.original.clone() else {
        return Task::none();
    };
    op.replay_requested = false;
    op.original_sending = true;
    let api = state.api_service.clone();
    match request {
        Cleanup::Finite(request) => task(
            epoch,
            async move {
                api.channel_command(request).await.map_err(|e|
                ferrex_player_api::channels::PersonalChannelError::from_http(e.into(), true))
            },
            move |response| match response {
                Ok(response) => {
                    ChannelsMessage::CommandCompleted(id, Ok(response))
                }
                Err(error) => ChannelsMessage::CommandFailed(id, error),
            },
        ),
        Cleanup::Personal(api, prepared) => task(
            epoch,
            async move { api.execute_personal_command(&prepared).await },
            move |result| {
                ChannelsMessage::PersonalPlayback(
                    personal_playback::Message::Completed(
                        playback_bridge::personal::Completion {
                            command_id: id,
                            result,
                        },
                    ),
                )
            },
        ),
    }
}
fn cleanup_one(state: &mut State, original_id: Uuid) -> Task<DomainMessage> {
    let channels = &mut state.domains.ui.state.channels;
    let current_mode = channels.mode.mode.clone();
    let personal_api = channels.personal_playback.api();
    let epoch = channels.epoch;
    let Some(op) = operation_mut(channels, original_id) else {
        return Task::none();
    };
    let Some(receipt) = op.cleanup_context.as_ref().or(op.receipt.as_ref())
    else {
        return Task::none();
    };
    if receipt.mode.active_channel_id != Some(op.channel) {
        op.superseded = true;
        return Task::none();
    }
    if current_mode.revision > receipt.mode.revision
        && (current_mode.generation != receipt.mode.generation
            || current_mode.device_id != receipt.mode.device_id
            || current_mode.active_channel_id != receipt.mode.active_channel_id)
    {
        op.superseded = true;
        return Task::none();
    }
    let id = *op.cleanup_id.get_or_insert_with(Uuid::new_v4);
    if op.cleanup.is_none() {
        op.cleanup = if op.personal {
            let Some(api) = personal_api else {
                op.failure =
                    Some("Channel cleanup authority is unavailable.".into());
                return Task::none();
            };
            let request = PersonalChannelCommandRequest {
                command_id: id,
                device_id: receipt.mode.device_id.unwrap_or_default(),
                expected_mode_revision: receipt.mode.revision,
                expected_session_revision: receipt.session_revision,
                expected_definition_revision: None,
                command: PersonalChannelCommand::Exit { observation: None },
            };
            match api.prepare_command(&request) {
                Ok(prepared) => Some(Cleanup::Personal(api, prepared)),
                Err(error) => {
                    op.failure = Some(error.to_string());
                    return Task::none();
                }
            }
        } else {
            Some(Cleanup::Finite(ChannelCommandRequest {
                command_id: id,
                device_id: receipt.mode.device_id.unwrap_or_default(),
                expected_mode_revision: receipt.mode.revision,
                expected_session_revision: receipt.session_revision,
                expected_definition_revision: None,
                command: ChannelCommand::Exit { observation: None },
            }))
        };
    }
    op.cleanup_sending = true;
    let request = op.cleanup.clone().unwrap();
    let api = state.api_service.clone();
    task(
        epoch,
        async move {
            let mut uncertain = false;
            let mut result = Err(ferrex_player_api::channels::PersonalChannelError::protocol(ferrex_player_api::channels::PersonalDelivery::NotDispatched));
            for delay in [0, 1, 2, 4] {
                if delay > 0 {
                    tokio::time::sleep(std::time::Duration::from_secs(delay))
                        .await;
                }
                result = match &request {
                Cleanup::Finite(request) => api.channel_command(request.clone()).await.map(|r| CleanupReceipt {
                    release_revision: r.mode.revision, released: r.mode.active_channel_id.is_none(), mode: r.mode })
                    .map_err(|e| ferrex_player_api::channels::PersonalChannelError::from_http(e.into(), true)),
                Cleanup::Personal(api, prepared) => api.execute_personal_command(prepared).await.and_then(|r| {
                    if r.receipt.command_id == id && r.directive.is_none()
                        && (r.receipt.mode_revision == r.mode.revision || r.receipt.replayed && r.receipt.mode_revision < r.mode.revision) {
                        Ok(CleanupReceipt { release_revision: r.receipt.mode_revision,
                            released: r.mode.active_channel_id.is_none() || r.receipt.replayed && r.receipt.mode_revision < r.mode.revision,
                            mode: r.mode }) }
                    else { Err(ferrex_player_api::channels::PersonalChannelError::protocol(ferrex_player_api::channels::PersonalDelivery::Uncertain)) }
                }),
            };
                ferrex_player_api::channels::retain_delivery_history(
                    &mut result,
                    &mut uncertain,
                );
                if result.is_ok() || result.as_ref().err().is_some_and(|e| e.delivery != ferrex_player_api::channels::PersonalDelivery::Uncertain) { break; }
            }
            result
        },
        move |response| {
            ChannelsMessage::RemotePlayback(Message::CleanupCompleted {
                original_id,
                response,
            })
        },
    )
}
fn arm_source(state: &mut State, id: Uuid) {
    let source = operation_mut(&mut state.domains.ui.state.channels, id)
        .and_then(|op| op.source_continuation.take());
    if let Some(mut source) = source {
        source.arm(state);
        if let Some(op) =
            operation_mut(&mut state.domains.ui.state.channels, id)
        {
            op.source_continuation = Some(source);
        }
    }
}
/// Called only by D while its original source continuation/deadline remains applicable.
/// A true result is native command admission, not a fabricated Playing report.
pub(crate) fn restore_no_effect(
    state: &mut State,
    id: Uuid,
) -> playback_bridge::personal::SourceRestoreStatus {
    use playback_bridge::personal::SourceRestoreStatus;
    let Some(op) = operation_mut(&mut state.domains.ui.state.channels, id)
    else {
        return SourceRestoreStatus::NotApplicable;
    };
    if !op.exiting
        || op.original_uncertain
        || !(op.no_effect || !op.submitted && op.cancelled)
    {
        return SourceRestoreStatus::NotApplicable;
    }
    let Some(mut source) = op.source_continuation.take() else {
        return SourceRestoreStatus::NotApplicable;
    };
    let outcome = source.restore(state);
    if let Some(op) = operation_mut(&mut state.domains.ui.state.channels, id) {
        op.source_continuation = Some(source);
    }
    outcome
}

/// New local/receiver input retires only native restoration intent, never HTTP settlement.
pub(super) fn independent_input(state: &mut State) {
    let channels = &mut state.domains.ui.state.channels;
    for op in channels
        .remote_operation
        .iter_mut()
        .chain(channels.retained_remote_operations.values_mut())
    {
        op.source_continuation = None;
    }
}
pub(super) fn receiver_allowed(channels: &ChannelsState, id: Uuid) -> bool {
    operation(channels, id).is_some_and(|op| !op.cancelled && !op.no_effect)
}
pub(super) fn original_retriable(channels: &ChannelsState, id: Uuid) -> bool {
    operation(channels, id).is_none_or(|op| !op.cancelled && !op.no_effect)
}
pub(super) fn native_started(state: &mut State, directive: Uuid) {
    let attempt = state.domains.player.state.pending_source_attempt;
    let channels = &mut state.domains.ui.state.channels;
    for op in channels
        .remote_operation
        .iter_mut()
        .chain(channels.retained_remote_operations.values_mut())
    {
        if op.directive_id == Some(directive) && attempt.is_some() {
            op.native_attempt = attempt;
            op.native_pending.set(true);
        }
    }
}
pub(crate) fn native_completed(channels: &mut ChannelsState, attempt: u64) {
    for op in channels
        .remote_operation
        .iter_mut()
        .chain(channels.retained_remote_operations.values_mut())
    {
        if op.native_attempt == Some(attempt) {
            op.native_pending.set(false);
            op.native_attempt = None;
        }
    }
}
pub(super) fn metadata(
    channels: &mut ChannelsState,
    directive_id: Uuid,
    pending: bool,
) {
    for op in channels
        .remote_operation
        .iter_mut()
        .chain(channels.retained_remote_operations.values_mut())
    {
        if op.directive_id == Some(directive_id) {
            op.metadata_pending.set(pending);
        }
    }
}
fn retire_observed(channels: &mut ChannelsState) {
    channels.retained_remote_operations.retain(|_, op| {
        let terminal = op.no_effect
            || !op.submitted && op.cancelled
            || op.cleanup_settled
            || op.superseded
            || !op.cancelled && op.settled;
        !(terminal
            && op.receipt_observed.get()
            && !op.original_sending
            && !op.cleanup_sending
            && !op.metadata_pending.get()
            && !op.native_pending.get())
    });
}
pub(super) fn cancelled_channels(channels: &ChannelsState, id: Uuid) -> bool {
    operation(channels, id).is_some_and(|op| op.cancelled)
}
pub(super) fn cancelled(state: &State, id: Uuid) -> bool {
    operation(&state.domains.ui.state.channels, id)
        .is_some_and(|op| op.cancelled)
}
pub(super) fn cancelled_ticket(
    state: &State,
    ticket: &ChannelPlaybackTicket,
) -> bool {
    let channels = &state.domains.ui.state.channels;
    channels
        .remote_operation
        .iter()
        .chain(channels.retained_remote_operations.values())
        .any(|op| op.cancelled && op.directive_id == Some(ticket.directive_id))
}

/// Queue metadata follows a particular leader session. The item by itself
/// cannot distinguish an owner change or an occurrence in another channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QueueTarget {
    pub channel: Uuid,
    session: ferrex_remote_core::wire::SessionId,
    owner: ferrex_remote_core::wire::OwnerRev,
    item: Uuid,
    kind: ferrex_remote_core::wire::ChannelKind,
}
impl QueueTarget {
    pub(crate) fn for_session(
        session: &ferrex_remote_core::wire::Session,
    ) -> Option<Self> {
        let channel = session.channel.as_ref()?;
        (session.item.kind == ferrex_remote_core::wire::Kind::Video).then_some(
            Self {
                channel: channel.channel_id,
                session: session.id,
                owner: session.owner_rev,
                item: session.item.id,
                kind: channel.kind,
            },
        )
    }
}

/// The player keeps its own committed document even if a companion read fails.
pub(crate) fn retained_queue_session(
    state: &State,
    target: QueueTarget,
) -> Option<ChannelSessionDocument> {
    let channels = &state.domains.ui.state.channels;
    if channels.queue_ready != Some(target) {
        return None;
    }
    let channel_id = target.channel;
    channels
        .personal_playback
        .queue_session(channel_id)
        .map(ChannelSessionDocument::Personal)
        .or_else(|| {
            channels
                .mode
                .sessions
                .iter()
                .find(|session| session.channel_id == channel_id)
                .cloned()
                .map(ChannelSessionDocument::Finite)
        })
}
pub(crate) fn refresh_queue(
    state: &mut State,
    target: QueueTarget,
    opening: bool,
) -> Task<DomainMessage> {
    let channel_id = target.channel;
    let channels = &mut state.domains.ui.state.channels;
    if opening || channels.queue_ready != Some(target) {
        channels.queue_ready = None;
    }
    if channel_id.is_nil()
        || channels.queue_reads.contains(&channel_id)
        || channels.queue_reads.len() >= 64
    {
        return Task::none();
    }
    let Some(api) = channels.personal_playback.api() else {
        return Task::none();
    };
    channels.queue_reads.insert(channel_id);
    task(
        channels.epoch,
        async move {
            let (definition, session) = futures::try_join!(
                api.definition(channel_id),
                api.session(channel_id)
            )?;
            api.check_current()?;
            Ok((definition, session))
        },
        move |response| {
            ChannelsMessage::RemotePlayback(Message::QueueContext {
                target,
                response,
            })
        },
    )
}

/// D feeds roster display names; they are display-only and gate no action.
pub(crate) fn set_device_names(
    state: &mut State,
    names: impl IntoIterator<Item = (Uuid, String)>,
) {
    state.domains.ui.state.channels.device_names =
        names.into_iter().take(64).collect();
}
pub(super) fn displaced(state: &mut State) -> Task<DomainMessage> {
    let attempt = state.domains.player.state.playback_attempt;
    let personal = state.domains.ui.state.channels.personal_playback.api();
    let finite = state.api_service.clone();
    task(
        state.domains.ui.state.channels.epoch,
        async move {
            if let Some(api) = personal {
                api.mode().await
            } else {
                finite.channel_mode().await.map(|r| NegotiatedChannelModeResponse {
            mode: r.mode, sessions: r.sessions.into_iter().map(ChannelSessionDocument::Finite).collect()
        }).map_err(|e| ferrex_player_api::channels::PersonalChannelError::from_http(e.into(), false))
            }
        },
        move |response| ChannelsMessage::OwnershipRead { attempt, response },
    )
}

/// An error is only a reason to read. The readback, correlated to the captured
/// native attempt, is the authority to stop a displaced renderer.
pub(super) fn reconcile_owner(
    state: &mut State,
    attempt: u64,
    mode: &ChannelMode,
) {
    if attempt != state.domains.player.state.playback_attempt {
        return;
    }
    let channels = &mut state.domains.ui.state.channels;
    if mode.revision < channels.mode.mode.revision {
        return;
    }
    channels.mode.mode = mode.clone();
    let engine::PlaybackContext::Channel(ticket) =
        &state.domains.player.state.playback_context
    else {
        return;
    };
    if mode.active_channel_id != Some(ticket.channel_id)
        || mode.device_id.is_none()
        || mode.device_id == Some(channels.device_id)
        || mode.generation <= ticket.server_generation
    {
        return;
    }
    let device = mode
        .device_id
        .and_then(|id| channels.device_names.get(&id))
        .cloned()
        .unwrap_or_else(|| "another device".into());
    state.domains.player.state.stop_native_playback();
    state.domains.player.state.channel_suspended = true;
    state.domains.player.state.clear_external_playback();
    state.domains.ui.state.view = ViewState::VideoError {
        message: format!("This channel is now playing on {device}."),
    };
}
