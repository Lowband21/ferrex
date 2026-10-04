//! Playback return/cancellation contracts at the UI-to-player reducer boundary.
//! These tests run no renderer, source resolution, media engine, or network.
use std::sync::Arc;

use ferrex_core::player_prelude::{EpisodeID, LibraryId, SeasonID, SeriesID};
use ferrex_model::MediaID;
use ferrex_player_api::{services::api::ApiService, testing::TestApiService};
use ferrex_player_auth::{AuthenticationFlow, types::AuthenticationMode};
use ferrex_player_playback::{
    contract::{BackendRequest, PlaybackTarget},
    update::PlaybackStartMode,
};
use futures::StreamExt;
use iced::{
    Rectangle, Task, Vector,
    advanced::widget::operation::scrollable::{
        AbsoluteOffset, RelativeOffset, Scrollable,
    },
};
use uuid::Uuid;

use super::{PlaybackMessage, origin, update_playback_ui};
use crate::{
    common::messages::{CrossDomainEvent, DomainMessage, DomainUpdateResult},
    domains::{
        player::{messages::PlayerMessage, update::update_player},
        ui::{
            messages::UiMessage,
            shell_ui::{Scope, UiShellMessage, update_shell_ui},
            tabs::TabId,
            types::ViewState,
            views::{
                detail::desktop_detail_scrollable_id,
                virtual_carousel::types::CarouselKey,
            },
        },
    },
    infra::api_types::LibraryType,
    state::State,
};

const SCROLL_Y: f32 = 618.5;
const EPISODE: EpisodeID = EpisodeID(Uuid::from_u128(0x301));
const SERIES: SeriesID = SeriesID(Uuid::from_u128(0x302));
const SEASON: SeasonID = SeasonID(Uuid::from_u128(0x303));
const LIBRARY: LibraryId = LibraryId(Uuid::from_u128(0x304));

async fn fixture() -> State {
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let user = api.fetch_current_user().await.unwrap();
    let mut state = State::new("http://127.0.0.1:9".into());
    state.api_service = api.clone();
    state.domains.media.state.api_service = Some(api);
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user,
        mode: AuthenticationMode::Online,
    };
    state
        .tab_manager
        .register_library(LIBRARY, LibraryType::Series);
    assert!(state.tab_manager.set_active_tab(TabId::Library(LIBRARY)));
    let ui = &mut state.domains.ui.state;
    ui.view = ViewState::EpisodeDetail {
        episode_id: EPISODE,
        backdrop_handle: None,
    };
    ui.navigation_history = vec![
        ViewState::Library,
        ViewState::SeriesDetail {
            series_id: SERIES,
            backdrop_handle: None,
        },
        ViewState::SeasonDetail {
            series_id: SERIES,
            season_id: SEASON,
            backdrop_handle: None,
        },
    ];
    ui.scope = Scope::Library(LIBRARY);
    ui.current_library_id = Some(LIBRARY);
    ui.background_shader_state.scroll_offset = SCROLL_Y;
    let anchor = CarouselKey::DetailEpisodeSiblings(SEASON.to_uuid());
    ui.carousel_focus.set_keyboard_active(Some(anchor.clone()));
    ui.carousel_focus.set_hovered(Some(anchor));
    state
}

fn assert_origin_restored(state: &State) {
    let ui = &state.domains.ui.state;
    assert!(
        matches!(ui.view, ViewState::EpisodeDetail { episode_id, .. } if episode_id == EPISODE)
    );
    assert!(matches!(ui.navigation_history.as_slice(), [
        ViewState::Library,
        ViewState::SeriesDetail { series_id, .. },
        ViewState::SeasonDetail { series_id: season_series, season_id, .. }
    ] if *series_id == SERIES && *season_series == SERIES && *season_id == SEASON));
    assert_eq!(ui.scope, Scope::Library(LIBRARY));
    assert_eq!(ui.current_library_id, Some(LIBRARY));
    assert_eq!(state.tab_manager.active_tab_id(), TabId::Library(LIBRARY));
    assert_eq!(ui.background_shader_state.scroll_offset, SCROLL_Y);
    assert_eq!(
        ui.carousel_focus.keyboard_active_key,
        Some(CarouselKey::DetailEpisodeSiblings(SEASON.to_uuid()))
    );
    assert!(
        ui.carousel_focus.hovered_key.is_none(),
        "return must not revive stale hover"
    );
    assert!(
        ui.playback_origin.is_none(),
        "one return consumes the captured origin"
    );
}

#[derive(Default)]
struct ScrollReceiver(Vec<AbsoluteOffset<Option<f32>>>);

