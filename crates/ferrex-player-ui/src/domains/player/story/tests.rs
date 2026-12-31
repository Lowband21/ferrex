use super::*;
use ferrex_core::player_prelude::{AuthToken, LibraryId, MediaFile, MovieID};
use ferrex_player_api::{services::api::ApiService, testing::TestApiService};
use ferrex_player_auth::types::{AuthenticationFlow, AuthenticationMode};
use ferrex_player_playback::contract::{
    EventSequence, PlaybackCapabilities, PlaybackSnapshot, PlaybackSource,
    PlaybackState, PlaybackTarget,
};
use ferrex_player_playback::{state::Untitled, story::EditAction};

pub(super) mod moments;

/// Feed real shell completions separately so a late packet can arrive after
/// cancellation, a seek or a new playback attempt.
pub(crate) async fn fixture() -> (State, Uuid, StorySource) {
    let endpoint = "http://127.0.0.1:9";
    fixture_with_login(endpoint, None, "story-fixture".into(), Uuid::new_v4())
        .await
}

pub(super) async fn fixture_with_login(
    endpoint: &str,
    account: Option<Uuid>,
    access_token: String,
    file_id: Uuid,
) -> (State, Uuid, StorySource) {
    let mut user = TestApiService::new(endpoint)
        .fetch_current_user()
        .await
        .unwrap();
    if let Some(id) = account {
        user.id = id;
    }
    let mut state = State::new(endpoint.into());
    state
        .companion_api
        .set_token(Some(AuthToken {
            access_token,
            refresh_token: String::new(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: Some(user.id),
            scope: Default::default(),
        }))
        .await;
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user,
        mode: AuthenticationMode::Online,
    };
    crate::testing::connection::bind(&mut state);
    state.domains.ui.state.view = ViewState::Player;
    // Model a foreground player host for the headless decoder trial too.
    let window = iced::window::Id::unique();
    state
        .windows
        .set(crate::domains::ui::windows::WindowKind::Main, window);
    state.windows.focused = Some(window);
    let player = &mut state.domains.player.state;
    let id = MediaID::Movie(MovieID::new_uuid());
    player.current_media_id = Some(id);
    player.current_media = Some(MediaFile {
        id: file_id,
        media_id: id,
        path: "story-fixture.mkv".into(),
        filename: "story-fixture.mkv".into(),
        size: 1,
        discovered_at: Default::default(),
        created_at: Default::default(),
        media_file_metadata: None,
        library_id: LibraryId(Uuid::new_v4()),
    });
    player.set_playback_source(PlaybackSource::new(
        "http://127.0.0.1:9/fixture".parse().unwrap(),
    ));
    player.playback_generation = SessionGeneration::INITIAL;
    let mut s = PlaybackSnapshot::new(
        player.playback_generation,
        PlaybackTarget::MPV_VULKAN_COMPOSITED,
        PlaybackCapabilities::default(),
    );
    s.state = PlaybackState::Paused;
    s.position = Duration::from_millis(30_123);
    s.last_position_sequence = Some(EventSequence::new(42));
    player.test_snapshot = Some(s);
    drop(synchronize(&mut state));
    let id = state.story.visit.as_ref().expect("authenticated visit").id;
    (
        state,
        id,
        StorySource {
            file_id,
            file_revision: "film".into(),
            revision: "A".into(),
            enabled: true,
            can_manage: true,
            pause_context: false,
            tools: false,
        },
    )
}

pub(crate) fn source_ready(state: &mut State) {
    drop(synchronize(state));
    let visit = state
        .story
        .visit
        .as_ref()
        .expect("an attached ordinary player");
    let source = StorySource {
        file_id: visit.file,
        file_revision: "film".into(),
        revision: "A".into(),
        enabled: true,
        can_manage: true,
        pause_context: true,
        tools: false,
    };
    let id = visit.id;
    send(state, id, Event::Source(Ok(source)));
    drop(synchronize(state));
}

fn send(state: &mut State, visit: Uuid, event: Event) {
    drop(update(state, Message { visit, event }));
    drop(synchronize(state));
}

fn action(state: &mut State, action: Action) {
    drop(intercept(state, &PlayerMessage::Story(action)).unwrap());
    drop(synchronize(state));
}

fn playing_sample(state: &mut State, ms: u64) {
    use ferrex_player_playback::contract::{
        PlaybackEvent, PlaybackEventEnvelope, reduce_event,
    };
    let snapshot = state.domains.player.state.test_snapshot.as_mut().unwrap();
    snapshot.state = PlaybackState::Playing;
    let event = PlaybackEventEnvelope {
        generation: snapshot.generation,
        sequence: EventSequence::new(ms),
        event: PlaybackEvent::PositionChanged(Duration::from_millis(ms)),
    };
    let _ = reduce_event(snapshot, event);
    drop(synchronize(state));
}

