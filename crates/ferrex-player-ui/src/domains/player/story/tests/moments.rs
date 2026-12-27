//! A real visit, with network replies delivered separately to exercise races.
use super::*;
use ferrex_core::application::story::recommended_thread;
use ferrex_player_playback::story::OnPause;

pub(in crate::domains::player::story) fn without_dialogue() -> StoryContext {
    StoryContext {
        season: None,
        episode: None,
        dialogue: StoryDialogue::NoTrack,
        line: None,
        earlier: None,
        authored: false,
        callback: Some(StoryMiss::NoDialogue),
        thread: Some(StoryMiss::NoDialogue),
        recap: None,
        can_search: false,
        earlier_unavailable: false,
        pause_thread: None,
        suggestions: None,
        threads: StoryThreads { phrases: vec![] },
        recent_ms: 12_000,
        can_recap_movie: false,
        can_include_earlier: false,
        includes_earlier: false,
    }
}

pub(in crate::domains::player::story) fn connection() -> StoryContext {
    StoryContext {
        season: Some(1),
        episode: Some(3),
        dialogue: StoryDialogue::Available,
        line: Some(StoryQuote {
            source_ms: 26_000,
            season: Some(1),
            episode: Some(3),
            text: "Why did she leave the brass key at the station?".into(),
        }),
        earlier: Some(StoryQuote {
            source_ms: 201_000,
            season: Some(1),
            episode: Some(1),
            text:
                "If the ferry sinks, leave the brass key under the station clock."
                    .into(),
        }),
        callback: None,
        thread: None,
        can_search: true,
        pause_thread: Some(0),
        threads: StoryThreads {
            phrases: vec!["brass key".into()],
        },
        can_include_earlier: true,
        ..without_dialogue()
    }
}

pub(in crate::domains::player::story) fn empty() -> StoryContext {
    StoryContext {
        dialogue: StoryDialogue::NoCoverage,
        recent_ms: 0,
        can_recap_movie: true,
        callback: Some(StoryMiss::NoCoverage),
        thread: Some(StoryMiss::NoCoverage),
        recap: Some(StoryMiss::NoCoverage),
        ..without_dialogue()
    }
}

async fn setup() -> (State, Uuid, Uuid) {
    let (mut state, id, mut source) = fixture().await;
    source.pause_context = true;
    state.domains.settings.playback.hide_story_on_pause = false;
    send(&mut state, id, Event::Source(Ok(source)));
    let token = state
        .domains
        .player
        .state
        .story
        .pause
        .token
        .expect("check on pause");
    (state, id, token)
}

fn reply(token: Uuid, context: StoryContext) -> Event {
    Event::Context(token, Ok(Arc::new(context)))
}

#[tokio::test]
async fn pausing_includes_the_last_confirmed_sample_but_a_seek_does_not_fill_in_the_gap()
 {
    use ferrex_player_playback::contract::{
        PlaybackEvent, PlaybackEventEnvelope, reduce_event,
    };
    for message in [
        PlayerMessage::VideoClicked,
        PlayerMessage::Pause,
        PlayerMessage::PlayPause,
        PlayerMessage::SeekTo(Duration::from_secs(70)),
    ] {
        let (mut state, _, _) = setup().await;
        playing_sample(&mut state, 31_000);
        playing_sample(&mut state, 31_100);
        let snapshot =
            state.domains.player.state.test_snapshot.as_mut().unwrap();
        let event = PlaybackEventEnvelope {
            generation: snapshot.generation,
            sequence: EventSequence::new(31_200),
            event: PlaybackEvent::PositionChanged(Duration::from_millis(
                31_200,
            )),
        };
        let _ = reduce_event(snapshot, event);
        drop(intercept(&mut state, &message));
        let end_ms = if matches!(message, PlayerMessage::SeekTo(_)) {
            31_100
        } else {
            31_200
        };
        assert_eq!(
            state.story.visit.as_mut().unwrap().evidence.take(),
            [StoryRange {
                start_ms: 31_000,
                end_ms
            }]
        );
    }
}

#[tokio::test]
async fn a_delayed_card_click_cannot_open_a_replay_after_the_hint_fades() {
    let (mut state, id, token) = setup().await;
    send(&mut state, id, reply(token, connection()));
    let player = &mut state.domains.player.state;
    player.controls = false;
    player.story.pause.shown_at =
        Some(Instant::now() - Duration::from_secs(20));
    action(&mut state, Action::OnPause(token, OnPause::Callback));
    assert!(!state.domains.player.state.story.open);
    assert!(state.story.visit.as_ref().unwrap().preparing.is_none());
    state.domains.player.state.controls = true;
    action(&mut state, Action::OnPause(token, OnPause::Callback));
    assert!(state.domains.player.state.story.open);
}

