//! Playback return/cancellation contracts at the UI-to-player reducer boundary.
//! These tests run no renderer, source resolution, media engine, or network.
use std::sync::Arc;

use ferrex_core::player_prelude::{EpisodeID, LibraryId, SeasonID, SeriesID};
use ferrex_model::MediaID;
use ferrex_player_api::{services::api::ApiService, testing::TestApiService};
use ferrex_player_auth::{AuthenticationFlow, types::AuthenticationMode};
use ferrex_player_playback::contract::{BackendRequest, PlaybackTarget};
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
use ferrex_presentation::{
    OpId,
    play_intent::{EffectResult, MediaKey},
};

const SCROLL_Y: f32 = 618.0;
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
    crate::connection::testing::bind(&mut state);
    state
        .tab_manager
        .register_library(LIBRARY, LibraryType::Series);
    assert!(state.tab_manager.set_active_tab(TabId::Library(LIBRARY)));
    let ui = &mut state.domains.ui.state;
    ui.scope = Scope::Library(LIBRARY);
    ui.current_library_id = Some(LIBRARY);
    // Season selection belongs to the series frame underneath the episode.
    crate::domains::ui::shell_ui::navigation::stack(
        &mut state,
        &[
            ViewState::Library,
            ViewState::SeriesDetail { series_id: SERIES },
            ViewState::SeasonDetail {
                series_id: SERIES,
                season_id: SEASON,
            },
            ViewState::EpisodeDetail {
                episode_id: EPISODE,
            },
        ],
    );
    let ui = &mut state.domains.ui.state;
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
    assert_eq!(ui.navigation.depth(), 3);
    assert!(matches!(
        crate::domains::ui::shell_ui::navigation::below_view(state),
        Some(ViewState::SeriesDetail { series_id }) if series_id == SERIES
    ));
    let series = ui.navigation.view().below.as_ref().unwrap();
    assert_eq!(
        ferrex_presentation::navigation::series_selection(series)
            .unwrap()
            .season,
        MediaKey(SEASON.to_uuid())
    );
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
        !ui.navigation.playing(),
        "one return consumes the playback layer"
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

/// Delivers what the server says about a title that this device did not hold.
/// The fixture's server knows none.
async fn title_answered(
    state: &mut State,
    asked: DomainUpdateResult,
) -> DomainUpdateResult {
    let mut stream = iced_runtime::task::into_stream(asked.task)
        .expect("the server is asked for the title");
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Playback(answer @ PlaybackMessage::Fetched(_)),
        )) = action
        {
            return update_playback_ui(state, answer);
        }
    }
    panic!("nothing was heard about the title");
}

/// Back during playback: Rust closes the layer (ClosePlayback), so the caller
/// frame is back at once; the player stops without navigating itself.
async fn complete_ordinary_back(state: &mut State, exit: DomainUpdateResult) {
    assert!(exit.events.is_empty());
    assert_origin_restored(state);
    let cancelled = state.domains.player.state.playback_attempt;
    let mut stream = iced_runtime::task::into_stream(exit.task).unwrap();
    let mut target = ScrollReceiver::default();
    let mut reset = None;
    while let Some(action) = stream.next().await {
        match action {
            iced_runtime::Action::Output(DomainMessage::Player(
                PlayerMessage::ResetAttempt(attempt),
            )) => reset = Some(attempt),
            iced_runtime::Action::Output(DomainMessage::Ui(
                UiMessage::Playback(PlaybackMessage::NavigateAfterPlayback {
                    ..
                }),
            )) => panic!("Back already returned; the stop navigates nothing"),
            iced_runtime::Action::Widget(mut operation) => operation
                .scrollable(
                    Some(&desktop_detail_scrollable_id()),
                    Rectangle::default(),
                    Rectangle::default(),
                    Vector::ZERO,
                    &mut target,
                ),
            _ => {}
        }
    }
    assert_eq!(reset, Some(cancelled), "Back queues a fenced player reset");
    let reset_result =
        update_player(state, PlayerMessage::ResetAttempt(cancelled));
    assert!(
        reset_result
            .events
            .iter()
            .any(|e| matches!(e, CrossDomainEvent::PlaybackExited))
    );
    assert_eq!(
        target.0,
        [AbsoluteOffset {
            x: Some(0.0),
            y: Some(SCROLL_Y)
        }]
    );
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

/// The scroll offsets a task applies to each of `ids`, in order.
pub(crate) async fn scrolls_by_id(
    task: Task<DomainMessage>,
    ids: &[iced::widget::Id],
) -> Vec<Vec<AbsoluteOffset<Option<f32>>>> {
    let mut targets: Vec<ScrollReceiver> =
        ids.iter().map(|_| ScrollReceiver::default()).collect();
    if let Some(mut stream) = iced_runtime::task::into_stream(task) {
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Widget(mut operation) = action {
                for (id, target) in ids.iter().zip(targets.iter_mut()) {
                    operation.scrollable(
                        Some(id),
                        Rectangle::default(),
                        Rectangle::default(),
                        Vector::ZERO,
                        target,
                    );
                }
            }
        }
    }
    targets.into_iter().map(|target| target.0).collect()
}

