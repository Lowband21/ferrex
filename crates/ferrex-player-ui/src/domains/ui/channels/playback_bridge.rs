//! Composition seam: engine identity survives until authoritative command dispatch.
use super::*;
use ferrex_core::player_prelude::{EpisodeLike, Media, MovieLike};
use ferrex_player_playback::channel_mode as engine;

#[path = "personal_playback_bridge.rs"]
pub(crate) mod personal;

pub(super) fn wire(
    ticket: engine::ChannelPlaybackTicket,
) -> ChannelPlaybackTicket {
    ChannelPlaybackTicket {
        directive_id: ticket.directive_id,
        channel_id: ticket.channel_id,
        session_id: ticket.session_id,
        occurrence_id: ticket.occurrence_id,
        server_generation: ticket.server_generation,
        lease_epoch: ticket.lease_epoch,
        media_id: ticket.media_id,
        resume_position_ms: ticket.resume_position_ms,
    }
}
fn engine_ticket(
    ticket: ChannelPlaybackTicket,
) -> engine::ChannelPlaybackTicket {
    engine::ChannelPlaybackTicket {
        directive_id: ticket.directive_id,
        channel_id: ticket.channel_id,
        session_id: ticket.session_id,
        occurrence_id: ticket.occurrence_id,
        server_generation: ticket.server_generation,
        lease_epoch: ticket.lease_epoch,
        media_id: ticket.media_id,
        resume_position_ms: ticket.resume_position_ms,
    }
}
/// Read only an engine-confirmed position associated with this exact ticket.
fn confirmed(
    state: &State,
    ticket: &ChannelPlaybackTicket,
) -> Option<ChannelPlaybackObservation> {
    if !local_ticket_matches(state, ticket) {
        return None;
    }
    let observation =
        ferrex_player_playback::update::confirmed_channel_observation(
            &state.domains.player.state,
        )?;
    if wire(observation.ticket) != *ticket {
        return None;
    }
    Some(ChannelPlaybackObservation {
        ticket: ticket.clone(),
        local_engine_generation: observation.local_engine_generation,
        event_sequence: observation.event_sequence,
        position_ms: observation.position_ms,
        duration_ms: observation.duration_ms,
    })
}
/// Controls carry the completed sample captured before local suspension.
/// Reject malformed bindings instead of downgrading them to an unobserved exit.
fn local_ticket_matches(state: &State, ticket: &ChannelPlaybackTicket) -> bool {
    if personal::retained_ticket(state).is_some() {
        return false;
    }
    matches!(&state.domains.player.state.playback_context,
        engine::PlaybackContext::Channel(current) if wire(current.clone()) == *ticket)
}
fn control_observation(
    state: &State,
    ticket: &ChannelPlaybackTicket,
    observation: Option<engine::ChannelObservation>,
) -> Result<Option<ChannelPlaybackObservation>, ()> {
    if !local_ticket_matches(state, ticket) {
        return Err(());
    }
    observation
        .map(|observation| {
            if observation.local_engine_generation
                != state.domains.player.state.playback_generation.get()
                || wire(observation.ticket) != *ticket
                || observation.kind
                    != engine::ChannelObservationKind::ConfirmedPosition
            {
                return Err(());
            }
            Ok(ChannelPlaybackObservation {
                ticket: ticket.clone(),
                local_engine_generation: observation.local_engine_generation,
                event_sequence: observation.event_sequence,
                position_ms: observation.position_ms,
                duration_ms: observation.duration_ms,
            })
        })
        .transpose()
}
fn active_ticket(state: &State) -> Option<ChannelPlaybackTicket> {
    let channels = &state.domains.ui.state.channels;
    channels
        .mode
        .sessions
        .iter()
        .find(|s| Some(s.channel_id) == channels.mode.mode.active_channel_id)?
        .ticket
        .clone()
}
/// Local decoder identity at submission of an Advance or Exit request. This is not
/// server authority; only the matching accepted response can retire it.
#[derive(Debug, Clone)]
pub(crate) struct TerminalBinding {
    pub command_id: Uuid,
    ticket: ChannelPlaybackTicket,
    engine_generation: u64,
    exiting: bool,
}
pub(super) fn terminal_binding(
    state: &State,
    command: &ChannelCommand,
) -> Option<TerminalBinding> {
    let (ticket, exiting) = match command {
        ChannelCommand::Advance { ticket, .. } => (ticket.clone(), false),
        ChannelCommand::Exit { .. } => (active_ticket(state)?, true),
        _ => return None,
    };
    local_ticket_matches(state, &ticket).then(|| TerminalBinding {
        command_id: Uuid::nil(),
        ticket,
        engine_generation: state.domains.player.state.playback_generation.get(),
        exiting,
    })
}
/// Complete a terminal receipt synchronously before another directive can
/// replace the player. The authoritative session and local decoder must both
/// still identify the submitted occurrence. A late response never closes a
/// newer ordinary or channel player, nor steals a different browsing route.
pub(super) fn retire_completed(
    state: &mut State,
    binding: Option<TerminalBinding>,
) -> DomainUpdateResult {
    let Some(binding) = binding else {
        return DomainUpdateResult::task(Task::none());
    };
    let channels = &state.domains.ui.state.channels;
    let authority_matches = if binding.exiting {
        channels.mode.mode.active_channel_id.is_none()
            && binding.ticket.server_generation.checked_add(1)
                == Some(channels.mode.mode.generation)
    } else {
        channels.mode.mode.active_channel_id == Some(binding.ticket.channel_id)
            && channels.mode.mode.generation == binding.ticket.server_generation
    };
    if !accepts_channel_delivery(channels)
        || !authority_matches
        || !channels.mode.sessions.iter().any(|session| {
            session.id == binding.ticket.session_id
                && session.channel_id == binding.ticket.channel_id
                && session.ticket.is_none()
                && if binding.exiting {
                    session.status != ChannelSessionStatus::Playing
                } else {
                    session.status == ChannelSessionStatus::Exhausted
                        && session.cursor >= session.lineup.entries.len()
                }
        })
        || !local_ticket_matches(state, &binding.ticket)
        || state.domains.player.state.playback_generation.get()
            != binding.engine_generation
    {
        return DomainUpdateResult::task(Task::none());
    }
    let return_to_guide = matches!(
        state.domains.ui.state.view,
        ViewState::Player
            | ViewState::LoadingVideo { .. }
            | ViewState::VideoError { .. }
    );
    let result = crate::domains::player::update::update_player(
        state,
        crate::domains::player::messages::PlayerMessage::ResetAfterStop,
    );
    // The stopped attempt's layer ends; Rust drops it if it is no longer open.
    let layer = crate::domains::ui::shell_ui::navigation::stopped_layer(state);
    crate::domains::ui::shell_ui::navigation::abandon_playback(state, layer);
    if return_to_guide {
        state.domains.ui.state.view = ViewState::Channels;
        state.domains.ui.state.channels.selected =
            Some(binding.ticket.channel_id);
    }
    result
}
/// Recheck unsent queued observations when they are eventually dispatched.
/// An already submitted immutable request is retried through retry_command.
pub(super) fn accepts_observed_command(
    state: &State,
    command: &ChannelCommand,
) -> bool {
    if personal::retained_ticket(state).is_some() {
        return false;
    }
    let observation = match command {
        ChannelCommand::Checkpoint { observation }
        | ChannelCommand::Pause { observation } => Some(observation),
        ChannelCommand::Advance { observation, .. }
        | ChannelCommand::NextItem { observation, .. }
        | ChannelCommand::PreviousItem { observation, .. }
        | ChannelCommand::Switch { observation, .. }
        | ChannelCommand::Exit { observation } => observation.as_ref(),
        _ => None,
    };
    observation.is_none_or(|sample| {
        local_ticket_matches(state, &sample.ticket)
            && sample.local_engine_generation
                == state.domains.player.state.playback_generation.get()
    })
}
pub(super) fn accepts_channel_delivery(channels: &ChannelsState) -> bool {
    !channels.ordinary_selected
}
pub(super) fn outgoing_observation(
    state: &State,
) -> Option<ChannelPlaybackObservation> {
    active_ticket(state).and_then(|ticket| confirmed(state, &ticket))
}
pub(super) fn switch(
    state: &mut State,
    channel_id: Uuid,
) -> Task<DomainMessage> {
    if personal::retained_ticket(state).is_some() {
        return Task::none();
    }
    let observation =
        active_ticket(state).and_then(|ticket| confirmed(state, &ticket));
    pause_engine(state);
    send_command(
        state,
        ChannelCommand::Switch {
            channel_id,
            observation,
        },
    )
}
pub(super) fn next(state: &mut State) -> Task<DomainMessage> {
    if personal::retained_ticket(state).is_some() {
        return Task::none();
    }
    let Some(ticket) = active_ticket(state) else {
        return Task::none();
    };
    let observation = confirmed(state, &ticket);
    skip_with_checkpoint(state, ticket, observation)
}
/// UserSkip itself has no watch effect. Both player Next and guide Next first
/// enqueue the exact observed checkpoint, then Advance behind its receipt.
fn skip_with_checkpoint(
    state: &mut State,
    ticket: ChannelPlaybackTicket,
    observation: Option<ChannelPlaybackObservation>,
) -> Task<DomainMessage> {
    pause_engine(state);
    let checkpoint = observation.as_ref().map_or_else(Task::none, |sample| {
        send_command(
            state,
            ChannelCommand::Checkpoint {
                observation: sample.clone(),
            },
        )
    });
    let advance = send_command(
        state,
        ChannelCommand::Advance {
            ticket,
            observation,
            reason: ChannelAdvanceReason::UserSkip,
        },
    );
    Task::batch([checkpoint, advance])
}
pub(super) fn exit(state: &mut State) -> Task<DomainMessage> {
    if personal::retained_ticket(state).is_some() {
        return Task::none();
    }
    let observation =
        active_ticket(state).and_then(|ticket| confirmed(state, &ticket));
    pause_engine(state);
    send_command(state, ChannelCommand::Exit { observation })
}
pub(super) fn pause_engine(state: &mut State) {
    #[cfg(test)]
    {
        let player = &mut state.domains.player.state;
        if player.video_opt.is_none()
            && !player.channel_suspended
            && matches!(
                player.playback_context,
                engine::PlaybackContext::Channel(_)
            )
        {
            if let Some(port) = state
                .domains
                .ui
                .state
                .channels
                .source_restore_test_port
                .as_mut()
            {
                // Match suspend_channel_control's existing native setter boundary.
                // Its suspension fence is retained even if the setter rejects.
                (port.0)(player, true);
            }
        }
    }
    ferrex_player_playback::update::suspend_channel_control(
        &mut state.domains.player.state,
    );
}
pub(super) fn command(
    state: &mut State,
    command: engine::ChannelCommand,
) -> Task<DomainMessage> {
    if personal::retained_ticket(state).is_some() {
        return Task::none();
    }
    if !accepts_channel_delivery(&state.domains.ui.state.channels) {
        return Task::none();
    }
    if matches!(
        command,
        engine::ChannelCommand::Skip { .. }
            | engine::ChannelCommand::Navigate { .. }
            | engine::ChannelCommand::Pause { .. }
            | engine::ChannelCommand::Resume { .. }
            | engine::ChannelCommand::Exit { .. }
    ) {
        super::remote_playback::independent_input(state);
    }
    let command = match command {
        engine::ChannelCommand::NeedsAttention { ticket, reason } => {
            let ticket = wire(ticket);
            if active_ticket(state).as_ref() != Some(&ticket) {
                return Task::none();
            }
            pause_engine(state);
            state.domains.ui.state.view = ViewState::Channels;
            state.domains.ui.state.channels.selected = Some(ticket.channel_id);
            state.domains.ui.state.channels.runtime_notice = Some(format!(
                "{reason} Resume, skip this item, or exit channels to continue."
            ));
            return Task::none();
        }
        engine::ChannelCommand::Observation(observation) => {
            let ticket = wire(observation.ticket);
            if active_ticket(state).as_ref() != Some(&ticket)
                || !local_ticket_matches(state, &ticket)
                || observation.local_engine_generation
                    != state.domains.player.state.playback_generation.get()
            {
                return Task::none();
            }
            let sample = ChannelPlaybackObservation {
                ticket: ticket.clone(),
                local_engine_generation: observation.local_engine_generation,
                event_sequence: observation.event_sequence,
                position_ms: observation.position_ms,
                duration_ms: observation.duration_ms,
            };
            match observation.kind {
                engine::ChannelObservationKind::ConfirmedPosition => {
                    ChannelCommand::Checkpoint {
                        observation: sample,
                    }
                }
                engine::ChannelObservationKind::Eof => {
                    ChannelCommand::Advance {
                        ticket,
                        reason: ChannelAdvanceReason::Eof,
                        observation: Some(sample),
                    }
                }
                engine::ChannelObservationKind::LoadFailed => {
                    ChannelCommand::LoadFailed { ticket }
                }
            }
        }
        engine::ChannelCommand::Navigate {
            ticket,
            step,
            observation,
        } => {
            let ticket = wire(ticket);
            if active_ticket(state).as_ref() != Some(&ticket) {
                return Task::none();
            }
            let Ok(observation) =
                control_observation(state, &ticket, observation)
            else {
                return Task::none();
            };
            match step {
                engine::ChannelStep::Previous => ChannelCommand::PreviousItem {
                    ticket,
                    observation,
                },
                engine::ChannelStep::Next => ChannelCommand::NextItem {
                    ticket,
                    observation,
                },
            }
        }
        engine::ChannelCommand::Skip {
            ticket,
            observation,
        } => {
            let ticket = wire(ticket);
            if active_ticket(state).as_ref() != Some(&ticket) {
                return Task::none();
            }
            let Ok(observation) =
                control_observation(state, &ticket, observation)
            else {
                return Task::none();
            };
            return skip_with_checkpoint(state, ticket, observation);
        }
        engine::ChannelCommand::Pause {
            ticket,
            observation,
        } => {
            let ticket = wire(ticket);
            if active_ticket(state).as_ref() != Some(&ticket) {
                return Task::none();
            }
            let Ok(observation) =
                control_observation(state, &ticket, observation)
            else {
                return Task::none();
            };
            let Some(observation) = observation else {
                state.domains.ui.state.channels.error = Some(
                    "Waiting for confirmed player position before saving pause"
                        .into(),
                );
                return Task::none();
            };
            ChannelCommand::Pause { observation }
        }
        engine::ChannelCommand::Resume { ticket } => {
            let ticket = wire(ticket);
            if active_ticket(state).as_ref() != Some(&ticket) {
                return Task::none();
            }
            ChannelCommand::Resume {
                channel_id: ticket.channel_id,
            }
        }
        engine::ChannelCommand::Exit {
            ticket,
            observation,
        } => {
            let ticket = wire(ticket);
            if active_ticket(state).as_ref() != Some(&ticket) {
                return Task::none();
            }
            let Ok(observation) =
                control_observation(state, &ticket, observation)
            else {
                return Task::none();
            };
            ChannelCommand::Exit { observation }
        }
    };
    if !matches!(&command, ChannelCommand::Checkpoint { .. }) {
        pause_engine(state);
    }
    send_command(state, command)
}
pub(super) fn deliver(state: &mut State) -> Task<DomainMessage> {
    if personal::retained_ticket(state).is_some() {
        return Task::none();
    }
    if !accepts_channel_delivery(&state.domains.ui.state.channels) {
        return Task::none();
    }
    let Some(ticket) =
        state.domains.ui.state.channels.commands.take_directive()
    else {
        return Task::none();
    };
    Task::done(DomainMessage::Ui(
        ChannelsMessage::Scoped(
            state.domains.ui.state.channels.epoch,
            Box::new(ChannelsMessage::PlayAcknowledged(ticket)),
        )
        .into(),
    ))
}
pub(super) fn current_delivery(
    state: &State,
    ticket: &ChannelPlaybackTicket,
) -> bool {
    personal::retained_ticket(state).is_none()
        && accepts_channel_delivery(&state.domains.ui.state.channels)
        && active_ticket(state).as_ref() == Some(ticket)
        && !state
            .domains
            .player
            .state
            .accepted_channel_directives
            .contains(&ticket.directive_id)
}