#[tokio::test]
async fn one_context_per_pause_stale_quote_and_shortcut_never_follow_a_seek_or_resume()
 {
    let (mut state, id, token) = setup().await;
    for _ in 0..4 {
        send(&mut state, id, Event::Tick);
    }
    let controls = &state.domains.player.state.story;
    assert_eq!(controls.pause.token, Some(token));
    assert!(!controls.open && !controls.busy && controls.pause.loading);
    assert!(state.story.visit.as_ref().unwrap().preparing.is_none());
    state
        .domains
        .player
        .state
        .test_snapshot
        .as_mut()
        .unwrap()
        .position = Duration::from_secs(61);
    send(&mut state, id, reply(token, connection()));
    let current = &state.domains.player.state.story.pause;
    let next = current.token.unwrap();
    assert_ne!(next, token);
    assert!(current.context.is_none());
    send(&mut state, id, reply(next, connection()));
    assert!(state.domains.player.state.story.pause.visible(true));
    action(&mut state, Action::OnPause(token, OnPause::Callback));
    assert!(!state.domains.player.state.story.open);
    playing_sample(&mut state, 62_000);
    assert!(state.domains.player.state.story.pause.context.is_none());
    send(&mut state, id, reply(next, connection()));
    action(&mut state, Action::OnPause(next, OnPause::Callback));
    let player = &state.domains.player.state;
    assert!(player.playback_snapshot().unwrap().is_playing());
    assert!(!player.story.open && player.story.pause.token.is_none());
}

#[tokio::test]
async fn background_window_drops_quotes_and_requests_nothing_until_the_viewer_returns()
 {
    let (mut state, id, token) = setup().await;
    let window = state.windows.focused.unwrap();
    let focus = |state: &mut State, focused| {
        drop(crate::update::update(
            state,
            DomainMessage::WindowFocusObserved { window, focused },
        ));
    };
    focus(&mut state, false);
    send(&mut state, id, reply(token, connection()));
    assert!(state.domains.player.state.story.pause.token.is_none());
    assert!(state.story.visit.as_ref().unwrap().lookup.is_none());
    focus(&mut state, true);
    send(&mut state, id, Event::Tick);
    let next = state.domains.player.state.story.pause.token.unwrap();
    assert_ne!(token, next);
    send(&mut state, id, reply(next, connection()));
    assert!(state.domains.player.state.story.pause.visible(true));
    focus(&mut state, false);
    assert!(state.domains.player.state.story.pause.context.is_none());
}

#[tokio::test]
async fn opening_story_explains_when_the_player_cannot_pause() {
    let (mut state, _, _) = setup().await;
    let player = &mut state.domains.player.state;
    assert!(player.video_opt.is_none());
    player.test_snapshot.as_mut().unwrap().state = PlaybackState::Playing;
    action(&mut state, Action::Open);
    let player = &state.domains.player.state;
    assert!(!player.story.open);
    assert!(
        player
            .track_notification
            .as_ref()
            .is_some_and(|n| n.message.contains("Pause it first"))
    );
}

#[tokio::test]
async fn an_immediate_click_wins_over_a_slow_hint_without_the_rows_jumping() {
    let (mut state, id, token) = setup().await;
    action(&mut state, Action::Open);
    let rows = state.domains.player.state.story.choices();
    action(&mut state, Action::Callback);
    let preparing = state
        .story
        .visit
        .as_ref()
        .unwrap()
        .preparing
        .as_ref()
        .unwrap()
        .token;
    send(&mut state, id, reply(token, empty()));
    let controls = &state.domains.player.state.story;
    assert!(controls.open && controls.busy && controls.pause.context.is_none());
    assert_eq!(controls.choices(), rows);
    send(
        &mut state,
        id,
        Event::Prepared(preparing, Ok(Preview::Empty(StoryMiss::NoDialogue))),
    );
    let controls = &state.domains.player.state.story;
    assert!(
        controls.open
            && !controls.busy
            && controls.status.unwrap().contains("Catch me up")
    );
    let next = controls.pause.token.unwrap();
    assert_ne!(next, token);
    send(&mut state, id, reply(next, without_dialogue()));
    let controls = &state.domains.player.state.story;
    assert!(controls.open && controls.status.is_none());
    assert!(controls.description().contains("embedded subtitles"));
    assert!(controls.disabled_reason(&Action::Callback).is_some());
    assert!(controls.disabled_reason(&Action::Recap).is_none());
}