#[tokio::test]
async fn story_coverage_splits_on_blur_and_requires_a_fresh_foreground_position()
 {
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    // Keep completed spans in memory for inspection.
    state.story.visit.as_mut().unwrap().reporting = true;
    let window = state.windows.focused.unwrap();
    let focus = |state: &mut State, focused| {
        drop(crate::update::update(
            state,
            DomainMessage::WindowFocusObserved { window, focused },
        ));
    };
    playing_sample(&mut state, 31_000);
    playing_sample(&mut state, 31_100);
    // No intervening playback poll.
    focus(&mut state, false);
    focus(&mut state, true);
    playing_sample(&mut state, 31_200);
    playing_sample(&mut state, 31_300);
    focus(&mut state, false);
    playing_sample(&mut state, 31_400);
    playing_sample(&mut state, 31_500);
    focus(&mut state, true);
    drop(synchronize(&mut state)); // redraw with the last background sample
    playing_sample(&mut state, 31_600);
    playing_sample(&mut state, 31_700);
    assert_eq!(
        state.story.visit.as_mut().unwrap().evidence.take(),
        [
            StoryRange {
                start_ms: 31_000,
                end_ms: 31_100
            },
            StoryRange {
                start_ms: 31_200,
                end_ms: 31_300
            },
            StoryRange {
                start_ms: 31_600,
                end_ms: 31_700
            },
        ]
    );
}

#[tokio::test]
async fn story_coverage_requires_the_attached_native_overlay_to_own_focus() {
    use crate::domains::ui::windows::{WindowKind, observe_window_focus};
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    state.story.visit.as_mut().unwrap().reporting = true;
    let overlay = iced::window::Id::unique();
    state.windows.set(WindowKind::PlayerOverlay, overlay);
    assert!(state.windows.activate_player_overlay());
    assert!(state.windows.finish_player_overlay_activation());
    let snapshot = state.domains.player.state.test_snapshot.as_mut().unwrap();
    snapshot.target = PlaybackTarget::MPV_INTEGRATED;
    snapshot.presenter = PresenterState::Attached;
    playing_sample(&mut state, 31_000); // the main window still owns focus
    playing_sample(&mut state, 31_100);
    drop(observe_window_focus(&mut state, overlay, true));
    state
        .domains
        .player
        .state
        .test_snapshot
        .as_mut()
        .unwrap()
        .presenter = PresenterState::AwaitingHost;
    playing_sample(&mut state, 31_200);
    playing_sample(&mut state, 31_300);
    state
        .domains
        .player
        .state
        .test_snapshot
        .as_mut()
        .unwrap()
        .presenter = PresenterState::Attached;
    playing_sample(&mut state, 31_400);
    playing_sample(&mut state, 31_500);
    assert_eq!(
        state.story.visit.as_mut().unwrap().evidence.take(),
        [StoryRange {
            start_ms: 31_400,
            end_ms: 31_500
        },]
    );
}

#[tokio::test]
async fn story_hides_unsupported_controls_and_rejects_a_replaced_attempt() {
    let (mut state, id, source) = fixture().await;
    send(
        &mut state,
        id,
        Event::Source(Err(HistoryError {
            failure: HistoryFailure::Missing,
            delivery: ferrex_player_api::history::Delivery::ReadOnly,
            status: Some(404),
            conflict: None,
        })),
    );
    assert!(!state.domains.player.state.story.available);
    state.domains.player.state.begin_playback_attempt();
    drop(synchronize(&mut state));
    let replacement = state.story.visit.as_ref().unwrap().id;
    assert_ne!(id, replacement);
    send(&mut state, id, Event::Source(Ok(source)));
    assert!(!state.domains.player.state.story.available);
}

#[tokio::test]
async fn story_back_cancels_a_preparation_and_keeps_the_parent_exactly_paused()
{
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    let before = state.domains.player.state.playback_snapshot().cloned();
    action(&mut state, Action::Open);
    action(&mut state, Action::Query("the letter".into()));
    action(&mut state, Action::Thread);
    let token = state
        .story
        .visit
        .as_ref()
        .unwrap()
        .preparing
        .as_ref()
        .unwrap()
        .token;
    assert!(state.domains.player.state.story.busy);
    assert!(intercept(&mut state, &PlayerMessage::NavigateBack).is_some());
    assert!(!state.domains.player.state.story.open);
    action(&mut state, Action::Open);
    send(
        &mut state,
        id,
        Event::Prepared(token, Ok(Preview::Empty(StoryMiss::NoMatch))),
    );
    let p = &state.domains.player.state;
    assert!(p.story.status.is_none());
    assert!(p.ordinary_observations.is_empty());
    assert_eq!(p.playback_snapshot(), before.as_ref());
    assert!(!format!("{:?}", p.story).contains("the letter"));
    assert!(
        !format!(
            "{:?}",
            PlayerMessage::Story(Action::Query("the letter".into()))
        )
        .contains("the letter")
    );
}