pub(super) fn play_library(
    state: &mut State,
    ticket: ChannelPlaybackTicket,
    programme: Option<&super::super::catalog::playback::Programme>,
) -> DomainUpdateResult {
    if !current_delivery(state, &ticket) {
        return DomainUpdateResult::task(Task::none());
    }
    if let Some(programme) = programme
        && let Some(work) = super::super::catalog::playback::start_programme(
            state,
            programme,
            engine_ticket(ticket.clone()),
        )
    {
        return DomainUpdateResult::task(work);
    }
    state.domains.ui.state.channels.error =
        Some("Unable to open this programme. Retry or skip the title.".into());
    DomainUpdateResult::task(send_command(
        state,
        ChannelCommand::LoadFailed { ticket },
    ))
}

pub(super) fn play_acknowledged(
    state: &mut State,
    ticket: ChannelPlaybackTicket,
) -> DomainUpdateResult {
    if personal::retained_ticket(state).is_some()
        || !accepts_channel_delivery(&state.domains.ui.state.channels)
        || active_ticket(state).as_ref() != Some(&ticket)
    {
        return DomainUpdateResult::task(Task::none());
    }
    let media = state
        .domains
        .ui
        .state
        .repo_accessor
        .get(&ticket.media_id)
        .ok()
        .and_then(|media| match media {
            Media::Movie(movie) => Some(movie.file()),
            Media::Episode(episode) => Some(episode.file()),
            _ => None,
        });
    if let Some(media) = media {
        crate::domains::player::update::update_player(
            state,
            crate::domains::player::messages::PlayerMessage::PlayChannelDirective {
                ticket: engine_ticket(ticket),
                media,
            },
        )
    } else {
        state.domains.ui.state.channels.error = Some(
            "This item is unavailable locally. Retry or skip this title."
                .into(),
        );
        DomainUpdateResult::task(send_command(
            state,
            ChannelCommand::LoadFailed { ticket },
        ))
    }
}
pub(super) fn after_ack(state: &mut State) -> Task<DomainMessage> {
    deliver(state)
}