#[tokio::test]
async fn no_track_disables_only_dialogue_and_a_real_click_does_not_collapse_the_menu()
 {
    let (mut state, id, token) = setup().await;
    send(&mut state, id, reply(token, without_dialogue()));
    let controls = &state.domains.player.state.story;
    let rows = controls.choices();
    assert!(controls.description().contains("subtitle"));
    for disabled in [
        Action::Callback,
        Action::Thread,
        Action::BrowseThreads,
        Action::Query(String::new()),
    ] {
        assert!(
            controls
                .disabled_reason(&disabled)
                .unwrap()
                .contains("subtitle")
        );
    }
    for available in [
        Action::Recent,
        Action::Recap,
        Action::Edit(EditAction::Open),
        Action::Back,
    ] {
        assert_eq!(controls.disabled_reason(&available), None);
    }
    assert!(intercept(&mut state, &PlayerMessage::SeekRelease).is_none());
    drop(synchronize(&mut state));
    assert_eq!(state.domains.player.state.story.pause.token, Some(token));
    assert!(!state.domains.player.state.story.pause.visible(true));
    action(&mut state, Action::Open);
    action(&mut state, Action::Recent);
    let controls = &state.domains.player.state.story;
    assert!(
        controls.open
            && controls.busy
            && controls.status.unwrap().contains("seconds")
    );
    assert_eq!(controls.choices(), rows);
    assert_eq!(controls.disabled_reason(&Action::Back), None);
    let preparing = state
        .story
        .visit
        .as_ref()
        .unwrap()
        .preparing
        .as_ref()
        .unwrap()
        .token;
    send(&mut state, id, Event::Prepared(preparing, Err(())));
    let controls = &state.domains.player.state.story;
    assert!(controls.open && !controls.busy && controls.status.is_some());
    assert_eq!(controls.choices(), rows);
    action(&mut state, Action::Callback);
    assert!(state.story.visit.as_ref().unwrap().preparing.is_none());
    assert!(
        state
            .domains
            .player
            .state
            .story
            .status
            .unwrap()
            .contains("subtitle")
    );
    action(&mut state, Action::Recap);
    assert!(state.story.visit.as_ref().unwrap().preparing.is_some());
    action(&mut state, Action::Back);
    assert!(!state.domains.player.state.story.open);
    assert!(
        state
            .domains
            .player
            .state
            .playback_snapshot()
            .unwrap()
            .is_paused()
    );
}

#[tokio::test]
async fn card_only_names_a_related_phrase_and_opens_the_same_phrase_it_shows() {
    let (mut state, id, token) = setup().await;
    let mut context = connection();
    context.threads.phrases =
        vec!["rain".into(), "train ticket".into(), "brass key".into()];
    context.pause_thread = recommended_thread(&context);
    assert_eq!(context.pause_thread, Some(2));
    send(&mut state, id, reply(token, context));
    let controls = &state.domains.player.state.story;
    // A hidden term must not be actionable on the passive card.
    assert!(!controls.pause.line_revealed);
    action(&mut state, Action::OnPause(token, OnPause::Follow));
    assert!(!state.domains.player.state.story.open);
    action(&mut state, Action::OnPause(token, OnPause::ReadLine));
    let p = &state.domains.player.state;
    let controls = &p.story;
    assert!(!controls.open && !controls.busy);
    assert!(controls.pause.line_revealed);
    assert_eq!(controls.pause.follow_phrase(), Some("brass key"));
    assert_eq!(
        p.couch_pause_actions(iced::Size::new(1280., 720.), 1.)[1],
        Some(Action::OnPause(token, OnPause::Follow))
    );
    action(&mut state, Action::OnPause(token, OnPause::Follow));
    let controls = &state.domains.player.state.story;
    assert!(controls.open && controls.busy);
    assert_eq!(controls.threads, ["brass key"]);
    action(&mut state, Action::Back);
    assert!(state.domains.player.state.story.threads.is_empty());
}

#[tokio::test]
async fn pause_offers_a_one_visit_recap_when_no_history_is_available() {
    let (mut state, id, token) = setup().await;
    let context = StoryContext {
        season: Some(1),
        episode: Some(4),
        can_include_earlier: true,
        can_recap_movie: false,
        ..empty()
    };
    send(&mut state, id, reply(token, context));
    let actions = state
        .domains
        .player
        .state
        .couch_pause_actions(iced::Size::new(1280., 720.), 1.);
    assert_eq!(actions[0], Some(Action::OnPause(token, OnPause::Earlier)));
    assert!(actions[1].is_none());
    action(&mut state, actions[0].clone().unwrap());
    let story = &state.domains.player.state.story;
    assert!(story.pause.confirm_earlier && story.pause.recap_after_confirm);
    assert!(!story.busy && !story.pause.include_earlier);
    assert_eq!(story.choices()[0].0, Action::Back);
    assert!(story.choices()[1].1.contains("Play recap"));
    action(&mut state, Action::ConfirmEarlier);
    assert!(state.domains.player.state.story.pause.include_earlier);
    assert!(state.story.visit.as_ref().unwrap().preparing.is_some());
}