impl Scrollable for ScrollReceiver {
    fn snap_to(&mut self, _: RelativeOffset<Option<f32>>) {
        panic!("exact return requires an absolute offset");
    }
    fn scroll_to(&mut self, offset: AbsoluteOffset<Option<f32>>) {
        self.0.push(offset);
    }
    fn scroll_by(&mut self, _: AbsoluteOffset, _: Rectangle, _: Rectangle) {
        panic!("return must not add its offset to the current position");
    }
}

async fn assert_exact_detail_scroll(task: Task<DomainMessage>) {
    let mut stream = iced_runtime::task::into_stream(task)
        .expect("return must restore the actual scrollable widget, not only bookkeeping");
    let mut target = ScrollReceiver::default();
    let mut unrelated = ScrollReceiver::default();
    let mut operations = 0;
    while let Some(action) = stream.next().await {
        let iced_runtime::Action::Widget(mut operation) = action else {
            panic!("detail return must not schedule playback or navigation");
        };
        operations += 1;
        operation.scrollable(
            Some(&iced::widget::Id::new("unrelated-scrollable")),
            Rectangle::default(),
            Rectangle::default(),
            Vector::ZERO,
            &mut unrelated,
        );
        operation.scrollable(
            Some(&desktop_detail_scrollable_id()),
            Rectangle::default(),
            Rectangle::default(),
            Vector::ZERO,
            &mut target,
        );
    }
    assert_eq!(operations, 1);
    assert!(unrelated.0.is_empty());
    assert_eq!(
        target.0,
        [AbsoluteOffset {
            x: Some(0.0),
            y: Some(SCROLL_Y)
        }]
    );
}

fn assert_inert(result: DomainUpdateResult) {
    assert!(result.events.is_empty());
    assert_eq!(result.task.units(), 0);
}

async fn complete_ordinary_back(state: &mut State, exit: DomainUpdateResult) {
    assert!(exit.events.is_empty());
    let cancelled = state.domains.player.state.playback_attempt;
    let mut stream = iced_runtime::task::into_stream(exit.task).unwrap();
    let Some(iced_runtime::Action::Output(DomainMessage::Player(
        PlayerMessage::ResetAttempt(reset),
    ))) = stream.next().await
    else {
        panic!("pending Back must queue a fenced player reset first")
    };
    assert_eq!(reset, cancelled);
    let reset_result = update_player(state, PlayerMessage::ResetAttempt(reset));
    assert!(
        reset_result
            .events
            .iter()
            .any(|e| matches!(e, CrossDomainEvent::PlaybackExited))
    );
    assert_eq!(reset_result.task.units(), 0);
    let Some(iced_runtime::Action::Output(DomainMessage::Ui(
        UiMessage::Playback(terminal),
    ))) = stream.next().await
    else {
        panic!("reset must be followed by terminal UI navigation")
    };
    assert!(
        matches!(terminal, PlaybackMessage::NavigateAfterPlayback { attempt, home: false } if attempt == cancelled)
    );
    let restored = update_playback_ui(state, terminal);
    assert!(stream.next().await.is_none());
    assert_origin_restored(state);
    assert_exact_detail_scroll(restored.task).await;
}

#[tokio::test]
async fn finished_playback_returns_exact_episode_history_and_nonzero_scroll() {
    let mut state = fixture().await;
    origin::capture(&mut state);
    let attempt = state.domains.player.state.begin_playback_attempt().unwrap();
    state.domains.ui.state.view = ViewState::LoadingVideo {
        url: "fixture".into(),
    };
    state.domains.ui.state.view = ViewState::Player;
    state.domains.ui.state.navigation_history = vec![ViewState::Player];
    state.domains.ui.state.scope = Scope::Home;
    state.domains.ui.state.background_shader_state.scroll_offset = 0.0;
    state.domains.ui.state.carousel_focus.clear_all();
    assert!(state.tab_manager.set_active_tab(TabId::Home));
    state.domains.player.state.reset();

    let result = update_playback_ui(
        &mut state,
        PlaybackMessage::NavigateAfterPlayback {
            attempt,
            home: false,
        },
    );
    assert!(result.events.is_empty());
    assert_origin_restored(&state);
    assert_exact_detail_scroll(result.task).await;
}

