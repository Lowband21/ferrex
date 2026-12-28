//! What this screen is doing, worked out anew whenever somebody asks.
//!
//! The player, the watch party, the link to the account's other devices and the
//! channels each keep their own state, and none of them knows what the screen
//! as a whole is doing. Parts that guessed from one of the four came to
//! contradict the others: a party showed a screen as browsing while it played.
//! Whoever needs to know asks here. Nothing is stored, so nothing can go stale.

use ferrex_player_playback::channel_mode::PlaybackContext;

use crate::{
    domains::ui::channels::playback_bridge::personal, remote, state::State,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    /// Nothing plays here.
    Idle,
    /// Something of this screen's own choice, whether or not a party is open.
    Alone,
    /// The title that the watch party has on.
    Party,
    /// What another device of the account leads.
    Following,
    /// A channel, whose server says what comes next.
    Channel,
}

pub fn activity(state: &State) -> Activity {
    let player = &state.domains.player.state;
    if player.current_media_id.is_none() && player.untitled.is_none() {
        Activity::Idle
    } else if matches!(player.playback_context, PlaybackContext::Channel(_))
        || personal::retained_ticket(state).is_some()
    {
        Activity::Channel
    } else if remote::party::watching(state) {
        Activity::Party
    } else if remote::series_queue_follower(state) {
        Activity::Following
    } else {
        Activity::Alone
    }
}

/// Statements about this screen that cannot both be true. The journeys look for
/// them after every message, so a fault shows where it begins.
#[cfg(test)]
pub(crate) fn contradictions(state: &State) -> Vec<&'static str> {
    use crate::domains::library::series::{self, SeriesStatus};
    use ferrex_core::player_prelude::MediaID;
    use ferrex_presentation::queue::QueueSource;

    let player = &state.domains.player.state;
    let single = player
        .queue
        .as_ref()
        .is_some_and(|queue| queue.facts.source == QueueSource::OneOff);
    let mut found = Vec::new();
    if let Some(MediaID::Episode(episode)) = player.current_media_id
        && series::status_of_episode(state, episode) != SeriesStatus::Loaded
        && single
    {
        found.push("an episode of an unknown series passes for a film");
    }
    if remote::party::watching(state) && remote::series_queue_follower(state) {
        found.push("this screen watches with a party and follows a device");
    }
    found
}
