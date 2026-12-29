//! Native episode inspection and exact playback intent; media kickoff is withheld.
use super::collection_save_tests::{Step, stage};
use super::*;
use ferrex_core::player_prelude::{InProgressItem, UserWatchState};
use ferrex_model::{EpisodeID, MediaID};
use ferrex_player_ui::{
    domains::{
        player::messages::PlayerMessage,
        ui::{
            messages::UiMessage,
            playback_ui::{PlaybackMessage, ordinary},
            types::ViewState,
        },
    },
    infra::testing::stubs::TestApiService,
};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Serialize)]
struct PlaybackIntent {
    kind: &'static str,
    episode_id: EpisodeID,
    position: f32,
}

#[derive(Debug, Default, Serialize)]
struct WithheldPlayback {
    intents: Vec<PlaybackIntent>,
    kickoffs: Vec<(EpisodeID, u64, Option<f32>)>,
}

/// Delegate production presentation and request preparation. Stop at the last
/// queued message before the player can resolve a source or initialize a backend.
/// This is a test-only interception, never an acknowledgement of playback.
struct KickoffWithheld<P> {
    inner: P,
    observed: Arc<Mutex<WithheldPlayback>>,
}

impl<P> Program for KickoffWithheld<P>
where
    P: Program<State = State, Message = DomainMessage, Theme = Theme>,
    P::Renderer: 'static,
{
    type State = State;
    type Message = DomainMessage;
    type Theme = Theme;
    type Renderer = P::Renderer;
    type Executor = P::Executor;

    fn name() -> &'static str {
        "episode_intent_kickoff_withheld"
    }
    fn settings(&self) -> iced::Settings {
        self.inner.settings()
    }
    fn window(&self) -> Option<window::Settings> {
        self.inner.window()
    }
    fn boot(&self) -> (State, iced::Task<DomainMessage>) {
        self.inner.boot()
    }
    fn presets(&self) -> &[Preset<State, DomainMessage>] {
        self.inner.presets()
    }
    fn theme(&self, state: &State, window: window::Id) -> Option<Theme> {
        self.inner.theme(state, window)
    }
    fn subscription(&self, state: &State) -> iced::Subscription<DomainMessage> {
        self.inner.subscription(state)
    }
    fn view<'a>(
        &self,
        state: &'a State,
        window: window::Id,
    ) -> iced::Element<'a, DomainMessage, Theme, Self::Renderer> {
        let notice = iced::widget::container(
            iced::widget::text(
                "TEST · backend kickoff withheld, no media opened",
            )
            .size(12)
            .color(iced::Color::WHITE),
        )
        .padding(6)
        .style(|_| iced::widget::container::Style {
            background: Some(iced::Color::from_rgb(0.16, 0.12, 0.04).into()),
            ..Default::default()
        });
        iced::widget::stack![
            self.inner.view(state, window),
            iced::widget::container(notice)
                .width(iced::Length::Fill)
                .height(iced::Length::Fill)
                .align_x(iced::Alignment::End)
                .align_y(iced::Alignment::End),
        ]
        .into()
    }
    fn update(
        &self,
        state: &mut State,
        message: DomainMessage,
    ) -> iced::Task<DomainMessage> {
        // Queued starts carry the connection epoch and, when available,
        // the library scope. Observe only messages the app would accept.
        let Some(mut admitted) = ferrex_player_ui::endpoint::admitted(
            &message,
            state.connection.epoch(),
        ) else {
            return self.inner.update(state, message);
        };
        while let DomainMessage::ContentScoped {
            authority,
            message: inner,
        } = admitted
        {
            if !authority.is_current(state) {
                return self.inner.update(state, message);
            }
            admitted = inner;
        }
        match admitted {
            DomainMessage::Ui(UiMessage::Playback(
                PlaybackMessage::PlayMediaWithIdAt(
                    MediaID::Episode(id),
                    position,
                ),
            )) => {
                self.observed.lock().unwrap().intents.push(PlaybackIntent {
                    kind: "resume",
                    episode_id: *id,
                    position: *position,
                });
            }
            DomainMessage::Ui(UiMessage::Playback(
                PlaybackMessage::PlayMediaWithIdFromStart(MediaID::Episode(id)),
            )) => {
                self.observed.lock().unwrap().intents.push(PlaybackIntent {
                    kind: "beginning",
                    episode_id: *id,
                    position: 0.0,
                });
            }
            // The ordinary controller receives the final media file and
            // position before requesting a viewing or opening the backend.
            DomainMessage::Ui(UiMessage::Playback(
                PlaybackMessage::Ordinary(ordinary::Message::Start(start)),
            )) => {
                let MediaID::Episode(id) = start.media.media_id else {
                    panic!("expected episode playback")
                };
                assert_eq!(
                    start.attempt,
                    state.domains.player.state.playback_attempt
                );
                assert_eq!(
                    start.position,
                    state.domains.player.state.pending_resume_position
                );
                self.observed.lock().unwrap().kickoffs.push((
                    id,
                    start.attempt,
                    start.position,
                ));
                eprintln!(
                    "[episode-native-gate] TEST ONLY. Withheld playback of {id} at {:?}, attempt {}",
                    start.position, start.attempt
                );
                return iced::Task::none();
            }
            DomainMessage::Player(
                PlayerMessage::PlayMediaWithId(..)
                | PlayerMessage::ContinueMediaIfCurrent { .. },
            ) => {
                panic!(
                    "player kickoff must never reach the native fixture backend"
                );
            }
            _ => {}
        }
        self.inner.update(state, message)
    }
}

