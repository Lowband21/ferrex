//! Keep channel and download playback on their established paths. Each
//! retains its own position policy. A live edge cannot be saved as a file.
use super::*;
use crate::domains::ui::channels::{self, ChannelsMessage};
use ferrex_player_playback::channel_mode::PlaybackContext;

pub(super) fn return_hint(state: &State) -> Option<&'static str> {
    let p = &state.domains.player.state;
    if !p.has_internal_session() {
        return None;
    }
    if let Some(hint) = channels::broadcast::return_hint(state) {
        return Some(hint);
    }
    if channels::tuned(state)
        || matches!(p.playback_context, PlaybackContext::Channel(_))
    {
        return Some("You can return through Channels.");
    }
    if bridge::downloaded(state) {
        return Some("You can return to this copy in Downloads.");
    }
    None
}

pub(super) struct Tune {
    epoch: Uuid,
    target: (Uuid, u64, String),
    request: ChannelsMessage,
}

impl Tune {
    pub(super) fn current(&self, state: &State) -> bool {
        state.domains.ui.state.channels.epoch == self.epoch
            && channels::destination(state, &self.request).as_ref()
                == Some(&self.target)
    }
    pub(super) fn begin(self, state: &mut State) -> Task<DomainMessage> {
        if !self.current(state) {
            return changed(state);
        }
        state.orders.install(None);
        state.orders.bypass = true;
        let result = channels::update(state, self.request);
        state.orders.bypass = false;
        let mut tasks = vec![result.task];
        for event in result.events {
            tasks.push(crate::common::messages::cross_domain::handle_event(
                state, event,
            ));
        }
        Task::batch(tasks)
    }
}

pub(super) fn changed(state: &mut State) -> Task<DomainMessage> {
    state.orders.pending = None;
    state.orders.replacing_attempt = None;
    state.orders.stopping = false;
    state.orders.notice =
        Some("The channel or playlist changed. Select it again to switch.");
    state.orders.reveal();
    Task::none()
}

pub(crate) fn together(
    state: &mut State,
    visit: catalog::Visit,
    title: String,
) -> Task<DomainMessage> {
    if !player::offered(state) || !catalog::playback::source_ready(state, true)
    {
        return Task::none();
    }
    let Some(station) = catalog::playlist_station(state, visit) else {
        return Task::none();
    };
    player::request(state, Launch::Station { station, visit }, title);
    player::synchronize(state)
}

pub(crate) fn admit_channel(
    state: &mut State,
    message: &ChannelsMessage,
) -> bool {
    if state.orders.bypass
        || !player::offered(state)
        || crate::remote::party::invitation(state)
    {
        return false;
    }
    // Keep ordinary station changes and an existing channel's own
    // controls with its controller. Only intercept a private queue exit.
    if !(state.orders.draft() || player::running_here(state)) {
        return false;
    }
    let Some(target) = channels::destination(state, message) else {
        return false;
    };
    let title = format!("“{}”", target.2);
    let tune = Tune {
        epoch: state.domains.ui.state.channels.epoch,
        target,
        request: message.clone(),
    };
    player::request(state, Launch::Tune(Box::new(tune)), title);
    true
}
