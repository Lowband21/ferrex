use super::*;
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        messages::UiMessage,
        playback_ui::{self, ordinary},
        views::tenfoot::detail::tests::story_details,
    },
};
use ferrex_core::player_prelude::{InProgressItem, UserWatchState};
use futures::StreamExt;

async fn start(state: &mut State, request: Box<CatchUp>) -> Start {
    let result = playback_ui::update_playback_ui(
        state,
        PlaybackMessage::CatchUp(request),
    );
    let mut stream = iced_runtime::task::into_stream(result.task).unwrap();
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Playback(PlaybackMessage::Ordinary(
                ordinary::Message::Start(start),
            )),
        )) = action
        {
            return start;
        }
    }
    panic!("missing ordinary start")
}

#[tokio::test]
async fn catch_up_only_follows_the_selected_ordinary_file_and_attempt_once() {
    let (mut state, _, episodes) = story_details().await;
    let episode = episodes[1];
    let media = MediaID::Episode(episode);
    let mut watch = UserWatchState::new();
    watch.in_progress.insert(
        episode.0,
        InProgressItem {
            ending_file_id: None,
            media_id: episode.0,
            position: 83.125,
            duration: 1_800.0,
            last_watched: 1,
        },
    );
    state.domains.media.state.user_watch_state = Some(watch);
    let request = CatchUp::offer(&state, media, 83_125).unwrap().unwrap();
    assert!(CatchUp::offer(&state, media, 0).is_none());
    let ordinary = start(&mut state, request.clone()).await;
    assert!(ordinary.start_paused && !ordinary.replay);
    assert_eq!(ordinary.media.media_id, media);
    assert_eq!(ordinary.position, Some(83.125));
    assert!(request.accepts(&state, &ordinary));
    let mut changed = ordinary.clone();
    changed.media.id = Uuid::new_v4();
    assert!(!request.accepts(&state, &changed));
    assert_eq!(take_catch_up(&mut state), None);

    // Run normal admission. The test API can decline identified viewings
    // immediately or settle the read-only readiness probe on the next turn.
    drop(ordinary::update(
        &mut state,
        ordinary::Message::Start(ordinary),
    ));
    if let Some(begin) = &state.ordinary_playback.begin {
        let id = begin.request.command_id;
        drop(ordinary::update(
            &mut state,
            ordinary::Message::Ready(id, Ok(None)),
        ));
    }
    assert!(state.domains.player.state.start_paused);
    assert_eq!(
        state.domains.player.state.pending_resume_position,
        Some(83.125)
    );
    assert_eq!(state.domains.player.state.current_media_id, Some(media));
    assert!(state.ordinary_playback.catch_up.is_some());
    // Supply a paused test snapshot before the first source response.
    // The host must enter Story and prepare exactly one recap.
    {
        use ferrex_player_playback::contract::{
            EventSequence, PlaybackCapabilities, PlaybackSnapshot,
            PlaybackSource, PlaybackState, PlaybackTarget, SessionGeneration,
        };
        let player = &mut state.domains.player.state;
        player.is_resolving_stream_url = false;
        player.pending_source_attempt = None;
        player.set_playback_source(PlaybackSource::new(
            "http://127.0.0.1:9/story-test".parse().unwrap(),
        ));
        player.playback_generation = SessionGeneration::INITIAL;
        let mut snapshot = PlaybackSnapshot::new(
            player.playback_generation,
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            PlaybackCapabilities::default(),
        );
        snapshot.state = PlaybackState::Paused;
        snapshot.position = std::time::Duration::from_millis(83_125);
        snapshot.last_position_sequence = Some(EventSequence::new(1));
        player.test_snapshot = Some(snapshot);
        state.domains.ui.state.view = ViewState::Player;
    }
    crate::domains::player::story::tests::source_ready(&mut state);
    let player = &state.domains.player.state;
    assert!(player.story.open && player.story.busy);
    assert!(player.playback_snapshot().unwrap().is_paused());
    assert_eq!(take_catch_up(&mut state), None);
    installed(&mut state, Some(request.clone()));
    state.domains.player.state.begin_playback_attempt();
    assert_eq!(take_catch_up(&mut state), None);
    assert!(request.activation(&state).is_none());
}

#[tokio::test]
async fn catch_up_on_an_explicit_later_episode_can_start_without_any_history() {
    let (mut state, _, episodes) = story_details().await;
    state.domains.media.state.user_watch_state = Some(UserWatchState::new());
    let media = MediaID::Episode(episodes[1]);
    assert!(CatchUp::offer(&state, media, 0).is_none());
    state.domains.ui.state.view = ViewState::EpisodeDetail {
        episode_id: episodes[0],
    };
    assert!(CatchUp::offer(&state, MediaID::Episode(episodes[0]), 0).is_none());
    state.domains.ui.state.view = ViewState::EpisodeDetail {
        episode_id: episodes[1],
    };
    let request = CatchUp::offer(&state, media, 0).unwrap().unwrap();
    let ordinary = start(&mut state, request).await;
    assert_eq!(ordinary.position, Some(0.0));
    assert!(ordinary.start_paused && !ordinary.replay);
    assert!(
        state
            .domains
            .media
            .state
            .user_watch_state
            .as_ref()
            .unwrap()
            .completed
            .is_empty()
    );
}