#[tokio::test]
async fn continuation_capture_keeps_the_first_detail_origin() {
    let mut state = fixture().await;
    origin::capture(&mut state);
    let attempt = state.domains.player.state.begin_playback_attempt().unwrap();
    for view in [
        ViewState::LoadingVideo {
            url: "fixture".into(),
        },
        ViewState::Player,
    ] {
        state.domains.ui.state.view = view;
        state.domains.ui.state.background_shader_state.scroll_offset = 0.0;
        origin::capture(&mut state);
    }
    // A missing fixture row emits no source request; continuation still exercises
    // the actual UI branch and must not rotate the attempt or replace the caller.
    let result = update_playback_ui(
        &mut state,
        PlaybackMessage::ContinueMedia {
            media_id: MediaID::Episode(EpisodeID(Uuid::from_u128(0x305))),
            mode: PlaybackStartMode::Internal,
            attempt,
        },
    );
    assert_inert(result);
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    state.domains.player.state.reset();
    let result = update_playback_ui(
        &mut state,
        PlaybackMessage::NavigateAfterPlayback {
            attempt,
            home: false,
        },
    );
    assert_origin_restored(&state);
    assert_exact_detail_scroll(result.task).await;
}

#[tokio::test]
async fn older_finished_attempt_cannot_interrupt_a_new_pending_launch() {
    let mut state = fixture().await;
    origin::capture(&mut state);
    let old = state.domains.player.state.begin_playback_attempt().unwrap();
    state.domains.player.state.reset();
    let current = state.domains.player.state.begin_playback_attempt().unwrap();
    state.domains.ui.state.view = ViewState::LoadingVideo {
        url: "new launch".into(),
    };
    assert_inert(update_playback_ui(
        &mut state,
        PlaybackMessage::NavigateAfterPlayback {
            attempt: old,
            home: false,
        },
    ));
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::LoadingVideo { .. }
    ));
    assert!(state.domains.ui.state.playback_origin.is_some());
    assert_eq!(state.domains.player.state.playback_attempt, current);
}

#[tokio::test]
async fn duplicate_terminal_return_does_not_pop_restored_browse_history() {
    let mut state = fixture().await;
    origin::capture(&mut state);
    let attempt = state.domains.player.state.begin_playback_attempt().unwrap();
    state.domains.ui.state.view = ViewState::Player;
    state.domains.player.state.reset();
    let first = update_playback_ui(
        &mut state,
        PlaybackMessage::NavigateAfterPlayback {
            attempt,
            home: false,
        },
    );
    assert_origin_restored(&state);
    assert_exact_detail_scroll(first.task).await;
    assert_inert(update_playback_ui(
        &mut state,
        PlaybackMessage::NavigateAfterPlayback {
            attempt,
            home: false,
        },
    ));
    assert_origin_restored(&state);
}

#[tokio::test]
async fn completed_return_cannot_restore_an_old_user_server_or_api_context() {
    for change in 0..3 {
        let mut state = fixture().await;
        origin::capture(&mut state);
        let attempt =
            state.domains.player.state.begin_playback_attempt().unwrap();
        state.domains.player.state.reset();
        state.domains.ui.state.view = ViewState::Library;
        state.domains.ui.state.navigation_history.clear();
        state.domains.ui.state.background_shader_state.scroll_offset = 12.0;
        match change {
            0 => {
                let AuthenticationFlow::Authenticated { user, .. } =
                    &mut state.domains.auth.state.auth_flow
                else {
                    unreachable!()
                };
                user.id = Uuid::new_v4();
            }
            1 => state.server_url = "http://127.0.0.1:10".into(),
            _ => {
                state.api_service =
                    Arc::new(TestApiService::new("http://127.0.0.1:9"))
            }
        }
        assert_inert(update_playback_ui(
            &mut state,
            PlaybackMessage::NavigateAfterPlayback {
                attempt,
                home: false,
            },
        ));
        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        assert!(state.domains.ui.state.navigation_history.is_empty());
        assert_eq!(
            state.domains.ui.state.background_shader_state.scroll_offset,
            12.0
        );
        assert!(state.domains.ui.state.playback_origin.is_none());
    }
}

#[tokio::test]
async fn pending_launch_back_invalidates_lookup_then_restores_original_detail()
{
    let mut state = fixture().await;
    origin::capture(&mut state);
    let launch = state.domains.player.state.begin_playback_attempt().unwrap();
    let epoch = state.domains.ui.state.channels.epoch;
    let server_url = state.server_url.clone();
    state.domains.ui.state.channels.ordinary_selected = true;
    state.domains.ui.state.view = ViewState::LoadingVideo {
        url: "pending".into(),
    };
    state.domains.player.state.is_resolving_stream_url = true;
    state.domains.player.state.pending_source_attempt = Some(launch);
    state.domains.media.state.pending_resume_position = Some(522.0);
    state.domains.player.state.pending_resume_position = Some(522.0);

    let exit = update_shell_ui(&mut state, UiShellMessage::NavigateBack);
    assert!(exit.events.is_empty());
    let cancelled = state.domains.player.state.playback_attempt;
    assert!(
        cancelled > launch,
        "Back must fence lookup before queued reset runs"
    );
    assert_eq!(state.domains.player.state.pending_source_attempt, None);
    assert!(!state.domains.player.state.is_resolving_stream_url);

    // Even an unresolved fixture row would change this marker if the stale
    // result incorrectly entered PlayMediaWithId; empty task alone is weaker.
    state.domains.player.state.backend_request =
        BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW);
    assert_inert(update_playback_ui(
        &mut state,
        PlaybackMessage::ResolvedOrdinary {
            attempt: launch,
            epoch,
            server_url,
            media_id: MediaID::Episode(EPISODE),
        },
    ));
    assert_eq!(
        state.domains.player.state.backend_request,
        BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW)
    );
    assert_eq!(state.domains.player.state.playback_attempt, cancelled);

    complete_ordinary_back(&mut state, exit).await;
    assert_origin_restored(&state);
    assert_eq!(state.domains.player.state.pending_resume_position, None);
    assert_eq!(
        state.domains.media.state.pending_resume_position, None,
        "cancelled title's offset must not leak into a later Play"
    );
}