#[tokio::test]
async fn story_overlay_close_cancels_preparation_and_keeps_the_shell_stop() {
    use crate::domains::ui::windows::{WindowKind, controller};
    for raw_close in [false, true] {
        let (mut state, id, source) = fixture().await;
        let overlay = iced::window::Id::unique();
        state.windows.set(WindowKind::PlayerOverlay, overlay);
        assert!(state.windows.activate_player_overlay());
        assert!(state.windows.finish_player_overlay_activation());
        let snapshot =
            state.domains.player.state.test_snapshot.as_mut().unwrap();
        snapshot.target = PlaybackTarget::MPV_INTEGRATED;
        snapshot.presenter = PresenterState::Attached;
        send(&mut state, id, Event::Source(Ok(source)));
        action(&mut state, Action::Open);
        action(&mut state, Action::Recap);
        let pending = state
            .story
            .visit
            .as_ref()
            .unwrap()
            .preparing
            .as_ref()
            .unwrap()
            .abort
            .clone();

        let mut keyboard = DomainMessage::Player(PlayerMessage::Stop);
        local_input(&state, &mut keyboard);
        assert!(matches!(
            keyboard,
            DomainMessage::Player(PlayerMessage::Story(Action::Back))
        ));
        if raw_close {
            drop(controller::on_raw_window_closed(&mut state, overlay));
        } else {
            drop(controller::close_player_overlay(&mut state));
        }
        drop(synchronize(&mut state));
        assert!(pending.is_aborted());
        assert!(!state.domains.player.state.story.open);
        let mut stop = DomainMessage::Player(PlayerMessage::Stop);
        local_input(&state, &mut stop);
        assert!(matches!(stop, DomainMessage::Player(PlayerMessage::Stop)));
        assert!(intercept(&mut state, &PlayerMessage::Stop).is_none());
    }
}

#[tokio::test]
async fn changing_consent_cannot_rebind_an_open_decoder_to_a_replacement_film()
{
    for prior in ["film", ""] {
        let (mut state, id, mut source) = fixture().await;
        source.enabled = false;
        source.file_revision = prior.into();
        send(&mut state, id, Event::Source(Ok(source.clone())));
        action(&mut state, Action::Open);
        action(&mut state, Action::Enable);
        source.enabled = true;
        source.revision = "after-enabling".into();
        if !prior.is_empty() {
            source.file_revision = "different".into();
        }
        send(&mut state, id, Event::Source(Ok(source)));
        assert!(!state.domains.player.state.story.enabled);
        assert!(!state.domains.player.state.story.open);
        assert!(!state.domains.player.state.story.available);
        assert!(state.story.bound.as_ref().unwrap().revision.is_none());
    }
}

#[tokio::test]
async fn story_consent_is_explicit_and_forgetting_requires_confirmation() {
    let (mut state, id, mut source) = fixture().await;
    source.enabled = false;
    send(&mut state, id, Event::Source(Ok(source.clone())));
    action(&mut state, Action::Open);
    action(&mut state, Action::Callback);
    assert!(state.story.visit.as_ref().unwrap().requested.is_none());
    action(&mut state, Action::Enable);
    assert!(state.story.visit.as_ref().unwrap().source.is_none());
    source.enabled = true;
    source.revision = "after-enabling".into();
    send(&mut state, id, Event::Source(Ok(source)));
    action(&mut state, Action::Disable);
    assert!(state.domains.player.state.story.confirm_erase);
    action(&mut state, Action::Back);
    assert!(state.domains.player.state.story.enabled);
    assert!(!state.domains.player.state.story.confirm_erase);
    action(&mut state, Action::Disable);
    action(&mut state, Action::ConfirmErase);
    assert!(state.story.visit.as_ref().unwrap().source.is_none());
    assert!(!state.domains.player.state.story.enabled);
    state.is_authenticated = false;
    drop(synchronize(&mut state));
    assert!(state.story.visit.is_none());
    assert!(!state.domains.player.state.story.open);
}

#[tokio::test]
async fn story_allows_only_the_current_parent_eof_during_a_pause_request() {
    use ferrex_player_playback::contract::EndReason;
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    action(&mut state, Action::Open);
    action(&mut state, Action::Recap);
    let player = &mut state.domains.player.state;
    let attempt = player.playback_attempt;
    let generation = player.playback_generation;
    let mut terminal = player.playback_snapshot().unwrap().clone();
    terminal.state = PlaybackState::Ended;
    terminal.end_reason = Some(EndReason::Eof);
    terminal.last_sequence = Some(EventSequence::new(43));
    player.pending_eof = Some((attempt, terminal));
    let eof = |sequence| PlayerMessage::PlaybackEnded {
        attempt,
        generation,
        sequence,
    };
    assert!(intercept(&mut state, &eof(42)).is_some());
    assert!(state.domains.player.state.story.open);
    assert!(intercept(&mut state, &eof(43)).is_none());
    assert!(!state.domains.player.state.story.open);
    assert!(state.story.visit.as_ref().unwrap().preparing.is_none());
    assert!(
        state
            .domains
            .player
            .state
            .admits_playback_end(attempt, generation, 43)
    );
}

#[tokio::test]
async fn story_closing_the_panel_retains_only_the_unfinished_draft() {
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    action(&mut state, Action::Open);
    let editor = &mut state.domains.player.state.story.edits;
    editor.marking = Some(10_000);
    editor.draft.push(edit::Scene {
        source: 0,
        start_ms: 5_000,
        end_ms: 7_000,
    });
    editor.name = "Private title".into();
    editor.selected = Some(Uuid::new_v4());
    editor.review = Some((1, 80_000));
    editor.other_cut = true;
    editor.adjustments.push("review".into());
    editor.review_index = 1;
    let mut visit = state.story.visit.take().unwrap();
    visit.close(&mut state);
    let editor = &state.domains.player.state.story.edits;
    assert!(editor.name.is_empty() && editor.selected.is_none());
    assert!(editor.review.is_none() && !editor.other_cut);
    assert!(editor.adjustments.is_empty());
    assert_eq!(editor.review_index, 0);
    assert_eq!(editor.marking, Some(10_000));
    assert_eq!(editor.draft.len(), 1);
}