fn at(y: f32) -> AbsoluteOffset<Option<f32>> {
    AbsoluteOffset {
        x: Some(0.0),
        y: Some(y),
    }
}

/// S10 through the production path, Posters, Wide and ten-foot. From a
/// scrolled library grid, open a season and its episode (UiShellMessage),
/// play (admission opens the layer), stop (the player's terminal message),
/// then Back twice. Stop returns to the episode with its viewport; each Back
/// returns one frame with the anchor Rust kept for that visit; the last
/// returns to the grid at the viewport it was left at.
#[tokio::test]
async fn s10_browse_detail_play_stop_back_returns_to_grid_item_and_viewport() {
    use crate::domains::ui::views::library_surface::{SurfaceId, ViewMode};
    use crate::state::InterfaceMode;
    const GRID_Y: f32 = 2_412.0;
    const SEASON_Y: f32 = 377.0;
    for (mode, view) in [
        (InterfaceMode::Desktop, ViewMode::Posters),
        (InterfaceMode::Desktop, ViewMode::Wide),
        (InterfaceMode::TenFoot, ViewMode::Posters),
    ] {
        let tenfoot = mode.is_tenfoot();
        let mut state = fixture().await;
        state.interface_mode = mode;
        // Start over at the grid root (the fixture's stack is replaced).
        drop(update_shell_ui(&mut state, UiShellMessage::NavigateHome));
        let tab = TabId::Library(LIBRARY);
        let id = SurfaceId::Library(LIBRARY);
        state
            .domains
            .ui
            .state
            .library_surfaces
            .preferences
            .set(id, view);
        drop(update_shell_ui(
            &mut state,
            UiShellMessage::SelectScope(Scope::Library(LIBRARY)),
        ));
        assert_eq!(state.domains.ui.state.navigation.depth(), 1);
        let grid_id = state
            .tab_manager
            .get_tab_mut(tab)
            .and_then(|tab| tab.grid_state_mut())
            .map(|grid| {
                grid.scroll_position =
                    if view == ViewMode::Wide { 0.0 } else { GRID_Y };
                grid.scrollable_id.clone()
            })
            .expect("the library tab has a grid");
        let mut ids = vec![grid_id];
        if view == ViewMode::Wide {
            // Wide owns a separate viewport. Scroll it independently of the
            // inactive grid and check that Back restores the visible layout.
            let visible = state
                .domains
                .ui
                .state
                .library_surfaces
                .surfaces
                .get_mut(&id)
                .expect("selecting Wide prepares its scrollable");
            visible.scroll_y = GRID_Y;
            ids.push(visible.scroll_id.clone());
        }
        // Each ten-foot detail visit draws its own scrollable.
        let detail_id = |state: &State| {
            if tenfoot {
                state.domains.ui.state.tenfoot_detail.scrollable_id.clone()
            } else {
                desktop_detail_scrollable_id()
            }
        };
        let set_detail_y = |state: &mut State, y: f32| {
            let ui = &mut state.domains.ui.state;
            ui.background_shader_state.scroll_offset = y;
            ui.tenfoot_detail.scroll_y = y;
        };
        let detail_y = |state: &State| {
            let ui = &state.domains.ui.state;
            if tenfoot {
                ui.tenfoot_detail.scroll_y
            } else {
                ui.background_shader_state.scroll_offset
            }
        };

        // browse -> detail: a fresh visit starts at the top.
        let opened = update_shell_ui(
            &mut state,
            UiShellMessage::ViewSeason(SERIES, SEASON),
        );
        assert!(matches!(
            state.domains.ui.state.view,
            ViewState::SeriesDetail { series_id } if series_id == SERIES
        ));
        assert_eq!(
            ferrex_presentation::navigation::series_selection(
                &state.domains.ui.state.navigation.view().top
            )
            .unwrap()
            .season,
            MediaKey(SEASON.to_uuid())
        );
        assert_eq!(state.domains.ui.state.navigation.depth(), 2);
        let season_scroll = detail_id(&state);
        assert_eq!(
            scrolls_by_id(opened.task, std::slice::from_ref(&season_scroll))
                .await,
            [vec![at(0.0)]]
        );
        set_detail_y(&mut state, SEASON_Y);
        drop(update_shell_ui(
            &mut state,
            UiShellMessage::ViewEpisode(EPISODE),
        ));
        assert_eq!(state.domains.ui.state.navigation.depth(), 3);
        set_detail_y(&mut state, SCROLL_Y);

        // play -> stop: admission opens the layer over the episode frame.
        origin::capture(&mut state);
        assert!(state.domains.ui.state.navigation.playing());
        let attempt =
            state.domains.player.state.begin_playback_attempt().unwrap();
        state.domains.ui.state.view = ViewState::Player;
        set_detail_y(&mut state, 0.0);
        state.domains.player.state.reset();
        let stopped = update_playback_ui(
            &mut state,
            PlaybackMessage::NavigateAfterPlayback {
                attempt,
                home: false,
            },
        );
        assert!(!state.domains.ui.state.navigation.playing());
        assert!(matches!(
            state.domains.ui.state.view,
            ViewState::EpisodeDetail { episode_id } if episode_id == EPISODE
        ));
        assert_eq!(state.domains.ui.state.navigation.depth(), 3);
        assert_eq!(
            scrolls_by_id(stopped.task, &[detail_id(&state)]).await,
            [vec![at(SCROLL_Y)]],
            "{mode:?}: stop returns to the episode at its viewport"
        );

        // Back -> the season visit, at the anchor Rust kept for it.
        let back = update_shell_ui(&mut state, UiShellMessage::NavigateBack);
        assert!(matches!(
            state.domains.ui.state.view,
            ViewState::SeriesDetail { series_id } if series_id == SERIES
        ));
        assert_eq!(
            ferrex_presentation::navigation::series_selection(
                &state.domains.ui.state.navigation.view().top
            )
            .unwrap()
            .season,
            MediaKey(SEASON.to_uuid())
        );
        assert_eq!(state.domains.ui.state.navigation.depth(), 2);
        assert_eq!(detail_y(&state), SEASON_Y, "{mode:?}");
        assert_eq!(detail_id(&state), season_scroll);
        assert_eq!(
            scrolls_by_id(back.task, &[season_scroll]).await,
            [vec![at(SEASON_Y)]]
        );

        // Back -> the grid, at the viewport it was left at.
        let back = update_shell_ui(&mut state, UiShellMessage::NavigateBack);
        let ui = &state.domains.ui.state;
        assert!(matches!(ui.view, ViewState::Library));
        assert_eq!(ui.navigation.depth(), 1);
        assert_eq!(ui.scope, Scope::Library(LIBRARY));
        assert_eq!(state.tab_manager.active_tab_id(), tab);
        assert_eq!(
            scrolls_by_id(back.task, &ids).await,
            vec![vec![at(GRID_Y)]; ids.len()],
            "{mode:?} {view:?}: Back restores the grid at its viewport"
        );
    }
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
    // The next episode is not in the fixture, so the server is asked for it.
    // That must not rotate the attempt or replace the caller.
    let asked = update_playback_ui(
        &mut state,
        PlaybackMessage::ContinueMedia {
            media_id: MediaID::Episode(EpisodeID(Uuid::from_u128(0x305))),
            attempt,
        },
    );
    assert_inert(title_answered(&mut state, asked).await);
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
async fn continue_media_clears_start_paused() {
    let mut state = fixture().await;
    let attempt = state.domains.player.state.begin_playback_attempt().unwrap();
    // A remote prepare started the previous episode paused; the fixture has
    // no remote session left, so the continuation is local.
    state.domains.player.state.start_paused = true;
    let next = MediaID::Episode(EpisodeID(Uuid::from_u128(0x305)));
    // A stale continuation is refused before it changes anything.
    update_playback_ui(
        &mut state,
        PlaybackMessage::ContinueMedia {
            media_id: next,
            attempt: attempt + 1,
        },
    );
    assert!(state.domains.player.state.start_paused);
    // The accepted continuation starts the next episode playing.
    update_playback_ui(
        &mut state,
        PlaybackMessage::ContinueMedia {
            media_id: next,
            attempt,
        },
    );
    assert!(!state.domains.player.state.start_paused);
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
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
    assert!(state.domains.ui.state.navigation.playing());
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

/// A playback end after an account, server or session change restores
/// nothing: the navigation controller dropped the layer at Bind (I2). An
/// account or server change starts over at Home; a new session of the same
/// account keeps the frames (identity-only return validity).
#[tokio::test]
async fn completed_return_cannot_restore_an_old_user_server_or_api_context() {
    use crate::domains::ui::shell_ui::navigation;
    for change in 0..3 {
        let mut state = fixture().await;
        drop(navigation::synchronize(&mut state));
        origin::capture(&mut state);
        assert!(state.domains.ui.state.navigation.playing());
        let attempt =
            state.domains.player.state.begin_playback_attempt().unwrap();
        state.domains.player.state.reset();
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
        crate::connection::testing::bind(&mut state);
        // The top-level update binds the new authority after every message.
        drop(navigation::synchronize(&mut state));
        assert!(!state.domains.ui.state.navigation.playing());
        assert_inert(update_playback_ui(
            &mut state,
            PlaybackMessage::NavigateAfterPlayback {
                attempt,
                home: false,
            },
        ));
        assert_eq!(
            state.domains.ui.state.background_shader_state.scroll_offset,
            12.0
        );
        assert!(
            state.domains.ui.state.carousel_focus.hovered_key.is_some(),
            "no playback presentation was applied"
        );
        let depth = state.domains.ui.state.navigation.depth();
        if change < 2 {
            assert_eq!(depth, 1, "another account or server starts at Home");
            assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        } else {
            assert_eq!(depth, 3, "a new session keeps the frames");
        }
    }
}

#[tokio::test]
async fn pending_launch_back_invalidates_lookup_then_restores_original_detail()
{
    let mut state = fixture().await;
    // A series Play: the controller's next-up read is in flight (op 1).
    drop(update_playback_ui(
        &mut state,
        PlaybackMessage::PlaySeriesNextEpisode(SERIES),
    ));
    assert!(state.domains.ui.state.navigation.playing());
    let launch = state.domains.player.state.playback_attempt;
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
    // The late next-up reaches the controller, which drops it (S6).
    assert_inert(update_playback_ui(
        &mut state,
        PlaybackMessage::Intent {
            op: OpId(1),
            result: EffectResult::NextUp {
                season_number: 1,
                episode_number: 0,
                playable: Some(MediaKey(EPISODE.to_uuid())),
            },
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

    // Deliberately do not execute optional channel reconciliation. A title
    // that is still asked for must cancel as an ordinary intent without a
    // channel Exit acknowledgment or engine fixture.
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
        ViewState::LoadingVideo { .. }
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
        // The empty next-up read's result is delivered explicitly.
        let asked = update_playback_ui(&mut state, intent);
        let no_playable = PlaybackMessage::Intent {
            op: OpId(1),
            result: EffectResult::NextUp {
                playable: None,
                season_number: 1,
                episode_number: 0,
            },
        };
        assert_inert(if empty_series {
            update_playback_ui(&mut state, no_playable.clone())
        } else {
            title_answered(&mut state, asked).await
        });
        let ViewState::VideoError { message, .. } =
            &state.domains.ui.state.view
        else {
            panic!(
                "unavailable title must expose an error rather than silently do nothing"
            )
        };
        assert!(message.contains("not available to play"));
        assert!(state.domains.ui.state.navigation.playing());
        assert!(state.domains.player.state.current_media_id.is_none());
        let exit = update_shell_ui(&mut state, UiShellMessage::NavigateBack);
        complete_ordinary_back(&mut state, exit).await;
        assert_inert(update_playback_ui(&mut state, no_playable));
        assert_origin_restored(&state);
    }
}

/// Back does not wait for a title that the server was asked for, and an answer
/// that comes too late neither starts it nor reports it as missing.
#[tokio::test]
async fn a_title_that_arrives_after_back_starts_nothing() {
    let mut state = fixture().await;
    let asked = update_playback_ui(
        &mut state,
        PlaybackMessage::PlayMediaWithId(MediaID::Episode(EPISODE)),
    );
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::LoadingVideo { .. }
    ));
    let exit = update_shell_ui(&mut state, UiShellMessage::NavigateBack);
    complete_ordinary_back(&mut state, exit).await;
    assert_inert(title_answered(&mut state, asked).await);
    assert_origin_restored(&state);
}

/// S6 on the desktop host: a series Play's next-up read is pending when Stop,
/// a channel selection, a newer Play, sign-out or a server change happens
/// (Back is covered above). The late result is delivered to the controller unfiltered and the
/// controller drops it; without any of them the same result starts playback.
#[tokio::test]
async fn late_next_up_after_any_abandoning_transition_never_starts() {
    use crate::domains::ui::playback_ui::intent;
    let late = || PlaybackMessage::Intent {
        op: OpId(1),
        result: EffectResult::NextUp {
            season_number: 1,
            episode_number: 0,
            playable: Some(MediaKey(EPISODE.to_uuid())),
        },
    };
    let transitions: [(&str, fn(&mut State)); 5] = [
        ("stop", |state| {
            state.domains.player.state.begin_playback_attempt();
        }),
        ("channel selection", |state| {
            let channels = &mut state.domains.ui.state.channels;
            channels.ordinary_selected = false;
            channels.epoch = Uuid::new_v4();
        }),
        ("sign-out", |state| {
            state.is_authenticated = false;
            crate::connection::testing::unbind(state);
        }),
        ("server change", |state| {
            state.server_url = "http://127.0.0.1:10".into();
            crate::connection::testing::bind(state);
        }),
        ("newer play", |state| {
            drop(update_playback_ui(
                state,
                PlaybackMessage::PlayMediaWithIdFromStart(MediaID::Episode(
                    EPISODE,
                )),
            ));
        }),
    ];
    for (name, transition) in transitions {
        let mut state = fixture().await;
        drop(update_playback_ui(
            &mut state,
            PlaybackMessage::PlaySeriesNextEpisode(SERIES),
        ));
        transition(&mut state);
        // The top-level update reports host transitions after every message.
        intent::synchronize(&mut state);
        state.domains.player.state.backend_request =
            BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW);
        assert_inert(update_playback_ui(&mut state, late()));
        assert_eq!(
            state.domains.player.state.backend_request,
            BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW),
            "{name}: a late next-up must not reach PlayMediaWithId"
        );
    }

    // Back is pending_launch_back_invalidates_lookup_then_restores_original_detail.

    // Control: the same result, still current, enters the ordinary start.
    let mut state = fixture().await;
    drop(update_playback_ui(
        &mut state,
        PlaybackMessage::PlaySeriesNextEpisode(SERIES),
    ));
    intent::synchronize(&mut state);
    state.domains.player.state.backend_request =
        BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW);
    drop(update_playback_ui(&mut state, late()));
    assert_eq!(
        state.domains.player.state.backend_request,
        BackendRequest::Auto
    );
}