#[tokio::test]
async fn catch_up_at_a_season_opener_needs_a_regular_earlier_episode() {
    use crate::domains::ui::views::tenfoot::detail::tests::story_details_with_seasons;
    for (seasons, expected) in [([0, 2], false), ([1, 2], true)] {
        let (mut state, _, episodes) =
            story_details_with_seasons(&seasons, 1).await;
        let episode_id = episodes[1];
        let media = MediaID::Episode(episode_id);
        let mut watch = UserWatchState::new();
        state.domains.media.state.user_watch_state = Some(watch.clone());
        assert!(CatchUp::offer(&state, media, 0).is_none());
        watch.completed.insert(episodes[0].0);
        state.domains.media.state.user_watch_state = Some(watch);
        assert_eq!(CatchUp::offer(&state, media, 0).is_some(), expected);
        state.domains.media.state.user_watch_state =
            Some(UserWatchState::new());
        state.domains.ui.state.view = ViewState::EpisodeDetail { episode_id };
        assert_eq!(CatchUp::offer(&state, media, 0).is_some(), expected);
    }
}

#[tokio::test]
async fn catch_up_at_an_automatic_series_opening_needs_prior_progress_and_stays_at_zero()
 {
    let (mut state, _, episodes) = story_details().await;
    let media = MediaID::Episode(episodes[1]);
    let mut watch = UserWatchState::new();
    watch.completed.insert(episodes[2].0);
    state.domains.media.state.user_watch_state = Some(watch.clone());
    assert!(CatchUp::offer(&state, media, 0).is_none());
    watch.completed.insert(episodes[0].0);
    state.domains.media.state.user_watch_state = Some(watch);
    let request = CatchUp::offer(&state, media, 0).unwrap().unwrap();
    let ordinary = start(&mut state, request).await;
    assert_eq!(ordinary.position, Some(0.0));
    assert!(ordinary.start_paused && !ordinary.replay);
    drop(ordinary::install(&mut state, ordinary, None, None));
    assert!(state.domains.player.state.start_paused);
    assert_eq!(
        state.domains.player.state.pending_resume_position,
        Some(0.0)
    );
    assert!(state.ordinary_playback.catch_up.is_some());
    state.content_access = None;
    synchronize(&mut state);
    assert!(state.ordinary_playback.catch_up.is_none());
}

#[tokio::test]
async fn catch_up_cannot_start_behind_an_open_poster() {
    use crate::domains::ui::connections;

    let (mut state, series, episodes) = story_details().await;
    let mut watch = UserWatchState::new();
    watch.completed.insert(episodes[0].0);
    state.domains.media.state.user_watch_state = Some(watch);
    let media = MediaID::Episode(episodes[1]);
    let request = CatchUp::offer(&state, media, 0).unwrap().unwrap();
    assert!(request.activation(&state).is_some());

    // Opening the poster leaves the same detail visit on the stack.
    let poster = connections::poster(&state, MediaID::Series(series));
    drop(connections::update(&mut state, poster));
    assert!(state.domains.ui.state.connections.active());
    assert!(request.activation(&state).is_none());
    let attempt = state.domains.player.state.playback_attempt;
    drop(playback_ui::update_playback_ui(
        &mut state,
        PlaybackMessage::CatchUp(request),
    ));
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    assert!(state.domains.ui.state.connections.active());
}

#[tokio::test]
async fn catch_up_drops_a_queued_press_on_loss_of_network_or_a_change_of_detail()
 {
    let (mut state, series_id, episodes) = story_details().await;
    let mut watch = UserWatchState::new();
    watch.completed.insert(episodes[0].0);
    state.domains.media.state.user_watch_state = Some(watch);
    let media = MediaID::Episode(episodes[1]);
    let request = CatchUp::offer(&state, media, 0).unwrap().unwrap();
    state.domains.ui.state.view = ViewState::EpisodeDetail {
        episode_id: episodes[0],
    };
    assert!(request.activation(&state).is_none());
    state.domains.ui.state.view = ViewState::SeriesDetail { series_id };
    drop(crate::connection::testing::reverify(
        &mut state,
        Err(ferrex_presentation::connection_lifecycle::ConnectionFailure::Network),
    ));
    let attempt = state.domains.player.state.playback_attempt;
    assert!(request.activation(&state).is_none());
    drop(playback_ui::update_playback_ui(
        &mut state,
        PlaybackMessage::CatchUp(request),
    ));
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    assert_eq!(take_catch_up(&mut state), None);
}