/// Same emulator setup as the shared stage, with the interception wrapper only
/// for actual Resume and Start over clicks. State survives; renderer does not.
fn playback_intent_stage(
    mut state: State,
    instruction: &str,
    output: &Path,
    size: Size,
    observed: Arc<Mutex<WithheldPlayback>>,
) -> State {
    state.windows =
        ferrex_player_ui::domains::ui::windows::WindowManager::default();
    let retained = std::cell::RefCell::new(Some(state));
    let preset = iced::Preset::new("EpisodeIntentKickoffWithheld", move || {
        (retained.borrow_mut().take().unwrap(), iced::Task::none())
    });
    let program = KickoffWithheld {
        inner: app::application_with_presets(
            AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
            vec![preset],
        ),
        observed,
    };
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        for font in Program::settings(&program).fonts {
            fonts.load_font(font);
        }
    }
    let (sender, mut receiver) = mpsc::channel(100);
    let mut emulator = create_emulator(
        sender,
        &program,
        Mode::Immediate,
        size,
        Program::presets(&program).first(),
    )
    .unwrap();
    wait_until_ready(&mut emulator, &program, &mut receiver, None).unwrap();
    ensure_main_window(&mut emulator, &program, &mut receiver).unwrap();
    inject_viewport(
        &mut emulator,
        &program,
        &mut receiver,
        Viewport {
            width: size.width as u32,
            height: size.height as u32,
        },
    )
    .unwrap();
    settle(&mut emulator, &program, &mut receiver, 100).unwrap();
    emulator.run(
        &program,
        iced_test::Instruction::parse(instruction).unwrap(),
    );
    wait_until_ready(&mut emulator, &program, &mut receiver, None).unwrap();
    settle(&mut emulator, &program, &mut receiver, 250).unwrap();
    let theme = emulator.theme(&program).unwrap();
    let pixels = emulator.screenshot(&program, &theme, 1.0);
    write_png(output, &pixels).unwrap();
    let (state, _) = emulator.into_state();
    state
}

fn assert_no_playback(state: &State) {
    assert!(state.domains.player.state.current_media.is_none());
    assert!(state.domains.player.state.current_media_id.is_none());
    assert!(!state.loading);
    assert!(!matches!(
        state.domains.ui.state.view,
        ViewState::Player | ViewState::LoadingVideo { .. }
    ));
}

