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

/// Whether other screens keep step with this one, or a channel says what comes
/// when. Then nobody here can change to another cut of the title by themselves.
/// Others can join a channel at any time, so one watched alone counts as well.
pub fn in_step(state: &State) -> bool {
    !matches!(activity(state), Activity::Idle | Activity::Alone)
        || remote::shared_output(state)
}

/// Whether what this screen has on belongs to others as well: to a watch party
/// or to a channel. More devices of one account go by the same choice anyway.
pub fn together(state: &State) -> bool {
    let context = &state.domains.player.state.playback_context;
    matches!(context, PlaybackContext::Channel(_))
        || remote::party::owns_renderer(state)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        common::messages::DomainMessage,
        domains::player::{
            story,
            view::tests::{ALL, answer, opened},
        },
    };
    use ferrex_player_playback::channel_mode::ChannelPlaybackTicket;
    use ferrex_remote_core::{party::PartyMedia, wire::Text};

    #[tokio::test]
    async fn only_whoever_watches_alone_can_choose_the_source() {
        let (mut state, ..) = story::tests::fixture().await;
        let source = opened(&answer(1, &ALL)).await;
        state.domains.player.state.set_playback_source(source);
        let choice = |state: &mut State| {
            drop(crate::update::update(state, DomainMessage::NoOp));
            state.domains.player.state.film_choice()
        };
        assert_eq!(choice(&mut state), Some("Quality and source"));

        // Nobody else is on this channel yet.
        let player = &mut state.domains.player.state;
        let media = player.current_media.clone().unwrap();
        let ticket = ChannelPlaybackTicket {
            directive_id: uuid::Uuid::new_v4(),
            channel_id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::new_v4(),
            occurrence_id: uuid::Uuid::new_v4(),
            server_generation: 1,
            lease_epoch: None,
            media_id: media.media_id,
            resume_position_ms: 0,
        };
        player.playback_context = PlaybackContext::Channel(ticket);
        assert_eq!(choice(&mut state), Some("Quality"));
        assert!(together(&state));
        state.domains.player.state.playback_context = PlaybackContext::Ordinary;
        assert_eq!(choice(&mut state), Some("Quality and source"));
        assert!(!together(&state));

        let media = PartyMedia {
            item: *media.media_id.as_uuid(),
            file: media.id,
            episode: false,
            title: Text::new("Movie").unwrap(),
            duration_us: None,
        };
        let joins =
            remote::party::load_tests::enter_party(&mut state, Some(media));
        drop(joins);
        assert_eq!(activity(&state), Activity::Party);
        assert_eq!(choice(&mut state), Some("Quality"));
    }
}
