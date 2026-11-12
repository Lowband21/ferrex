//! Device-local channel operations used by the live remote adapter. No ticket crosses the link.
use super::*;
#[derive(Debug, Clone)]
pub(crate) struct Operation {
    pub id: Uuid,
    pub channel: Uuid,
    pub personal: bool,
    pub exiting: bool,
    pub start_paused: bool,
    pub settled: bool,
    pub cancelled: bool,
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
    QueueContext {
        channel: Uuid,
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
            .session(ticket.ticket.channel_id)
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
pub(crate) fn prepare_native(state: &mut State, channel: Uuid) {
    state.domains.player.state.start_paused = state
        .domains
        .ui
        .state
        .channels
        .remote_operation
        .as_ref()
        .is_some_and(|op| {
            !op.exiting && op.channel == channel && op.start_paused
        });
}
pub(super) fn settled(channels: &mut ChannelsState, id: Uuid) {
    if let Some(op) =
        channels.remote_operation.as_mut().filter(|op| op.id == id)
    {
        op.settled = true;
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
    if state
        .domains
        .ui
        .state
        .channels
        .remote_operation
        .as_ref()
        .is_some_and(|op| op.id == id)
    {
        return Task::none();
    }
    state.domains.ui.state.channels.remote_operation = Some(Operation {
        id,
        channel,
        personal,
        exiting,
        start_paused,
        settled: false,
        cancelled: false,
    });
    if personal {
        let Some(authority) =
            state.domains.ui.state.channels.personal.authority.clone()
        else {
            state.domains.ui.state.channels.error =
                Some("Channel authority is unavailable.".into());
            return Task::none();
        };
        return personal_playback::control(
            state,
            authority,
            id,
            if exiting {
                authoring::personal::PlaybackIntent::Exit(channel)
            } else {
                authoring::personal::PlaybackIntent::Resume(channel)
            },
        );
    }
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
        Message::QueueContext { channel, response } => {
            let channels = &mut state.domains.ui.state.channels;
            channels.queue_reads.remove(&channel);
            match response {
                Ok((
                    ChannelDocument::Personal(definition),
                    ChannelSessionDocument::Personal(session),
                )) if definition.id == channel
                    && session.channel_id == channel =>
                {
                    channels.personal_playback.retain_queue(definition, session)
                }
                Ok((
                    ChannelDocument::Finite(definition),
                    ChannelSessionDocument::Finite(session),
                )) if definition.id == channel
                    && session.channel_id == channel =>
                {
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
    let Some(op) = state
        .domains
        .ui
        .state
        .channels
        .remote_operation
        .clone()
        .filter(|op| op.id == id && !op.cancelled)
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
    channel_id: Uuid,
) -> Result<ChannelRemoteStatus, String> {
    let channels = &state.domains.ui.state.channels;
    let op = channels
        .remote_operation
        .as_ref()
        .filter(|op| op.channel == channel_id)
        .ok_or("This channel action is no longer current.")?;
    if let Some(error) = channels.personal_playback.error.as_ref() {
        if !channels.personal_playback.is_sending() {
            return Err(error.to_string());
        }
    }
    if let Some(error) = channels.error.as_ref() {
        if !channels.busy {
            return Err(error.clone());
        }
    }
    if !op.settled {
        return Ok(ChannelRemoteStatus::Pending);
    }
    if op.exiting {
        return if channels.mode.mode.active_channel_id.is_none() {
            Ok(ChannelRemoteStatus::Exited)
        } else {
            Err("Channel Exit did not release ownership.".into())
        };
    }
    if !descriptor(state).is_some_and(|(id, _, _)| id == channel_id) {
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
        Some(PlaybackState::Playing) => Ok(ChannelRemoteStatus::Playing),
        Some(PlaybackState::Paused) => Ok(ChannelRemoteStatus::Paused),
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
    if playback_bridge::personal::retained_ticket(state).is_some() {
        return !channels.personal_playback.is_sending() && queue_session(state).is_some_and(|session| matches!(session, ChannelSessionDocument::Personal(s) if s.current_turn.is_some()));
    }
    !channels.busy && queue_session(state).is_some_and(|session| matches!(session, ChannelSessionDocument::Finite(s) if s.ticket.is_some() && s.status != ChannelSessionStatus::Exhausted))
}
pub(crate) fn queue_next(state: &mut State) -> Task<DomainMessage> {
    if !queue_can_next(state) {
        return Task::none();
    }
    if playback_bridge::personal::retained_ticket(state).is_some() {
        return personal_playback::update(
            state,
            personal_playback::Message::RecoverControl { skip: true },
        );
    }
    super::update(state, ChannelsMessage::RecoverControl { skip: true }).task
}

/// Cancellation revokes the exact remote continuation before any delayed metadata/native effect.
pub(crate) fn cancel(
    state: &mut State,
    command_id: Uuid,
) -> Task<DomainMessage> {
    let Some(op) = state
        .domains
        .ui
        .state
        .channels
        .remote_operation
        .as_mut()
        .filter(|op| op.id == command_id)
    else {
        return Task::none();
    };
    op.cancelled = true;
    let channel = op.channel;
    let settled = op.settled;
    let personal = op.personal;
    if settled
        && state.domains.ui.state.channels.mode.mode.active_channel_id
            == Some(channel)
    {
        if personal {
            return personal_playback::cancelled_cleanup(state, channel);
        }
        return send_command(state, ChannelCommand::Exit { observation: None });
    }
    Task::none()
}
pub(super) fn cancelled(state: &State, id: Uuid) -> bool {
    state
        .domains
        .ui
        .state
        .channels
        .remote_operation
        .as_ref()
        .is_some_and(|op| op.id == id && op.cancelled)
}
pub(super) fn cancelled_channel(state: &State, channel: Uuid) -> bool {
    state
        .domains
        .ui
        .state
        .channels
        .remote_operation
        .as_ref()
        .is_some_and(|op| op.channel == channel && op.cancelled)
}

/// Read-only queue context for a followed channel; no board or local ticket required.
pub(crate) fn retained_queue_session(
    state: &State,
    channel_id: Uuid,
) -> Option<ChannelSessionDocument> {
    let channels = &state.domains.ui.state.channels;
    channels
        .personal_playback
        .session(channel_id)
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
    channel_id: Uuid,
) -> Task<DomainMessage> {
    let channels = &mut state.domains.ui.state.channels;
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
                channel: channel_id,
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
    state.domains.player.state.stop_native_playback();
    state.domains.ui.state.view = ViewState::VideoError {
        message: "This channel is now playing on another device.".into(),
    };
    let attempt = state.domains.player.state.playback_attempt;
    let Some(api) = state.domains.ui.state.channels.personal_playback.api()
    else {
        return Task::none();
    };
    task(
        state.domains.ui.state.channels.epoch,
        async move { api.mode().await },
        move |response| ChannelsMessage::OwnershipRead { attempt, response },
    )
}