#[test]
#[ignore = "requires native WGPU renderer and isolated XDG directories"]
fn native_episode_inspection_and_bound_playback_intents() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let mut state = PlayerScenario::DesktopSeriesDetail.build(&config);
    state.api_service = api.clone();
    let ViewState::SeriesDetail { series_id, .. } = state.domains.ui.state.view
    else {
        panic!("expected series fixture")
    };
    let mut seasons = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_series_seasons(&series_id)
        .unwrap();
    seasons.sort_by_key(|s| s.season_number.value());
    let season = &seasons[0];
    let mut episodes = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_season_episodes(&season.id)
        .unwrap();
    episodes.sort_by_key(|e| e.episode_number.value());
    let episode = &episodes[0];
    let id = episode.id;
    let saved = UserWatchState {
        resume_policy: Default::default(),
        in_progress: [(
            id.to_uuid(),
            InProgressItem {
                ending_file_id: None,
                media_id: id.to_uuid(),
                position: 522.0,
                duration: 2820.0,
                last_watched: 0,
            },
        )]
        .into(),
        completed: Default::default(),
    };
    state.domains.media.state.user_watch_state = Some(saved.clone());
    let initial_attempt = state.domains.player.state.playback_attempt;
    let size = Size::new(1280.0, 900.0);
    use Step::Input as I;
    state = stage(
        state,
        &[],
        &evidence.join("01-series-known-target.png"),
        size,
    );
    assert_no_playback(&state);
    state = stage(
        state,
        &[I("click \"Save\"")],
        &evidence.join("02-series-save-chooser.png"),
        size,
    );
    assert!(state.domains.ui.state.collection_save.visible);
    assert_eq!(
        state.domains.ui.state.collection_save.media_id(),
        Some(MediaID::Series(series_id))
    );
    assert_eq!(api.collection_add_attempts(), 0);
    state = stage(
        state,
        &[I("click \"Close\"")],
        &evidence.join("02b-series-after-chooser.png"),
        size,
    );
    // The selected season lives on the series page. Follow the native
    // episode caption so that a change of layout cannot land on Play.
    let assert_season = |state: &State| {
        assert!(matches!(
            state.domains.ui.state.view,
            ViewState::SeriesDetail { series_id: current } if current == series_id
        ));
        assert_eq!(
            ferrex_player_ui::domains::ui::shell_ui::navigation::selected_season(
                state, series_id
            ),
            Some(season.id)
        );
        assert_no_playback(state);
        assert_eq!(
            state.domains.player.state.playback_attempt,
            initial_attempt
        );
    };
    assert_season(&state);
    let history_before_inspection = state.domains.ui.state.navigation.depth();
    let code = format!(
        "S{:02}E{:02}",
        episode.season_number.value(),
        episode.episode_number.value()
    );
    let inspect = format!("click \"{code}\"");
    state = stage(
        state,
        &[I(&inspect)],
        &evidence.join("03-episode-inspected.png"),
        size,
    );
    let assert_episode = |state: &State| {
        assert!(matches!(
            state.domains.ui.state.view,
            ViewState::EpisodeDetail { episode_id, .. } if episode_id == id
        ));
        assert_no_playback(state);
        assert_eq!(
            state.domains.player.state.playback_attempt,
            initial_attempt
        );
        assert_eq!(
            state.domains.ui.state.navigation.depth(),
            history_before_inspection + 1
        );
    };
    assert_episode(&state);
    let parent = format!("click \"Season {}\"", season.season_number.value());
    state = stage(
        state,
        &[I(&parent)],
        &evidence.join("03b-selected-season.png"),
        size,
    );
    assert_season(&state);
    state = stage(
        state,
        &[I(&inspect)],
        &evidence.join("04-episode-inspected-without-playback.png"),
        size,
    );
    assert_episode(&state);
    let resume = format!(
        "click \"Resume S{} E{} · 8:42\"",
        episode.season_number.value(),
        episode.episode_number.value()
    );
    let observed = Arc::new(Mutex::new(WithheldPlayback::default()));
    state = playback_intent_stage(
        state,
        &resume,
        &evidence.join("05-resume-request-backend-withheld.png"),
        Size::new(1280.0, 900.0),
        observed.clone(),
    );
    assert_no_playback(&state);
    assert_eq!(
        state.domains.player.state.pending_resume_position,
        Some(522.0)
    );
    state = playback_intent_stage(
        state,
        "click \"Start over\"",
        &evidence.join("06-beginning-request-backend-withheld.png"),
        Size::new(1280.0, 900.0),
        observed.clone(),
    );
    assert_no_playback(&state);
    assert_eq!(
        state.domains.player.state.pending_resume_position,
        Some(0.0)
    );
    assert_eq!(
        state
            .domains
            .media
            .state
            .user_watch_state
            .as_ref()
            .unwrap()
            .get_by_media_id(&id.to_uuid())
            .unwrap()
            .position,
        522.0
    );
    {
        let record = observed.lock().unwrap();
        assert_eq!(record.intents.len(), 2);
        assert_eq!(record.kickoffs.len(), 2);
        assert_eq!(record.intents[0].kind, "resume");
        assert_eq!(record.intents[1].kind, "beginning");
        for (i, expected) in [522.0, 0.0].into_iter().enumerate() {
            assert_eq!(record.intents[i].episode_id, id);
            assert_eq!(record.intents[i].position, expected);
            assert_eq!(record.kickoffs[i].0, id);
            assert_eq!(record.kickoffs[i].2, Some(expected));
        }
    }
    // Independent display-only snapshots: no lookup response, acknowledgement,
    // elapsed time or progress write is invented by these assignments.
    state.domains.media.state.user_watch_state = None;
    state = stage(
        state,
        &[],
        &evidence.join("07-resume-unavailable.png"),
        Size::new(1280.0, 900.0),
    );
    assert_no_playback(&state);
    state.domains.media.state.user_watch_state = Some(saved);
    let original_scaling = state.domains.ui.state.scaling_context;
    state.domains.ui.state.scaling_context.set_user_scale(1.5);
    ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
        &mut state,
    );
    assert_eq!(
        state.domains.ui.state.scaled_layout.scale,
        state.domains.ui.state.scaling_context.effective_scale(),
    );
    state = stage(
        state,
        &[],
        &evidence.join("08-episode-actions-scale-1-5.png"),
        Size::new(1280.0, 900.0),
    );
    assert_no_playback(&state);
    assert_eq!(api.collection_add_attempts(), 0);
    state = playback_intent_stage(
        state,
        &resume,
        &evidence.join("09-scaled-resume-request-backend-withheld.png"),
        size,
        observed.clone(),
    );
    state = playback_intent_stage(
        state,
        "click \"Start over\"",
        &evidence.join("10-scaled-beginning-request-backend-withheld.png"),
        size,
        observed.clone(),
    );
    assert_no_playback(&state);
    assert_eq!(
        state.domains.player.state.pending_resume_position,
        Some(0.0)
    );
    {
        let record = observed.lock().unwrap();
        assert_eq!(record.intents.len(), 4);
        assert_eq!(record.kickoffs.len(), 4);
        for (index, position) in [(2, 522.0), (3, 0.0)] {
            assert_eq!(record.intents[index].episode_id, id);
            assert_eq!(record.intents[index].position, position);
            assert_eq!(record.kickoffs[index].0, id);
            assert_eq!(record.kickoffs[index].2, Some(position));
        }
    }
    assert_eq!(
        state
            .domains
            .media
            .state
            .user_watch_state
            .as_ref()
            .unwrap()
            .get_by_media_id(&id.to_uuid())
            .unwrap()
            .position,
        522.0
    );
    // The production refresh also updates global poster runtime scale.
    state.domains.ui.state.scaling_context = original_scaling;
    ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
        &mut state,
    );
    fs::write(evidence.join("proof.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "services": "isolated in-memory API and existing synthetic series/episode presets",
        "episode_id": id,
        "episode_code": code,
        "episode_title": episode.details.name,
        "saved_position_seconds": 522,
        "playback": "TEST ONLY: production request preparation runs, then the ordinary start request is intercepted before authorization. No playback acknowledgement, backend initialization, source resolution, elapsed time or progress write is simulated",
        "observed": &*observed.lock().unwrap(),
        "verified": ["series Save chooser remains available and opens canonical series", "episode parent link returns to the selected season on the series page", "pointer episode card inspects exact episode without a playback attempt", "Resume pointer emits exact displayed episode and 522-second offset", "Start over emits same episode at explicit zero", "Resume and Start over remain pointer-operable at user scale 1.5 with the same exact ID and offsets", "saved 522-second observation remains unchanged"],
        "display_only": ["missing watch state"],
        "renderer_recreated_between_captures": true,
        "same_application_state_retained": true,
        "not_established": ["real media playback", "real availability", "playback acknowledgement or Stop/Back restoration", "keyboard-only input", "fresh resume lookup", "visual acceptance", "phone or TV parity"]
    })).unwrap()).unwrap();
}