#[tokio::test]
async fn story_server_can_withhold_management_under_a_full_login() {
    let (mut state, id, mut source) = fixture().await;
    assert!(state.companion_api.story_management_allowed());
    source.can_manage = false;
    send(&mut state, id, Event::Source(Ok(source)));
    action(&mut state, Action::Open);
    action(&mut state, Action::Disable);
    action(&mut state, Action::Edit(EditAction::Open));
    let story = &state.domains.player.state.story;
    assert!(!story.can_manage && !story.confirm_erase && !story.edits.open);
    assert!(
        story
            .choices()
            .iter()
            .any(|(action, _)| *action == Action::Callback)
    );
}

#[tokio::test]
async fn story_pin_login_retains_replays_without_consent_or_edit_commands() {
    use ferrex_core::domain::users::auth::domain::value_objects::SessionScope;
    let (mut state, id, mut source) = fixture().await;
    let mut token = state.companion_api.get_token().await.unwrap();
    token.scope = SessionScope::Playback;
    state.companion_api.set_refreshed_token(token).await;
    source.enabled = false;
    send(&mut state, id, Event::Source(Ok(source.clone())));
    action(&mut state, Action::Open);
    let story = &state.domains.player.state.story;
    assert!(!story.can_manage);
    assert!(story.description().contains("full access"));
    assert_eq!(story.choices(), [(Action::Back, "Back")]);
    action(&mut state, Action::Enable);
    assert!(!state.story.visit.as_ref().unwrap().saving);
    source.enabled = true;
    send(&mut state, id, Event::Source(Ok(source)));
    action(&mut state, Action::Edit(EditAction::Open));
    action(&mut state, Action::Disable);
    action(&mut state, Action::ConfirmErase);
    let story = &state.domains.player.state.story;
    assert!(story.enabled && !story.confirm_erase && !story.edits.open);
    assert_eq!(
        story
            .choices()
            .into_iter()
            .map(|(action, _)| action)
            .collect::<Vec<_>>(),
        [
            Action::Callback,
            Action::Recap,
            Action::Thread,
            Action::BrowseThreads,
            Action::Back
        ]
    );
    assert!(crate::domains::settings::story::panel(&state).is_none());
    action(&mut state, Action::Recap);
    assert!(state.domains.player.state.story.busy);
}

#[tokio::test]
async fn story_hidden_controls_wake_on_first_click_without_toggling_playback() {
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    action(&mut state, Action::Open);
    let controls = &mut state.domains.player.state.story;
    controls.replay = Some(ferrex_player_playback::story::Replay {
        clips: 1,
        elapsed_ms: 6_000,
        duration_ms: 10_000,
        moments: vec![],
        paused: false,
        captions: None,
    });
    controls.show_replay_controls(Instant::now() - Duration::from_secs(5));
    assert!(!controls.replay_controls_visible());
    let local = |state: &State, message| {
        let mut event = DomainMessage::Player(message);
        local_input(state, &mut event);
        event
    };
    assert!(matches!(
        local(&state, PlayerMessage::VideoClicked),
        DomainMessage::Player(PlayerMessage::ShowControls)
    ));
    assert!(matches!(
        local(&state, PlayerMessage::PlayPause),
        DomainMessage::Player(PlayerMessage::Story(Action::Pause))
    ));
    let controls = &mut state.domains.player.state.story;
    controls.replay.as_mut().unwrap().paused = true;
    assert!(controls.replay_controls_visible());
    assert!(matches!(
        local(&state, PlayerMessage::VideoClicked),
        DomainMessage::Player(PlayerMessage::Story(Action::Pause))
    ));
    let controls = &mut state.domains.player.state.story;
    controls.shared = true;
    controls.replay.as_mut().unwrap().paused = false;
    controls.show_replay_controls(Instant::now());
    assert!(controls.replay_controls_visible());
    assert!(matches!(
        local(&state, PlayerMessage::VideoClicked),
        DomainMessage::Player(PlayerMessage::ShowControls)
    ));
}

#[tokio::test]
async fn story_releases_controls_before_handoff_and_leaves_untitled_playback() {
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    action(&mut state, Action::Open);
    let mut input = DomainMessage::Player(PlayerMessage::NavigateBack);
    local_input(&state, &mut input);
    assert!(matches!(
        input,
        DomainMessage::Player(PlayerMessage::Story(Action::Back))
    ));
    state.playback_runtime.dispatching = Some(Uuid::new_v4());
    drop(synchronize(&mut state));
    assert!(!state.domains.player.state.story.open);
    assert!(state.story.visit.is_none());
    state.playback_runtime.dispatching = None;
    for untitled in [Untitled::Catalog, Untitled::Trailer("Trailer".into())] {
        state.domains.player.state.untitled = Some(untitled);
        assert!(eligible(&state).is_none());
    }
    state.domains.player.state.untitled = None;
    state.domains.player.state.ordinary_recovery_pending = true;
    assert!(eligible(&state).is_none());
    state.domains.player.state.ordinary_recovery_pending = false;
    assert!(eligible(&state).is_some());
}