/// D8 on the desktop host: with the server unreachable on the latest access
/// check, Play is refused with the controller's copy and nothing starts.
#[tokio::test]
async fn unreachable_server_blocks_play_with_rust_copy() {
    let mut state = fixture().await;
    // The server stops answering: Unavailable, browsing on the grant.
    drop(crate::connection::testing::reverify(
        &mut state,
        Err(ferrex_presentation::connection_lifecycle::ConnectionFailure::Network),
    ));
    let attempt = state.domains.player.state.playback_attempt;
    assert_inert(update_playback_ui(
        &mut state,
        PlaybackMessage::PlaySeriesNextEpisode(SERIES),
    ));
    assert_eq!(
        state.domains.ui.state.error_message.as_deref(),
        Some("Reconnect before starting playback.")
    );
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    assert!(!state.domains.ui.state.navigation.playing());
}

#[tokio::test]
async fn play_uses_the_servers_completion_threshold_for_a_saved_start() {
    use super::intent;
    use ferrex_core::player_prelude::UserWatchState;
    use ferrex_presentation::play_intent::StartRequest;

    let mut state = fixture().await;
    let media = MediaID::Episode(EPISODE);
    let mut watch = UserWatchState::new();
    watch.resume_policy.completion_threshold = 0.98;
    watch.update_progress(EPISODE.to_uuid(), 6_912., 7_200.);
    state.domains.media.state.user_watch_state = Some(watch);
    let intent::Outcome::Launch(id, decision) = intent::activate(
        &mut state,
        intent::Request::Media(media, StartRequest::Saved),
        false,
    ) else {
        panic!("a verified 96% bookmark should still resume");
    };
    assert_eq!(id, media);
    assert_eq!(intent::start_seconds(&decision), Some(6_912.));
}