#[tokio::test]
async fn no_match_does_not_disable_search_or_imply_missing_subtitles() {
    let (mut state, id, token) = setup().await;
    let mut result = connection();
    result.line = None;
    result.earlier = None;
    result.callback = Some(StoryMiss::NoRecentLine);
    result.thread = Some(StoryMiss::NoRecentLine);
    send(&mut state, id, reply(token, result));
    action(&mut state, Action::Open);
    let controls = &state.domains.player.state.story;
    assert!(
        controls
            .disabled_reason(&Action::Thread)
            .unwrap()
            .contains("15 seconds")
    );
    assert!(
        controls
            .couch_disabled_reason(&Action::Thread)
            .unwrap()
            .contains("Browse")
    );
    assert!(
        controls
            .disabled_reason(&Action::Query(String::new()))
            .is_none()
    );
    action(&mut state, Action::Query("key".into()));
    assert!(
        state
            .domains
            .player
            .state
            .story
            .disabled_reason(&Action::Thread)
            .is_none()
    );
    action(&mut state, Action::BrowseThreads);
    assert_eq!(state.domains.player.state.story.threads, ["brass key"]);
    assert!(state.story.visit.as_ref().unwrap().preparing.is_none());
}

#[tokio::test]
async fn a_recurring_phrase_during_silence_waits_for_manual_browsing() {
    let (mut state, id, token) = setup().await;
    let context = StoryContext {
        can_search: true,
        threads: StoryThreads {
            phrases: vec!["brass key".into(), "clock".into()],
        },
        ..without_dialogue()
    };
    send(&mut state, id, reply(token, context));
    let p = &state.domains.player.state;
    assert_eq!(p.story.pause.follow_phrase(), None);
    assert_eq!(
        p.couch_pause_actions(iced::Size::new(1280., 720.), 1.),
        [None, None]
    );
    action(&mut state, Action::Open);
    action(&mut state, Action::BrowseThreads);
    assert_eq!(
        state.domains.player.state.story.threads,
        ["brass key", "clock"]
    );
    action(&mut state, Action::Follow(0));
    assert!(state.story.visit.as_ref().unwrap().preparing.is_some());
}

#[test]
fn a_shared_detail_alone_cannot_justify_an_interruption() {
    let mut context = connection();
    context.threads.phrases = vec!["Mill Pier".into()];
    context.earlier.as_mut().unwrap().text =
        "When the tide covers the steps, the ferry uses Mill Pier.".into();
    let now = "The steps are underwater. We'll catch the ferry at Mill Pier.";
    context.line.as_mut().unwrap().text = now.into();
    assert_eq!(recommended_thread(&context), None);
    for ending in ["?", "？", "؟", "?”", "?!"] {
        context.line.as_mut().unwrap().text =
            format!("Why is the ferry at Mill Pier{ending}");
        assert_eq!(recommended_thread(&context), Some(0));
    }
}

#[tokio::test]
async fn weak_or_obvious_matches_do_not_create_a_pause_card() {
    let mut same = connection();
    same.earlier.as_mut().unwrap().text =
        "WHY did she leave the brass key at the station!".into();
    let mut echo = connection();
    echo.earlier.as_mut().unwrap().text =
        "Why did she leave the brass key at the postbox?".into();
    let mut local = connection();
    let earlier = local.earlier.as_mut().unwrap();
    earlier.episode = Some(3);
    earlier.source_ms = 1_000;
    let mut incidental = connection();
    incidental.threads.phrases =
        vec!["key".into(), "the station".into(), "last train".into()];
    let mut partial = connection();
    partial.earlier_unavailable = true;
    let mut absent = connection();
    absent.line = None;
    let mut recent = without_dialogue();
    recent.recent_ms = 4_000;
    let mut unrelated = connection();
    unrelated.earlier.as_mut().unwrap().text =
        "The brass key opens the medicine cabinet.".into();
    assert!(recommended_thread(&unrelated).is_none());
    let mut generic = connection();
    generic.earlier.as_mut().unwrap().text =
        "I lost the brass key twenty minutes before the storm.".into();
    generic.line.as_mut().unwrap().text =
        "Will the brass key be ready in ten minutes?".into();
    assert!(recommended_thread(&generic).is_none());
    let mut settled = connection();
    settled.line.as_mut().unwrap().text =
        "Where? She left the brass key at the station.".into();
    let mut echo_question = connection();
    echo_question.earlier.as_mut().unwrap().text =
        "Did he leave the brass key under the broken station clock?".into();
    let mut old_server = connection();
    old_server.pause_thread = None;
    let mut stale = connection();
    stale.pause_thread = Some(4);
    let mut clipped = connection();
    clipped.earlier.as_mut().unwrap().text.push('…');
    let mut long = connection();
    long.earlier
        .as_mut()
        .unwrap()
        .text
        .push_str(" Meet me by the entrance opposite the old clock tower.");
    for context in [
        same,
        echo,
        local,
        incidental,
        partial,
        absent,
        recent,
        old_server,
        stale,
        clipped,
        long,
        settled,
        echo_question,
    ] {
        let (mut state, id, token) = setup().await;
        send(&mut state, id, reply(token, context));
        let p = &state.domains.player.state;
        assert!(p.story.pause.context.is_some());
        assert!(!p.story.pause.visible(true));
        assert_eq!(
            p.couch_pause_actions(iced::Size::new(1280., 720.), 1.),
            [None, None]
        );
        action(&mut state, Action::Open);
        assert!(state.domains.player.state.story.open);
    }
}