#[tokio::test]
async fn a_pending_seek_cannot_become_a_story_return_point() {
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    let p = &mut state.domains.player.state;
    p.channel_seek_after = Some(EventSequence::new(41));
    p.test_snapshot
        .as_mut()
        .unwrap()
        .capabilities
        .correlated_seek = true;
    assert!(ReturnPoint::capture(p, true).is_none());
    action(&mut state, Action::Open);
    assert!(!state.domains.player.state.story.open);
    let p = &mut state.domains.player.state;
    p.test_snapshot
        .as_mut()
        .unwrap()
        .last_seek_completion_sequence = Some(EventSequence::new(42));
    assert!(ReturnPoint::capture(p, true).is_some());
    action(&mut state, Action::Open);
    assert!(state.domains.player.state.story.open);
}

#[tokio::test]
async fn story_return_is_fenced_by_exact_position_file_and_attempt() {
    let (mut state, _, _) = fixture().await;
    let p = &mut state.domains.player.state;
    let point = ReturnPoint::capture(p, true).unwrap();
    assert_eq!(point.position_ms(), 30_123);
    assert!(point.still_paused(p));
    let tracks = &mut p.test_snapshot.as_mut().unwrap().tracks;
    let id = ferrex_player_playback::contract::TrackId::new("dub");
    tracks
        .audio
        .push(ferrex_player_playback::contract::AudioTrack {
            id: id.clone(),
            language: Some("eng".into()),
            title: None,
            codec: None,
            channels: Some(2),
            sample_rate: None,
            is_default: true,
            is_forced: false,
            playable: true,
            role: Default::default(),
        });
    tracks.selected_audio = Some(id);
    assert!(!point.still_paused(p));
    p.test_snapshot.as_mut().unwrap().tracks = Default::default();
    assert!(point.still_paused(p));
    let original = p.current_media.as_ref().unwrap().id;
    p.current_media.as_mut().unwrap().id = Uuid::new_v4();
    assert!(!point.still_paused(p));
    p.current_media.as_mut().unwrap().id = original;
    p.test_snapshot.as_mut().unwrap().position = Duration::from_millis(30_124);
    assert!(!point.still_paused(p));
    p.test_snapshot.as_mut().unwrap().position = Duration::from_millis(30_123);
    p.begin_playback_attempt();
    assert!(!point.still_paused(p));
    assert!(!point.restore(p));
}

#[tokio::test]
async fn story_authoring_and_import_are_explicit_and_late_results_are_ignored()
{
    use EditAction as E;
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    action(&mut state, Action::Open);
    action(&mut state, Action::Edit(E::Open));
    let token = |state: &State| {
        state
            .story
            .visit
            .as_ref()
            .unwrap()
            .preparing
            .as_ref()
            .unwrap()
            .token
    };
    let listing = token(&state);
    send(
        &mut state,
        id,
        Event::Edited(listing, Ok(edits::Outcome::Library(vec![]))),
    );
    action(&mut state, Action::Edit(E::Compose));
    action(&mut state, Action::Edit(E::Recent));
    assert_eq!(
        state.domains.player.state.story.edits.draft,
        vec![edit::Scene {
            source: 0,
            start_ms: 18_123,
            end_ms: 30_123,
        }]
    );
    action(&mut state, Action::Edit(E::Save));
    let pending = token(&state);
    action(&mut state, Action::Back);
    let item = edit::Saved {
        id: Uuid::new_v4(),
        name: "Twelve seconds".to_owned(),
        links: 0,
        duration_ms: 12_000,
        revision: 3,
        position_ms: 8000,
    };
    send(
        &mut state,
        id,
        Event::Edited(pending, Ok(edits::Outcome::Saved(item.clone()))),
    );
    assert!(state.domains.player.state.story.edits.saved.is_empty());
    action(&mut state, Action::Back);
    action(&mut state, Action::Back);
    action(&mut state, Action::Edit(E::Open));
    let listing = token(&state);
    send(
        &mut state,
        id,
        Event::Edited(listing, Ok(edits::Outcome::Library(vec![item.clone()]))),
    );
    action(&mut state, Action::Edit(E::Select(item.id)));
    let controls = &state.domains.player.state.story;
    assert!(controls.description().contains("unseen"));
    assert_eq!(controls.choices()[0].0, Action::Back);
    action(&mut state, Action::Edit(E::Delete));
    assert_eq!(
        state.domains.player.state.story.choices()[0].0,
        Action::Back
    );
    action(&mut state, Action::Back);
    assert!(state.domains.player.state.story.edits.selection().is_some());
    action(&mut state, Action::Edit(E::Play));
    assert!(state.story.visit.as_ref().unwrap().preparing.is_some());
    action(&mut state, Action::Back);
    assert!(state.story.visit.as_ref().unwrap().preparing.is_none());
    assert!(state.domains.player.state.story.replay.is_none());
}