/// S7, desktop half: every golden activation and saved-progress fact that the
/// desktop can express (its watch cache has no pending-write flag and its
/// transport is always configured) decides the same start, classification
/// and label through the desktop adapter as in the fixture, from progress the
/// desktop's own cache conversion produced.
#[tokio::test]
async fn desktop_start_decisions_match_every_play_intent_fixture() {
    use crate::domains::ui::playback_ui::{intent, start};
    use ferrex_core::player_prelude::{
        InProgressItem, MovieID, UserWatchState,
    };
    use ferrex_presentation::play_intent::{
        LaunchGate, PlayIntentEffect, PlayIntentEvent, PlayIntentView,
        PlayTarget, ProgressFact, StartChoice, episode_watch, launch_gate,
        progress_label, seconds_from_ms,
    };
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/presentation/play-intent"
    );
    let mut checked = 0;
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    names.sort();
    for path in names {
        let golden_file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap())
                .unwrap();
        if golden_file["kind"] == "progress" {
            // The desktop cache conversion and the start, classification and
            // label the desktop shows for one saved-progress fact.
            let fact: ProgressFact =
                serde_json::from_value(golden_file["fact"].clone()).unwrap();
            let ProgressFact::Recorded { row } = fact else {
                continue;
            };
            if row.pending_mutation {
                continue;
            }
            let id = MediaID::Movie(MovieID(Uuid::from_u128(0x501)));
            let mut watch = UserWatchState {
                resume_policy: Default::default(),
                in_progress: Default::default(),
                completed: Default::default(),
            };
            if row.completed {
                watch.completed.insert(*id.as_uuid());
            }
            if !row.completed
                || row.position_ms > 0
                || row.duration_ms.is_some()
            {
                watch.in_progress.insert(
                    *id.as_uuid(),
                    InProgressItem {
                        ending_file_id: None,
                        media_id: *id.as_uuid(),
                        position: seconds_from_ms(row.position_ms) as f32,
                        duration: row
                            .duration_ms
                            .map_or(0.0, |ms| seconds_from_ms(ms) as f32),
                        last_watched: 0,
                    },
                );
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let policy =
                ferrex_player_media::selectors::resume_policy(Some(&watch));
            let desktop = start::progress_fact(Some(&watch), id, None);
            assert_eq!(desktop, fact, "{name}: desktop cache conversion");
            let expected: StartChoice =
                serde_json::from_value(golden_file["start_choice"].clone())
                    .unwrap();
            assert_eq!(
                start::saved_start_seconds(Some(&watch), id, None),
                match expected {
                    StartChoice::Resume { position_ms } => {
                        Some(seconds_from_ms(position_ms) as f32)
                    }
                    StartChoice::Beginning => None,
                },
                "{name}: start"
            );
            assert_eq!(
                serde_json::to_value(episode_watch(&desktop, &policy)).unwrap(),
                golden_file["episode_watch"],
                "{name}: classification"
            );
            assert_eq!(
                serde_json::to_value(progress_label(&desktop, &policy))
                    .unwrap(),
                golden_file["progress_label"],
                "{name}: label"
            );
            checked += 1;
            continue;
        }
        if golden_file["kind"] != "trace" {
            continue;
        }
        let event: PlayIntentEvent =
            serde_json::from_value(golden_file["events"][0]["event"].clone())
                .unwrap();
        let PlayIntentEvent::Activate { request } = event else {
            continue;
        };
        let PlayTarget::Media { media, progress } = request.target else {
            continue;
        };
        let expressible = match progress {
            ProgressFact::Unread => false,
            ProgressFact::Absent => true,
            ProgressFact::Recorded { row } => !row.pending_mutation,
        };
        if !expressible || !request.readiness.substrate {
            continue;
        }
        let mut state = fixture().await;
        if !request.readiness.network_actions {
            drop(crate::connection::testing::reverify(
                &mut state,
                Err(ferrex_presentation::connection_lifecycle::ConnectionFailure::Network),
            ));
        }
        let id = MediaID::Movie(MovieID(media.0));
        let mut watch = UserWatchState {
            resume_policy: Default::default(),
            in_progress: Default::default(),
            completed: Default::default(),
        };
        if let ProgressFact::Recorded { row } = progress {
            watch.in_progress.insert(
                media.0,
                InProgressItem {
                    ending_file_id: None,
                    media_id: media.0,
                    position: seconds_from_ms(row.position_ms) as f32,
                    duration: row
                        .duration_ms
                        .map_or(0.0, |ms| seconds_from_ms(ms) as f32),
                    last_watched: 0,
                },
            );
            if row.completed {
                watch.completed.insert(media.0);
            }
        }
        state.domains.media.state.user_watch_state = Some(watch);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(
            start::progress_fact(
                state.domains.media.state.user_watch_state.as_ref(),
                id,
                None
            ),
            progress,
            "{name}: desktop cache conversion"
        );
        let expected: ferrex_presentation::Step<
            PlayIntentView,
            PlayIntentEffect,
        > = serde_json::from_value(golden_file["steps"][0].clone()).unwrap();
        let outcome = intent::activate(
            &mut state,
            intent::Request::Media(id, request.start),
            false,
        );
        match (outcome, expected.effects.as_slice(), expected.view) {
            (
                intent::Outcome::Launch(_, decision),
                [
                    PlayIntentEffect::Launch {
                        decision: golden, ..
                    },
                ],
                _,
            ) => assert_eq!(decision, *golden, "{name}"),
            (
                intent::Outcome::Refused(copy),
                [],
                Some(
                    PlayIntentView::Blocked { copy: golden, .. }
                    | PlayIntentView::Unavailable { copy: golden, .. },
                ),
            ) => {
                // The desktop has no connection message of its own.
                let golden = match launch_gate(&request.readiness) {
                    LaunchGate::Blocked { .. }
                        if request.readiness.network_message.is_some() =>
                    {
                        "Reconnect before starting playback.".to_string()
                    }
                    _ => golden.en,
                };
                assert_eq!(copy, golden, "{name}");
            }
            _ => panic!("{name}: desktop outcome differs from the fixture"),
        }
        checked += 1;
    }
    assert!(checked >= 25, "only {checked} fixtures checked");
}