#[tokio::test]
async fn one_connection_per_visit_then_only_on_request() {
    let (mut state, id, token) = setup().await;
    send(&mut state, id, reply(token, connection()));
    let p = &state.domains.player.state;
    assert_eq!(
        p.couch_pause_actions(iced::Size::new(1280., 720.), 1.),
        [
            Some(Action::OnPause(token, OnPause::Callback)),
            Some(Action::OnPause(token, OnPause::ReadLine)),
        ]
    );
    action(&mut state, Action::OnPause(token, OnPause::ReadLine));
    assert!(state.domains.player.state.story.pause.line_revealed);
    action(&mut state, Action::OnPause(token, OnPause::Dismiss));
    let p = &mut state.domains.player.state;
    p.test_snapshot.as_mut().unwrap().position = Duration::from_secs(40);
    send(&mut state, id, Event::Tick);
    assert!(state.story.visit.as_ref().unwrap().lookup.is_none());
    assert!(!state.domains.player.state.story.pause.visible(true));
    action(&mut state, Action::OnPause(token, OnPause::ReadLine));
    assert!(!state.domains.player.state.story.pause.line_revealed);
    action(&mut state, Action::Open);
    let next = state.domains.player.state.story.pause.token.unwrap();
    assert_ne!(next, token);
    send(&mut state, id, reply(next, connection()));
    let controls = &state.domains.player.state.story;
    assert!(
        controls.open && controls.disabled_reason(&Action::Callback).is_none()
    );
}

#[tokio::test]
async fn authored_links_do_not_require_dialogue() {
    let (mut state, id, token) = setup().await;
    let mut context = without_dialogue();
    context.authored = true;
    context.callback = None;
    send(&mut state, id, reply(token, context));
    let p = &state.domains.player.state;
    assert_eq!(
        p.couch_pause_actions(iced::Size::new(1280., 720.), 1.),
        [
            Some(Action::OnPause(token, OnPause::Callback)),
            Some(Action::OnPause(token, OnPause::Open)),
        ]
    );
}

#[tokio::test]
async fn partial_lookups_leave_manual_search_available_but_keep_the_current_limits()
 {
    for no_track in [true, false] {
        let (mut state, id, token) = setup().await;
        let mut context = if no_track {
            without_dialogue()
        } else {
            connection()
        };
        context.earlier_unavailable = true;
        context.recent_ms = 0;
        context.earlier = None;
        context.threads.phrases.clear();
        if !no_track {
            context.callback = Some(StoryMiss::NoMatch);
            context.thread = Some(StoryMiss::NoMatch);
        }
        send(&mut state, id, reply(token, context));
        action(&mut state, Action::Open);
        let story = &state.domains.player.state.story;
        assert!(story.description().contains("Check again"));
        assert!(
            story
                .choices()
                .iter()
                .any(|(a, _)| *a == Action::RetryContext)
        );
        assert_eq!(story.disabled_reason(&Action::Thread).is_some(), no_track);
        assert_eq!(
            story.disabled_reason(&Action::Callback).is_some(),
            no_track
        );
        assert!(story.disabled_reason(&Action::Recent).is_some());
        assert!(
            story
                .disabled_reason(&Action::Query(String::new()))
                .is_none()
        );
        assert!(story.disabled_reason(&Action::BrowseThreads).is_none());
        action(&mut state, Action::Query("key".into()));
        assert!(
            state
                .domains
                .player
                .state
                .story
                .disabled_reason(&Action::Thread)
                .is_none()
        );
        action(&mut state, Action::RetryContext);
        let next = state.domains.player.state.story.pause.token.unwrap();
        assert_ne!(next, token);
        send(&mut state, id, reply(next, connection()));
        assert!(!state.domains.player.state.story.pause.needs_retry());
    }
}