#[tokio::test]
async fn the_remote_can_follow_a_played_phrase_and_drop_a_late_list() {
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    action(&mut state, Action::Open);
    let token = |s: &State| {
        s.story
            .visit
            .as_ref()
            .unwrap()
            .preparing
            .as_ref()
            .unwrap()
            .token
    };
    action(&mut state, Action::BrowseThreads);
    let old = token(&state);
    action(&mut state, Action::Back);
    action(&mut state, Action::Open);
    action(&mut state, Action::BrowseThreads);
    let new = token(&state);
    send(
        &mut state,
        id,
        Event::Threads(old, Ok(vec!["stale".into()])),
    );
    assert!(state.domains.player.state.story.threads.is_empty());
    send(
        &mut state,
        id,
        Event::Threads(new, Ok(vec!["blue envelope".into()])),
    );
    let panel = &state.domains.player.state.story;
    assert_eq!(panel.label(&panel.choices()[0].0, ""), "blue envelope");
    action(&mut state, Action::Follow(10));
    assert!(!state.domains.player.state.story.busy);
    let before = state.domains.player.state.story.choices();
    action(&mut state, Action::Follow(0));
    let controls = &state.domains.player.state.story;
    assert_eq!(controls.choices(), before);
    assert!(
        controls.busy && controls.disabled_reason(&Action::Follow(0)).is_some()
    );
    let request = token(&state);
    send(&mut state, id, Event::Prepared(request, Err(())));
    let controls = &state.domains.player.state.story;
    assert_eq!(controls.choices(), before);
    assert!(!controls.busy && controls.status.is_some());
    assert_eq!(controls.threads, ["blue envelope"]);
    action(&mut state, Action::Follow(0));
    action(&mut state, Action::Back);
    assert!(!state.domains.player.state.story.open);
    assert!(state.domains.player.state.story.threads.is_empty());
}

#[tokio::test]
async fn a_rewind_disarms_a_thread_that_could_now_reveal_later_dialogue() {
    for (ceiling, allowed) in [(30_123, true), (18_000, true), (30_124, false)]
    {
        let (mut state, id, source) = fixture().await;
        send(&mut state, id, Event::Source(Ok(source.clone())));
        let visit = state.story.visit.as_mut().unwrap();
        visit.continuation = Some(StoryPreview {
            file_id: source.file_id,
            revision: source.revision,
            position_ms: ceiling,
            mode: StoryMode::Thread,
            include_earlier: false,
            query: Some("envelope".to_string()),
            offset: 5,
            language: None,
            audio_language: None,
        });
        state.domains.player.state.story.more = true;
        action(&mut state, Action::Open);
        assert_eq!(state.domains.player.state.story.more, allowed);
        assert_eq!(
            state.story.visit.as_ref().unwrap().continuation.is_some(),
            allowed
        );
        action(&mut state, Action::More);
        assert_eq!(
            state.story.visit.as_ref().unwrap().preparing.is_some(),
            allowed
        );
    }
}

#[tokio::test]
async fn edit_scene_chooser_keeps_occurrences_and_the_original_resume_point_separate()
 {
    use EditAction as E;
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    action(&mut state, Action::Open);
    action(&mut state, Action::Edit(E::Open));
    let token = |state: &State| {
        state
            .story
            .visit
            .as_ref()
            .unwrap()
            .preparing
            .as_ref()
            .unwrap()
            .token
    };
    let item = edit::Saved {
        id: Uuid::new_v4(),
        name: "An exchange".to_owned(),
        links: 0,
        duration_ms: 13_000,
        revision: 3,
        position_ms: 8_100,
    };
    let listing = token(&state);
    send(
        &mut state,
        id,
        Event::Edited(listing, Ok(edits::Outcome::Library(vec![item.clone()]))),
    );
    action(&mut state, Action::Edit(E::Select(item.id)));
    action(&mut state, Action::Edit(E::Chapters));
    let chapters = token(&state);
    let manifest = edit::Manifest {
        version: edit::VERSION,
        editions: vec![edit::Edition {
            sha256: "a".repeat(64),
            duration_ms: 50_000,
            work: edit::Work::Episode {
                series_tmdb_id: 42,
                season: 1,
                episode: 2,
            },
        }],
        instructions: edit::Instructions {
            scenes: vec![
                edit::Scene {
                    source: 0,
                    start_ms: 1_000,
                    end_ms: 4_000,
                },
                edit::Scene {
                    source: 0,
                    start_ms: 30_000,
                    end_ms: 35_000,
                },
            ],
            order: vec![1, 0, 1],
            links: vec![],
        },
    };
    send(
        &mut state,
        id,
        Event::Edited(chapters, Ok(edits::Outcome::Chapters(manifest))),
    );
    let controls = &state.domains.player.state.story;
    assert!(controls.description().contains("unseen"));
    assert_eq!(controls.choices()[0].0, Action::Back);
    assert_eq!(controls.edits.start(&E::FromScene(0)), Some(0));
    assert_eq!(controls.edits.start(&E::FromScene(1)), Some(5_000));
    assert_eq!(controls.edits.start(&E::FromScene(2)), Some(8_000));
    assert_eq!(controls.edits.start(&E::FromScene(3)), None);
    assert_eq!(controls.edits.start(&E::Play), Some(8_100));
    assert_eq!(
        controls.label(&Action::Edit(E::FromScene(2)), ""),
        "Scene 3  ·  0:08  ·  S1 E2"
    );
    action(&mut state, Action::Edit(E::FromScene(1)));
    assert!(state.story.visit.as_ref().unwrap().preparing.is_some());
    action(&mut state, Action::Back);
    action(&mut state, Action::Back);
    let controls = &state.domains.player.state.story;
    assert_eq!(controls.edits.selection(), Some(&item));
    assert!(controls.edits.chapters.is_empty());
    assert_eq!(
        state
            .domains
            .player
            .state
            .playback_snapshot()
            .unwrap()
            .position,
        Duration::from_millis(30_123)
    );
}