#[cfg(test)]
mod tests;

/// Full finite context comes from its SDK mode/session, not an engine ticket alone.
pub(crate) fn connected_context(
    state: &State,
) -> Option<ferrex_core::api::types::companion::connected::PlaybackContext> {
    if personal::retained_ticket(state).is_some() {
        return None;
    }
    let channels = &state.domains.ui.state.channels;
    if channels.device_id.is_nil()
        || channels.mode.mode.device_id != Some(channels.device_id)
    {
        return None;
    }
    let ticket = active_ticket(state)?;
    if !local_ticket_matches(state, &ticket) {
        return None;
    }
    let session = channels.mode.sessions.iter().find(|s| {
        s.id == ticket.session_id
            && s.channel_id == ticket.channel_id
            && s.ticket.as_ref() == Some(&ticket)
    })?;
    Some(ferrex_core::api::types::companion::connected::PlaybackContext::FiniteChannel{mode_revision:channels.mode.mode.revision,session_revision:session.revision,ticket})
}
pub(crate) fn connected_command(
    context: &ferrex_core::api::types::companion::connected::PlaybackContext,
    generation: u64,
    position: &ferrex_core::api::types::companion::connected::ConfirmedPosition,
    eof: bool,
) -> Option<ChannelCommand> {
    let ferrex_core::api::types::companion::connected::PlaybackContext::FiniteChannel{ticket,..}=context else{return None};
    let observation = ChannelPlaybackObservation {
        ticket: ticket.clone(),
        local_engine_generation: generation,
        event_sequence: position.event_sequence,
        position_ms: position.position_ms,
        duration_ms: position.duration_ms,
    };
    Some(if eof {
        ChannelCommand::Advance {
            ticket: ticket.clone(),
            reason: ChannelAdvanceReason::Eof,
            observation: Some(observation),
        }
    } else {
        ChannelCommand::Checkpoint { observation }
    })
}
/// Re-admit only the same original normal EOF response to the existing port's
/// once-directive delivery path. No new command ID/body or HTTP is created.
pub(crate) fn deliver_connected_directive(
    state: &mut State,
    request: ChannelCommandRequest,
    response: ChannelCommandResponse,
) -> Task<DomainMessage> {
    let channels = &mut state.domains.ui.state.channels;
    if channels.commands.pending.is_some()
        || channels.commands.begin(request.clone()).is_err()
    {
        return Task::none();
    }
    if !channels.commands.acknowledge(request.command_id, &response) {
        return Task::none();
    }
    let Some(ticket) =
        state.domains.ui.state.channels.commands.take_directive()
    else {
        return Task::none();
    };
    let result = play_acknowledged(state, ticket);
    crate::companion_receiver_root::normal::finish(state, result)
}

pub(crate) fn eof_ticket_matches(
    native: &engine::ChannelPlaybackTicket,
    ticket: &ChannelPlaybackTicket,
) -> bool {
    &engine_ticket(ticket.clone()) == native
}