#[tokio::test]
async fn prior_dialogue_keeps_search_working_without_telling_me_to_wait_for_a_missing_track()
 {
    let (mut state, id, token) = setup().await;
    let context = StoryContext {
        can_search: true,
        thread: Some(StoryMiss::NoRecentLine),
        callback: Some(StoryMiss::NoRecentLine),
        ..without_dialogue()
    };
    send(&mut state, id, reply(token, context));
    action(&mut state, Action::Open);
    let controls = &state.domains.player.state.story;
    assert!(controls.description().contains("earlier scenes"));
    assert!(
        controls
            .disabled_reason(&Action::Callback)
            .unwrap()
            .contains("subtitles")
    );
    assert!(
        controls
            .disabled_reason(&Action::Thread)
            .unwrap()
            .contains("Type a name")
    );
    assert!(!controls.couch_description().contains("type a name"));
    assert!(
        controls
            .couch_disabled_reason(&Action::Thread)
            .unwrap()
            .contains("subtitles")
    );
    assert!(
        controls
            .couch_disabled_reason(&Action::BrowseThreads)
            .unwrap()
            .contains("separate scenes")
    );
    assert!(
        controls
            .disabled_reason(&Action::Query(String::new()))
            .is_none()
    );
    action(&mut state, Action::Query("envelope".into()));
    assert!(
        state
            .domains
            .player
            .state
            .story
            .disabled_reason(&Action::Thread)
            .is_none()
    );
    action(&mut state, Action::Thread);
    assert!(state.story.visit.as_ref().unwrap().preparing.is_some());
}

#[tokio::test]
async fn an_uncertain_subtitle_read_does_not_make_a_known_gap_replayable() {
    for dialogue in [StoryDialogue::Unavailable, StoryDialogue::Unknown] {
        let (mut state, id, token) = setup().await;
        send(
            &mut state,
            id,
            reply(
                token,
                StoryContext {
                    dialogue,
                    recent_ms: 0,
                    ..without_dialogue()
                },
            ),
        );
        action(&mut state, Action::Open);
        let controls = &state.domains.player.state.story;
        assert!(controls.disabled_reason(&Action::Recent).is_some());
        assert!(controls.disabled_reason(&Action::Callback).is_none());
        assert!(
            controls
                .disabled_reason(&Action::Query(String::new()))
                .is_none()
        );
        assert!(controls.disabled_reason(&Action::Recap).is_none());
    }
}

#[tokio::test]
async fn temporary_failure_preserves_manual_actions_and_retry_has_a_new_identity()
 {
    let (mut state, id, token) = setup().await;
    send(
        &mut state,
        id,
        Event::Context(token, Err(HistoryFailure::Unavailable)),
    );
    action(&mut state, Action::Open);
    let controls = &state.domains.player.state.story;
    assert!(
        controls.pause.needs_retry()
            && controls.disabled_reason(&Action::Thread).is_none()
    );
    action(&mut state, Action::RetryContext);
    let next = state.domains.player.state.story.pause.token.unwrap();
    assert_ne!(token, next);
    send(&mut state, id, reply(token, connection()));
    assert!(state.domains.player.state.story.pause.context.is_none());
    send(&mut state, id, reply(next, without_dialogue()));
    assert!(!state.domains.player.state.story.pause.needs_retry());
}

#[tokio::test]
async fn an_invitation_is_local_and_dismissible_and_never_enrolls_a_viewer() {
    let (mut state, id, mut source) = fixture().await;
    state.domains.settings.playback.hide_story_on_pause = false;
    source.pause_context = true;
    source.enabled = false;
    send(&mut state, id, Event::Source(Ok(source)));
    let story = &state.domains.player.state.story;
    assert!(story.pause.visible(true) && !story.enabled && !story.open);
    let token = story.pause.token.unwrap();
    assert!(state.story.visit.as_ref().unwrap().lookup.is_none());
    action(&mut state, Action::OnPause(token, OnPause::Dismiss));
    assert!(!state.domains.player.state.story.pause.visible(true));
    action(&mut state, Action::OnPause(token, OnPause::Open));
    assert!(!state.domains.player.state.story.open);
    action(&mut state, Action::Open);
    assert!(state.domains.player.state.story.open);
    assert!(!state.domains.player.state.story.enabled);
    assert!(
        state
            .story
            .visit
            .as_ref()
            .unwrap()
            .requested_enrollment
            .is_none()
    );
}

#[tokio::test]
async fn declining_story_from_details_does_not_immediately_invite_again() {
    let (mut state, id, mut source) = fixture().await;
    state.domains.settings.playback.hide_story_on_pause = false;
    source.pause_context = true;
    source.enabled = false;
    state.story.visit.as_mut().unwrap().catch_up =
        Some(pause::CatchUp::new(30_123));
    send(&mut state, id, Event::Source(Ok(source)));
    assert!(state.domains.player.state.story.open);
    action(&mut state, Action::Back);
    let player = &state.domains.player.state;
    assert!(!player.story.open && !player.story.enabled);
    assert!(player.story.pause.token.is_none());
    assert!(player.playback_snapshot().unwrap().is_paused());
    let visit = state.story.visit.as_ref().unwrap();
    assert!(visit.lookup.is_none() && visit.requested_enrollment.is_none());
    action(&mut state, Action::Open);
    assert!(state.domains.player.state.story.open);
}

