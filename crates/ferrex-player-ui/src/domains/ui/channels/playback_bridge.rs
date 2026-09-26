//! Composition seam: engine identity survives until authoritative command dispatch.
use super::*;
use ferrex_core::player_prelude::{EpisodeLike, Media, MovieLike};
use ferrex_player_playback::channel_mode as engine;

fn wire(ticket: engine::ChannelPlaybackTicket) -> ChannelPlaybackTicket {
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
pub(super) fn switch(
    state: &mut State,
    channel_id: Uuid,
) -> Task<DomainMessage> {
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
    let Some(ticket) = active_ticket(state) else {
        return Task::none();
    };
    let observation = confirmed(state, &ticket);
    pause_engine(state);
    send_command(
        state,
        ChannelCommand::Advance {
            ticket,
            observation,
            reason: ChannelAdvanceReason::UserSkip,
        },
    )
}
pub(super) fn exit(state: &mut State) -> Task<DomainMessage> {
    let observation =
        active_ticket(state).and_then(|ticket| confirmed(state, &ticket));
    pause_engine(state);
    send_command(state, ChannelCommand::Exit { observation })
}
pub(super) fn pause_engine(state: &mut State) {
    ferrex_player_playback::update::suspend_channel_control(
        &mut state.domains.player.state,
    );
}
pub(super) fn command(
    state: &mut State,
    command: engine::ChannelCommand,
) -> Task<DomainMessage> {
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
            if active_ticket(state).as_ref() != Some(&ticket) {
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
        engine::ChannelCommand::Skip { ticket } => {
            let ticket = wire(ticket);
            if active_ticket(state).as_ref() != Some(&ticket) {
                return Task::none();
            }
            ChannelCommand::Advance {
                observation: confirmed(state, &ticket),
                ticket,
                reason: ChannelAdvanceReason::UserSkip,
            }
        }
        engine::ChannelCommand::Pause { ticket } => {
            let ticket = wire(ticket);
            if active_ticket(state).as_ref() != Some(&ticket) {
                return Task::none();
            }
            let Some(observation) = confirmed(state, &ticket) else {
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
        engine::ChannelCommand::Exit { ticket } => {
            let ticket = wire(ticket);
            if active_ticket(state).as_ref() != Some(&ticket) {
                return Task::none();
            }
            ChannelCommand::Exit {
                observation: confirmed(state, &ticket),
            }
        }
    };
    if !matches!(&command, ChannelCommand::Checkpoint { .. }) {
        pause_engine(state);
    }
    send_command(state, command)
}
pub(super) fn deliver(state: &mut State) -> Task<DomainMessage> {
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
pub(super) fn play_acknowledged(
    state: &mut State,
    ticket: ChannelPlaybackTicket,
) -> DomainUpdateResult {
    if active_ticket(state).as_ref() != Some(&ticket) {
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
            "This item is unavailable locally. Retry or choose Next item."
                .into(),
        );
        DomainUpdateResult::task(send_command(
            state,
            ChannelCommand::LoadFailed { ticket },
        ))
    }
}
pub(crate) fn defer_ordinary(
    state: &mut State,
    message: super::super::playback_ui::PlaybackMessage,
) -> DomainUpdateResult {
    state.domains.ui.state.channels.pending_ordinary_play = Some(message);
    DomainUpdateResult::task(exit(state))
}
pub(super) fn after_ack(state: &mut State) -> Task<DomainMessage> {
    if state
        .domains
        .ui
        .state
        .channels
        .mode
        .mode
        .active_channel_id
        .is_none()
    {
        if let Some(message) =
            state.domains.ui.state.channels.pending_ordinary_play.take()
        {
            return Task::done(DomainMessage::Ui(
                ChannelsMessage::Scoped(
                    state.domains.ui.state.channels.epoch,
                    Box::new(ChannelsMessage::PlayOrdinary(message)),
                )
                .into(),
            ));
        }
    }
    deliver(state)
}
