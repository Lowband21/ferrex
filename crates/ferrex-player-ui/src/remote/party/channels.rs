//! Native channel entry waits for a correlated decision. The publisher
//! samples only an installed channel renderer, never a saved session.
use super::*;
use crate::domains::ui::channels::tuning::Pending;
use ferrex_player_playback::channel_mode::PlaybackContext;

fn supports_channels(state: &State) -> bool {
    state.remote.linked && view(state).channels
}

pub(crate) fn invitation(state: &State) -> bool {
    current(state).is_some_and(|s| s.programme.is_some() && s.live().is_none())
}

pub(crate) fn channel_unavailable(state: &mut State) -> Task<DomainMessage> {
    let problem = view(state).problem;
    let task = open(state);
    state.remote.party.notice = Some(match problem {
        Some(reason) if reason != PartyProblem::Unavailable => {
            view::problem(reason)
        }
        _ => {
            "Can’t start this channel together. Check the server connection, channel access and Sync Play permissions."
        }
    });
    task
}

pub(crate) fn watch_channel(
    state: &mut State,
    channel: Uuid,
    alone: bool,
    pending: Box<Pending>,
) -> Task<DomainMessage> {
    if view(state).joining || !pending.current(state, channel) {
        return Task::none();
    }
    if !alone
        && current(state)
            .and_then(PartySnapshot::live)
            .is_some_and(|c| c.channel == channel)
    {
        return open(state);
    }
    let leave = withdraw(state);
    state.remote.party.tuning = Some(pending);
    Task::batch([
        leave,
        request(state, PartyRequest::WatchChannel { channel, alone }),
    ])
}

pub(super) fn navigate(
    state: &mut State,
    step: LiveNavigation,
) -> Task<DomainMessage> {
    let Some(snapshot) = current(state) else {
        return Task::none();
    };
    if snapshot.order().is_some() {
        let action = match step {
            LiveNavigation::Previous => OrderAction::Previous,
            LiveNavigation::Next => OrderAction::Next,
            LiveNavigation::NextTurn => return open(state),
        };
        return match snapshot.order_step(action) {
            Some(input) if !view(state).reconnecting => {
                orders::navigate(state, input, action)
            }
            _ => open(state),
        };
    }
    let Some(input) = live_channel_command(snapshot, step) else {
        return open(state);
    };
    if snapshot.live().is_some_and(|v| v.playlist.is_some()) {
        if state.remote.party.confirm.is_some() {
            return Task::none();
        }
        let task = if is_open(state) {
            Task::none()
        } else {
            open(state)
        };
        let (question, caller) = if step == LiveNavigation::Previous {
            ("Play the previous track for everyone?", "channel-previous")
        } else {
            ("Play the next track for everyone?", "channel-next")
        };
        confirm(
            state,
            Confirm::Playlist {
                id: Uuid::new_v4(),
                question: question.into(),
                request: input,
            },
            caller,
        );
        return task;
    }
    request(state, input)
}

pub(super) fn has_renderer(state: &State) -> bool {
    matches!(
        &state.domains.player.state.playback_context,
        PlaybackContext::Channel(_)
    )
}

fn sample(state: &State) -> Option<ChannelOutput> {
    let player = &state.domains.player.state;
    let PlaybackContext::Channel(ticket) = &player.playback_context else {
        return None;
    };
    let native = player.playback_snapshot()?;
    if player.channel_suspended
        || player.video_opt.is_none()
        || player.current_media_id != Some(ticket.media_id)
        || player.is_loading_video
        || player.is_resolving_stream_url
        || native.generation != player.playback_generation
        || !matches!(
            native.state,
            Native::Playing | Native::Paused | Native::Buffering
        )
    {
        return None;
    }
    Some(ChannelOutput {
        channel: ticket.channel_id,
        launch: ticket.directive_id,
        target: PartyTarget {
            item: *ticket.media_id.as_uuid(),
            file: player.current_media.as_ref()?.id,
            episode: matches!(ticket.media_id, MediaID::Episode(_)),
        },
        position_us: native.position.as_micros() as u64,
        playing: native.state == Native::Playing,
    })
}

pub(super) fn publish(state: &mut State) {
    if !supports_channels(state)
        || (!state.remote.party.client.publishing() && !has_renderer(state))
    {
        return;
    }
    let output = sample(state);
    // Loading the next item briefly retires the old renderer. The hub
    // expires the publisher if it never supplies another sample.
    if output.is_none()
        && channel_playback::descriptor(state).is_some()
        && !active(state)
    {
        return;
    }
    let now = state.remote.us(Instant::now());
    let result = state
        .remote
        .party
        .client
        .step(PartyInput::PublishChannel { output }, now);
    for frame in result.outgoing {
        state.remote.send(frame);
    }
}