#[tokio::test]
async fn a_rejected_report_never_switches_the_old_decoder_to_a_new_file_revision()
 {
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source.clone())));
    action(&mut state, Action::Open);
    let mut visit = state.story.visit.take().unwrap();
    let task = visit.receive(
        &mut state,
        Event::Report(
            source.revision,
            Err(HistoryError {
                failure: HistoryFailure::Conflict,
                delivery: ferrex_player_api::history::Delivery::ReadOnly,
                status: Some(409),
                conflict: None,
            }),
        ),
    );
    assert!(iced_runtime::task::into_stream(task).is_none());
    state.story.visit = Some(visit);
    drop(synchronize(&mut state));
    let old = state.story.visit.as_ref().unwrap();
    assert_eq!(old.id, id);
    assert!(old.source.is_none());
    assert!(!old.reporting);
    assert!(!state.domains.player.state.story.available);
    assert!(!state.domains.player.state.story.open);
    state.playback_runtime.dispatching = Some(Uuid::new_v4());
    drop(synchronize(&mut state));
    state.playback_runtime.dispatching = None;
    drop(synchronize(&mut state));
    assert!(state.story.visit.is_none());
    state.domains.player.state.begin_playback_attempt();
    drop(synchronize(&mut state));
    assert_ne!(state.story.visit.as_ref().unwrap().id, id);
}

#[tokio::test]
async fn a_new_visit_on_the_same_decoder_must_observe_the_original_source() {
    let (mut state, id, mut source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source.clone())));
    for changed in [false, true] {
        state.playback_runtime.dispatching = Some(Uuid::new_v4());
        drop(synchronize(&mut state));
        state.playback_runtime.dispatching = None;
        drop(synchronize(&mut state));
        let next = state.story.visit.as_ref().unwrap().id;
        assert_ne!(next, id);
        if changed {
            source.revision = "replacement".into();
        }
        send(&mut state, next, Event::Source(Ok(source.clone())));
        assert_eq!(state.domains.player.state.story.enabled, !changed);
        assert_eq!(
            state.story.visit.as_ref().unwrap().source.is_some(),
            !changed
        );
    }
}

#[tokio::test]
async fn story_keeps_local_volume_controls_and_blocks_seeks_while_open() {
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    action(&mut state, Action::Open);
    assert!(state.domains.player.state.story.open);
    for message in [
        PlayerMessage::SetVolume(0.35),
        PlayerMessage::AdjustVolume(-0.05),
        PlayerMessage::SetMuted(true),
        PlayerMessage::ToggleMute,
    ] {
        assert!(intercept(&mut state, &message).is_none());
    }
    assert!(intercept(&mut state, &PlayerMessage::SeekRelative(12.)).is_some());
    let player = &state.domains.player.state;
    assert_eq!(
        player.playback_snapshot().unwrap().position,
        Duration::from_millis(30_123)
    );
}

#[tokio::test]
async fn story_no_answer_keeps_the_player_in_place_and_offers_a_next_step() {
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    action(&mut state, Action::Open);
    for (reason, hint) in [
        (StoryMiss::NoCoverage, "Story on"),
        (StoryMiss::NoDialogue, "Catch me up"),
        (StoryMiss::NoRecentLine, "15 seconds"),
        (StoryMiss::NoMatch, "No matching"),
        (StoryMiss::AudioUnavailable, "audio language"),
    ] {
        action(&mut state, Action::Callback);
        let token = state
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
            Event::Prepared(token, Ok(Preview::Empty(reason))),
        );
        let p = &state.domains.player.state;
        assert!(p.story.open && !p.story.busy && p.story.replay.is_none());
        assert!(p.story.status.unwrap().contains(hint));
        assert!(p.playback_snapshot().unwrap().is_paused());
        assert!(p.ordinary_observations.is_empty());
    }
}