#[tokio::test]
async fn hidden_pause_makes_no_lookup_but_r_still_works_and_drops_its_result_on_back()
 {
    let (mut state, id, mut source) = fixture().await;
    state.domains.settings.playback.hide_story_on_pause = true;
    source.pause_context = true;
    send(&mut state, id, Event::Source(Ok(source)));
    assert!(state.story.visit.as_ref().unwrap().lookup.is_none());
    action(&mut state, Action::Open);
    let token = state.domains.player.state.story.pause.token.unwrap();
    send(&mut state, id, reply(token, connection()));
    assert!(state.domains.player.state.story.pause.context.is_some());
    action(&mut state, Action::Back);
    assert!(state.domains.player.state.story.pause.context.is_none());
    assert!(state.domains.player.state.story.enabled);
}

#[tokio::test]
async fn include_previous_requires_confirmation_and_returning_to_recorded_ranges_drops_matches()
 {
    let (mut state, id, token) = setup().await;
    let mut context = connection();
    context.earlier = None;
    context.callback = Some(StoryMiss::NoMatch);
    send(&mut state, id, reply(token, context));
    action(&mut state, Action::Open);
    action(&mut state, Action::ConfirmEarlier);
    assert!(!state.domains.player.state.story.pause.include_earlier);
    action(&mut state, Action::Earlier);
    let controls = &state.domains.player.state.story;
    assert!(controls.pause.confirm_earlier && !controls.pause.include_earlier);
    assert_eq!(controls.choices()[0].0, Action::Back);
    action(&mut state, Action::Back);
    assert!(!state.domains.player.state.story.pause.include_earlier);
    action(&mut state, Action::Earlier);
    action(&mut state, Action::ConfirmEarlier);
    let pause = &state.domains.player.state.story.pause;
    assert!(
        pause.include_earlier
            && !pause.confirm_earlier
            && pause.context.is_none()
    );
    let next = pause.token.unwrap();
    assert_ne!(next, token);
    let extra = StoryContext {
        includes_earlier: true,
        ..connection()
    };
    send(&mut state, id, reply(next, extra));
    assert!(
        state
            .domains
            .player
            .state
            .story
            .description()
            .contains("only")
    );
    action(&mut state, Action::Earlier);
    let story = &state.domains.player.state.story;
    assert!(
        !story.pause.include_earlier
            && !story.more
            && story.pause.context.is_none()
    );
    send(&mut state, id, reply(next, connection()));
    assert!(state.domains.player.state.story.pause.context.is_none());
}

#[tokio::test]
async fn an_unrecorded_movie_needs_an_explicit_confirmation_of_the_same_position()
 {
    let (mut state, id, token) = setup().await;
    send(&mut state, id, reply(token, empty()));
    action(&mut state, Action::Open);
    assert!(state.domains.player.state.story.pause.offer_movie());
    assert_eq!(
        state.domains.player.state.story.choices()[0].0,
        Action::Movie
    );
    action(&mut state, Action::ConfirmMovie);
    assert!(!state.domains.player.state.story.busy);
    action(&mut state, Action::Movie);
    assert_eq!(
        state.domains.player.state.story.choices()[0].0,
        Action::Back
    );
    state
        .domains
        .player
        .state
        .test_snapshot
        .as_mut()
        .unwrap()
        .position = Duration::from_secs(121);
    action(&mut state, Action::ConfirmMovie);
    assert!(state.story.visit.as_ref().unwrap().preparing.is_none());
    assert!(
        state
            .domains
            .player
            .state
            .story
            .status
            .unwrap()
            .contains("changed")
    );
    action(&mut state, Action::Back);
}