#[tokio::test]
async fn ordinary_intent_detaches_channel_ticket_before_back_cancellation() {
    use ferrex_player_playback::channel_mode::{
        ChannelPlaybackTicket, PlaybackContext,
    };
    let mut state = fixture().await;
    let ticket = ChannelPlaybackTicket {
        directive_id: Uuid::from_u128(0x401),
        channel_id: Uuid::from_u128(0x402),
        session_id: Uuid::from_u128(0x403),
        occurrence_id: Uuid::from_u128(0x404),
        server_generation: 8,
        lease_epoch: Some(3),
        media_id: MediaID::Episode(EpisodeID(Uuid::from_u128(0x405))),
        resume_position_ms: 77_000,
    };
    state.domains.player.state.playback_context =
        PlaybackContext::Channel(ticket.clone());
    state.domains.player.state.pending_channel_ticket = Some(ticket.clone());
    state.domains.player.state.current_media_id = Some(ticket.media_id);
    state.domains.player.state.channel_suspended = true;
    let previous_attempt = state.domains.player.state.playback_attempt;

    // Deliberately do not execute optional channel reconciliation. A missing
    // local target must still cancel as an ordinary intent without a channel
    // Exit acknowledgment or engine fixture.
    drop(update_playback_ui(
        &mut state,
        PlaybackMessage::PlayMediaWithIdFromStart(MediaID::Episode(EPISODE)),
    ));
    assert_eq!(
        state.domains.player.state.playback_context,
        PlaybackContext::Ordinary
    );
    assert!(state.domains.player.state.pending_channel_ticket.is_none());
    assert!(state.domains.player.state.current_media_id.is_none());
    assert!(!state.domains.player.state.channel_suspended);
    assert!(state.domains.player.state.playback_attempt > previous_attempt);
    assert!(state.domains.ui.state.channels.ordinary_selected);
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::VideoError { .. }
    ));
    let exit = update_shell_ui(&mut state, UiShellMessage::NavigateBack);
    complete_ordinary_back(&mut state, exit).await;
    assert_eq!(
        state.domains.player.state.playback_context,
        PlaybackContext::Ordinary
    );
}

#[tokio::test]
async fn unavailable_media_and_empty_series_return_exactly_and_reject_late_empty_result()
 {
    for empty_series in [false, true] {
        let mut state = fixture().await;
        let intent = if empty_series {
            PlaybackMessage::PlaySeriesNextEpisode(SERIES)
        } else {
            PlaybackMessage::PlayMediaWithId(MediaID::Episode(EPISODE))
        };
        // Optional API reconciliation is outside this lifecycle test. The
        // empty resolver's identity-fenced completion is delivered explicitly.
        drop(update_playback_ui(&mut state, intent));
        let no_playable = PlaybackMessage::NoPlayableEpisode {
            attempt: state.domains.player.state.playback_attempt,
            epoch: state.domains.ui.state.channels.epoch,
            server_url: state.server_url.clone(),
        };
        if empty_series {
            assert_inert(update_playback_ui(&mut state, no_playable.clone()));
        }
        let ViewState::VideoError { message } = &state.domains.ui.state.view
        else {
            panic!(
                "unavailable title must expose an error rather than silently do nothing"
            )
        };
        assert!(message.contains("not available to play"));
        assert!(state.domains.ui.state.playback_origin.is_some());
        assert!(state.domains.player.state.current_media_id.is_none());
        let exit = update_shell_ui(&mut state, UiShellMessage::NavigateBack);
        complete_ordinary_back(&mut state, exit).await;
        assert_inert(update_playback_ui(&mut state, no_playable));
        assert_origin_restored(&state);
    }
}