#[tokio::test]
async fn story_suggested_search_needs_a_choice_and_clears_on_back() {
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    action(&mut state, Action::Open);
    for select in [false, true] {
        action(&mut state, Action::Callback);
        let token = state
            .story
            .visit
            .as_ref()
            .unwrap()
            .preparing
            .as_ref()
            .unwrap()
            .token;
        let answer =
            Preview::Suggestions(vec!["compass".into(), "station".into()]);
        send(&mut state, id, Event::Prepared(token, Ok(answer)));
        let p = &state.domains.player.state;
        assert!(p.story.status.unwrap().contains("No clear match"));
        assert_eq!(p.story.threads, ["compass", "station"]);
        assert!(!p.story.busy && p.story.replay.is_none());
        assert!(p.playback_snapshot().unwrap().is_paused());
        assert!(p.ordinary_observations.is_empty());
        assert!(!format!("{:?}", p.story).contains("compass"));
        if select {
            action(&mut state, Action::Follow(1));
            let story = &state.domains.player.state.story;
            assert!(story.busy);
            assert_eq!(story.threads, ["compass", "station"]);
            action(&mut state, Action::Back);
        } else {
            action(&mut state, Action::Back);
            assert!(state.domains.player.state.story.open);
            assert!(state.domains.player.state.story.status.is_none());
        }
        assert!(state.domains.player.state.story.threads.is_empty());
    }
}

#[tokio::test]
async fn shell_back_closes_the_top_story_panel_before_leaving_the_player() {
    use crate::domains::ui::{shell_ui::UiShellMessage, update::update_ui};
    let (mut state, id, source) = fixture().await;
    send(&mut state, id, Event::Source(Ok(source)));
    action(&mut state, Action::Open);
    state.domains.player.state.story.threads = vec!["blue envelope".into()];
    let back = |state: &mut State| {
        drop(update_ui(
            state,
            UiMessage::Shell(UiShellMessage::NavigateBack),
        ));
        assert!(matches!(state.domains.ui.state.view, ViewState::Player));
        assert_eq!(state.story.visit.as_ref().unwrap().id, id);
        assert_eq!(
            state
                .domains
                .player
                .state
                .playback_snapshot()
                .unwrap()
                .position,
            Duration::from_millis(30_123)
        );
    };
    back(&mut state);
    assert!(state.domains.player.state.story.threads.is_empty());
    assert!(state.domains.player.state.story.open);
    back(&mut state);
    assert!(!state.domains.player.state.story.open);
}

#[tokio::test]
async fn story_input_is_an_opted_in_control_gesture_and_a_completed_local_seek()
{
    use ferrex_player_playback::contract::{
        PlaybackEvent, PlaybackEventEnvelope, reduce_event,
    };
    let (mut state, id, mut source) = fixture().await;
    source.tools = true;
    send(&mut state, id, Event::Source(Ok(source)));
    playing_sample(&mut state, 31_000);
    let input = |s: &State| {
        s.story
            .visit
            .as_ref()
            .unwrap()
            .navigation
            .input
            .map(|v| v.0)
    };
    for action in [
        PlayerMessage::PlayPause,
        PlayerMessage::Pause,
        PlayerMessage::Play,
    ] {
        drop(intercept(&mut state, &action));
        assert_eq!(input(&state), None);
    }
    drop(intercept(&mut state, &PlayerMessage::SeekRelative(30.)));
    assert_eq!(input(&state), None);
    let snapshot = state.domains.player.state.test_snapshot.as_mut().unwrap();
    let event = PlaybackEventEnvelope {
        generation: snapshot.generation,
        sequence: EventSequence::new(31_020),
        event: PlaybackEvent::SeekCompleted {
            position: Duration::from_secs(61),
        },
    };
    let _ = reduce_event(snapshot, event);
    playing_sample(&mut state, 61_150);
    assert_eq!(input(&state), Some(31_000));
    drop(intercept(&mut state, &PlayerMessage::AdjustVolume(-0.05)));
    assert_eq!(input(&state), Some(61_150));
    state.windows.focused = None;
    playing_sample(&mut state, 61_400);
    drop(intercept(&mut state, &PlayerMessage::AdjustVolume(0.05)));
    assert_eq!(input(&state), Some(61_150));
}

#[tokio::test]
async fn story_direct_replay_first_visit_explains_missing_track_and_never_enrolls()
 {
    let (mut state, id, mut source) = fixture().await;
    source.enabled = false;
    source.tools = true;
    send(&mut state, id, Event::Source(Ok(source)));
    playing_sample(&mut state, 31_000);
    drop(intercept(&mut state, &PlayerMessage::AdjustVolume(0.05)));
    let visit = state.story.visit.as_mut().unwrap();
    assert!(
        visit.navigation.input.is_none() && visit.evidence.take().is_empty()
    );
    visit
        .navigation
        .miss(&mut state.domains.player.state, StoryMiss::NoTextTrack);
    playing_sample(&mut state, 31_100);
    assert_eq!(
        state
            .domains
            .player
            .state
            .story
            .disabled_reason(&Action::Exchange),
        Some(guidance(StoryMiss::NoTextTrack))
    );
    assert!(!state.domains.player.state.story.enabled);
}

/// Its scenes are places in the title's own file.
#[tokio::test]
async fn story_is_gone_while_another_file_plays() {
    use crate::domains::player::view::tests::{ALL, answer, opened};
    let (mut state, ..) = fixture().await;
    assert!(state.story.visit.is_some());
    for (plays, there) in [(1, false), (0, true)] {
        let source = opened(&answer(plays, &ALL)).await;
        state.domains.player.state.set_playback_source(source);
        drop(synchronize(&mut state));
        assert_eq!(state.story.visit.is_some(), there);
    }
}