#[tokio::test]
async fn empty_details_recap_only_offers_confirmation_and_a_click_is_required_to_play()
 {
    for movie in [true, false] {
        let (mut state, id, _) = setup().await;
        state.story.visit.as_mut().unwrap().catch_up =
            Some(pause::CatchUp::new(30_123));
        drop(synchronize(&mut state));
        drop(synchronize(&mut state));
        let job = state
            .story
            .visit
            .as_ref()
            .unwrap()
            .preparing
            .as_ref()
            .unwrap()
            .token;
        send(
            &mut state,
            id,
            Event::Prepared(job, Ok(Preview::Empty(StoryMiss::NoCoverage))),
        );
        let pause = &state.domains.player.state.story.pause;
        let token = pause.token.unwrap();
        assert!(
            pause.recap_after_confirm
                && !pause.confirm_earlier
                && pause.confirm_movie.is_none()
        );
        let context = if movie {
            empty()
        } else {
            StoryContext {
                season: Some(2),
                episode: Some(1),
                can_include_earlier: true,
                can_recap_movie: false,
                ..empty()
            }
        };
        send(&mut state, id, reply(token, context));
        let story = &state.domains.player.state.story;
        assert!(story.open && !story.busy && story.status.is_none());
        assert_eq!(story.choices()[0].0, Action::Back);
        assert!(state.story.visit.as_ref().unwrap().preparing.is_none());
        assert_eq!(story.pause.confirm_earlier, !movie);
        assert_eq!(story.pause.confirm_movie.is_some(), movie);
        assert!(!story.pause.include_earlier);
        let confirm = if movie {
            Action::ConfirmMovie
        } else {
            Action::ConfirmEarlier
        };
        action(&mut state, confirm);
        assert!(state.story.visit.as_ref().unwrap().preparing.is_some());
        let controls = &state.domains.player.state.story;
        assert!(controls.busy && !controls.pause.recap_after_confirm);
        assert_eq!(controls.pause.include_earlier, !movie);
    }
}

#[tokio::test]
async fn late_confirmation_after_back_cannot_expand_or_play_anything() {
    let (mut state, id, token) = setup().await;
    send(&mut state, id, reply(token, empty()));
    action(&mut state, Action::OnPause(token, OnPause::Movie));
    assert!(
        state
            .domains
            .player
            .state
            .story
            .pause
            .confirm_movie
            .is_some()
    );
    assert_eq!(
        state.domains.player.state.story.choices()[0],
        (Action::Back, "Back to video")
    );
    action(&mut state, Action::Back);
    action(&mut state, Action::ConfirmMovie);
    let controls = &state.domains.player.state.story;
    assert!(
        !controls.open
            && !controls.busy
            && controls.pause.confirm_movie.is_none()
    );
    assert!(!controls.pause.visible(true));
    assert!(
        state
            .domains
            .player
            .state
            .playback_snapshot()
            .unwrap()
            .is_paused()
    );
    assert!(state.story.visit.as_ref().unwrap().preparing.is_none());
}

#[tokio::test]
async fn details_catch_up_waits_for_the_right_position_then_fires_once() {
    let (mut state, _id, _) = setup().await;
    state.story.visit.as_mut().unwrap().catch_up =
        Some(pause::CatchUp::new(73_000));
    drop(synchronize(&mut state));
    assert!(!state.domains.player.state.story.open);
    state
        .domains
        .player
        .state
        .test_snapshot
        .as_mut()
        .unwrap()
        .position = Duration::from_secs(73);
    drop(synchronize(&mut state));
    let controls = &state.domains.player.state.story;
    assert!(controls.open && controls.busy);
    drop(synchronize(&mut state));
    let visit = state.story.visit.as_ref().unwrap();
    assert!(visit.catch_up.is_none() && visit.preparing.is_some());
    action(&mut state, Action::Back);
    assert!(
        state
            .domains
            .player
            .state
            .playback_snapshot()
            .unwrap()
            .is_paused()
    );
    assert!(!state.domains.player.state.story.open);
    drop(synchronize(&mut state));
    let visit = state.story.visit.as_ref().unwrap();
    assert!(visit.preparing.is_none() && visit.lookup.is_none());
    assert!(!state.domains.player.state.story.pause.visible(true));
    action(&mut state, Action::Open);
    assert!(state.story.visit.as_ref().unwrap().lookup.is_some());
}

#[tokio::test]
async fn acknowledged_erase_confirms_once_and_returns_to_the_same_pause() {
    let (mut state, id, mut source) = fixture().await;
    source.pause_context = true;
    state.domains.settings.playback.hide_story_on_pause = false;
    send(&mut state, id, Event::Source(Ok(source.clone())));
    action(&mut state, Action::Open);
    action(&mut state, Action::Disable);
    action(&mut state, Action::ConfirmErase);
    assert!(state.domains.player.state.story.busy);
    source.enabled = false;
    source.revision = "after-erasing".into();
    send(&mut state, id, Event::Source(Ok(source)));
    let player = &state.domains.player.state;
    assert!(player.playback_snapshot().unwrap().is_paused());
    assert!(!player.story.open && !player.story.enabled && !player.story.busy);
    assert!(!player.story.pause.visible(true));
    assert_eq!(
        player.track_notification.as_ref().unwrap().message,
        "Story is off. Only your Story data was deleted."
    );
    action(&mut state, Action::Open);
    assert!(state.domains.player.state.story.open);
}
