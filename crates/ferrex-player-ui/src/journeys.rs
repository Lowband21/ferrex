//! The ways to start an episode, held to the same results.
//!
//! A journey launches the player, opens a page as a person finds it, sends what
//! that page sends and runs the application's own loop until it is quiet. Only
//! the decoder is left out: an admitted start is reported as playing.
//!
//! Nothing is loaded in advance unless the table says so. The faults that these
//! journeys keep away hid behind fixtures that held the whole library, and
//! behind tests that began with a player already at work.

use std::{
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use anyhow::{bail, ensure};
use ferrex_core::{
    api::types::{
        ApiResponse,
        discovery::{
            DiscoveryPlaybackHint, DiscoveryWatchState, DiscoveryWatchSummary,
        },
        media_references::{
            ResolveMediaReferencesRequest, ResolveMediaReferencesResponse,
            ResolvedMediaReference,
        },
    },
    domain::watch::{
        BeginOrdinaryViewingRequest, CanonicalMediaKey, ChannelProgressPolicy,
        GLOBAL_WATCH_VERSION, GlobalWatchItem, GlobalWatchQuery,
        GlobalWatchResponse, OrdinaryViewingBinding,
        OrdinaryViewingObservationRequest, OrdinaryViewingReceipt,
        OrdinaryViewingTerminal,
    },
    player_prelude::{
        EpisodeID, Library, LibraryId, Media, MediaID, MediaOps, SeasonID,
        SeriesID, SortBy, SortOrder,
    },
};
use ferrex_model::{
    LibraryLikeMut,
    channels::CanonicalProvider,
    watch::{EpisodeKey, NextEpisode, NextReason},
};
use ferrex_player_auth::service::AuthService;
use ferrex_player_playback::{
    contract::{
        EndReason, EventSequence, PlaybackCapabilities,
        PlaybackPositionObservation, PlaybackSnapshot, PlaybackSource,
        PlaybackState, PlaybackTarget,
    },
    state::SeriesEpisodes,
};
use ferrex_player_repository::{Accessor, ReadWrite};
use ferrex_presentation::connection_lifecycle::ConnectionFailure;
use ferrex_remote_core::{party::PartyMedia, wire::Text};
use futures::{
    StreamExt,
    stream::{LocalBoxStream, SelectAll},
};
use iced::Task;
use uuid::Uuid;

use crate::{
    activity::{Activity, activity, contradictions},
    common::messages::{ContentTaskAuthority, DomainMessage},
    connection,
    domains::{
        library::{
            series::{self, SeriesStatus},
            startup,
        },
        player::{self, messages::PlayerMessage},
        ui::{
            channels::authoring::personal::commands::directory_tests::directory_capabilities,
            feedback_ui::alerts,
            home_rows::{
                actions::{self, Action},
                runtime::layout::{
                    self,
                    tests::{self as home, Answer, AnsweringServer},
                },
            },
            library_ui::{
                LibraryUiMessage, browse_actions,
                query_state::{AcceptedQuery, FilterDraft},
            },
            menu::{MenuButton, PosterMenuMessage},
            messages::UiMessage,
            playback_ui::{PlaybackMessage, orders, ordinary},
            shell_ui::{Scope, UiShellMessage, navigation},
            tabs::{TabId, TabState},
            types::ViewState,
            views::{
                library_surface::MediaKey, virtual_carousel::types::CarouselKey,
            },
            windows::WindowKind,
        },
    },
    infra::api_types::LibraryType,
    remote,
    state::State,
};

/// How long a journey waits for what should happen, on a busy machine too.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long it then looks for what should not happen.
const QUIET: Duration = Duration::from_millis(250);
/// How many run side by side. They share one thread.
const TOGETHER: usize = 4;

const LIBRARY: LibraryId = LibraryId(Uuid::from_u128(5));
const SERIES: SeriesID = SeriesID(Uuid::from_u128(20));
const SEASON: SeasonID = SeasonID(Uuid::from_u128(23));
const FIRST: EpisodeID = EpisodeID(Uuid::from_u128(21));
const SECOND: EpisodeID = EpisodeID(Uuid::from_u128(24));

/// Where Play is pressed, or who else starts an episode on this screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartFrom {
    EpisodePage,
    /// "Play next", as on a series opened from a collection.
    SeriesPage,
    HomeCard,
    HomeMenu,
    BrowseCard,
    OtherDevice,
    Party,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Situation {
    Alone,
    /// A party is open and has nothing on.
    PartyOpen,
    /// This screen follows another device of the account.
    Following,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    Plays,
    /// The party is asked what to do with the title, or shown the episodes of
    /// the series.
    Offered,
}

impl StartFrom {
    const ALL: [Self; 7] = [
        Self::EpisodePage,
        Self::SeriesPage,
        Self::HomeCard,
        Self::HomeMenu,
        Self::BrowseCard,
        Self::OtherDevice,
        Self::Party,
    ];

    /// What a start leads to, whatever page it comes from. `None` cannot
    /// happen: the server moves no playback onto a screen in a party, and a
    /// party starts its own titles.
    fn expected(self, situation: Situation) -> Option<Expected> {
        match (self, situation) {
            (
                Self::EpisodePage
                | Self::SeriesPage
                | Self::HomeCard
                | Self::HomeMenu
                | Self::BrowseCard,
                Situation::PartyOpen,
            ) => Some(Expected::Offered),
            (
                Self::EpisodePage
                | Self::SeriesPage
                | Self::HomeCard
                | Self::HomeMenu
                | Self::BrowseCard,
                Situation::Alone | Situation::Following,
            )
            | (Self::OtherDevice | Self::Party, Situation::Alone) => {
                Some(Expected::Plays)
            }
            (
                Self::OtherDevice | Self::Party,
                Situation::PartyOpen | Situation::Following,
            ) => None,
        }
    }
}

struct App {
    state: Box<State>,
    running: SelectAll<LocalBoxStream<'static, DomainMessage>>,
    started: Vec<MediaID>,
    /// The messages so far, for the report of a journey that fails.
    handled: Vec<&'static str>,
    /// What this screen said of itself that cannot be true together.
    contradictions: Vec<String>,
    /// The server admits each title first, and hears how it goes.
    reports: bool,
    server: AnsweringServer,
}

fn reference(id: MediaID) -> Option<Media> {
    let bundle = home::series_bundle();
    match id {
        MediaID::Series(series) if series == SERIES => {
            Some(Media::Series(Box::new(bundle.series)))
        }
        MediaID::Episode(id) => bundle
            .episodes
            .into_iter()
            .find(|episode| episode.id == id)
            .map(|episode| Media::Episode(Box::new(episode))),
        _ => None,
    }
}

/// What a server knows that keeps account of what plays.
#[derive(Default)]
struct Account {
    device: OnceLock<Uuid>,
    /// Each command to begin a title, as often as it came.
    begins: Mutex<Vec<(Uuid, MediaID)>>,
    /// The titles that were played to their end.
    ends: Mutex<Vec<MediaID>>,
}

impl Account {
    fn answer(&self, line: &str, body: &[u8]) -> Answer {
        let key = |media: MediaID| CanonicalMediaKey::Episode {
            provider: CanonicalProvider::Tmdb,
            series_id: 1,
            season_number: 1,
            episode_number: if media == MediaID::Episode(FIRST) {
                1
            } else {
                2
            },
        };
        let data = if line.contains("/channels/capabilities ") {
            serde_json::to_value(directory_capabilities())
        } else if line.contains("/watch/global/query ") {
            let asked: GlobalWatchQuery = serde_json::from_slice(body).unwrap();
            let items =
                asked.media_ids.into_iter().map(|media_id| GlobalWatchItem {
                    media_id,
                    canonical_media_key: key(media_id),
                    is_watched: false,
                    completion_count: 0,
                    revision: 1,
                    last_completed_at: None,
                });
            serde_json::to_value(GlobalWatchResponse {
                version: GLOBAL_WATCH_VERSION,
                items: items.collect(),
                watch_revision: 1,
            })
        } else if line.contains("/observations") {
            let asked: OrdinaryViewingObservationRequest =
                serde_json::from_slice(body).unwrap();
            let ended = asked.terminal == OrdinaryViewingTerminal::Eof;
            if ended {
                self.ends.lock().unwrap().push(asked.binding.media_id);
            }
            serde_json::to_value(OrdinaryViewingReceipt {
                command_id: asked.command_id,
                viewing_id: asked.binding.viewing_id,
                accepted_event_sequence: asked.event_sequence,
                viewing_revision: asked.expected_viewing_revision + 1,
                ordinary_watch_revision: 1,
                global_watch_revision: 1,
                completion_applied: ended,
                playback_closed: asked.terminal
                    != OrdinaryViewingTerminal::Heartbeat,
            })
        } else if line.contains("/watch/viewings") {
            let asked: BeginOrdinaryViewingRequest =
                serde_json::from_slice(body).unwrap();
            let mut begins = self.begins.lock().unwrap();
            begins.push((asked.command_id, asked.media_id));
            // The same command gets the same answer.
            let id = asked.command_id.as_u128();
            serde_json::to_value(OrdinaryViewingBinding {
                version: 1,
                viewing_id: Uuid::from_u128(id ^ 1),
                media_id: asked.media_id,
                canonical_media_key: key(asked.media_id),
                device_id: *self.device.get().unwrap(),
                delivery_id: Uuid::from_u128(id ^ 2),
                server_generation: 1,
                revision: 1,
                progress_policy: ChannelProgressPolicy::Ordinary,
            })
        } else if line.contains("/ticket ") {
            Ok(serde_json::json!({"access_token": "ticket", "expires_in": 900}))
        } else {
            return answer(line, body);
        };
        let data = serde_json::to_vec(&ApiResponse::success(data.unwrap()));
        Some(("application/json", data.unwrap()))
    }
}

/// The server knows one library, with one series of two episodes.
fn answer(line: &str, body: &[u8]) -> Answer {
    if line.contains("/libraries ") {
        let mut library =
            Library::new("Series".into(), LibraryType::Series, vec![]);
        library.id = LIBRARY;
        let list = rkyv::to_bytes::<rkyv::rancor::Error>(&vec![library]);
        return Some(("application/octet-stream", list.unwrap().to_vec()));
    }
    if line.contains("/media/references:resolve ") {
        let asked: ResolveMediaReferencesRequest =
            serde_json::from_slice(body).unwrap();
        let items = asked.media_ids.iter().map(|id| {
            let reference = reference(*id);
            ResolvedMediaReference {
                media_id: *id,
                library_id: reference.as_ref().map(|_| LIBRARY),
                reference,
            }
        });
        let found = ResolveMediaReferencesResponse {
            schema_version: 1,
            request_id: asked.request_id,
            items: items.collect(),
            authority: asked.expected.unwrap(),
        };
        let found = serde_json::to_vec(&ApiResponse::success(found)).unwrap();
        return Some(("application/json", found));
    }
    if line.contains(&format!("/series-bundles/{} ", SERIES.0)) {
        let bundle =
            rkyv::to_bytes::<rkyv::rancor::Error>(&home::series_bundle());
        return Some(("application/octet-stream", bundle.unwrap().to_vec()));
    }
    if line.contains("/watch/series/1/next ") {
        let next = Some(NextEpisode {
            key: EpisodeKey {
                tmdb_series_id: 1,
                season_number: 1,
                episode_number: 1,
            },
            playable_media_id: Some(FIRST.0),
            reason: NextReason::FirstUnwatched,
        });
        let next = serde_json::to_vec(&ApiResponse::success(next)).unwrap();
        return Some(("application/json", next));
    }
    None
}

impl App {
    /// The desktop on Home, once its own startup has read which libraries
    /// there are. It holds no title but those that `series_held` adds.
    async fn launch(series_held: bool) -> Self {
        Self::launch_on(series_held, answer).await
    }

    /// The same with a server that keeps account of what plays.
    async fn launch_reporting() -> (Self, Arc<Account>) {
        let account = Arc::new(Account::default());
        let server = account.clone();
        let mut app =
            Self::launch_on(true, move |line, body| server.answer(line, body))
                .await;
        let login = crate::infra::preset_stubs::StubAuthService::new();
        let device = login.current_device_id().await.unwrap();
        account.device.set(device).unwrap();
        app.state.domains.auth.state.auth_service = Arc::new(login);
        app.reports = true;
        (app, account)
    }

    async fn launch_on(
        series_held: bool,
        answer: impl Fn(&str, &[u8]) -> Answer + Send + Sync + 'static,
    ) -> Self {
        let (mut state, server) = home::fixture_answering(
            |wire| {
                let item = &mut wire.rows[0].items[2];
                item.playback.as_mut().unwrap().hint =
                    DiscoveryPlaybackHint::Resume;
                item.watch = Some(DiscoveryWatchSummary {
                    state: DiscoveryWatchState::InProgress,
                    progress: Some(0.25),
                    position_seconds: Some(45.0),
                    duration_seconds: Some(180.0),
                    last_watched_epoch_seconds: None,
                });
            },
            |state| {
                state
                    .windows
                    .set(WindowKind::Main, iced::window::Id::unique());
                state.window_size = iced::Size::new(1920., 1080.);
                state.interface_mode = crate::state::InterfaceMode::Desktop;
                state.tab_manager.get_or_create_tab(TabId::Home);
                state.tab_manager.set_active_tab(TabId::Home);
                navigation::stack(state, &[ViewState::Library]);
                *state.media_repo.write() = None;
                state.disk_media_repo_cache = None;
            },
            answer,
        )
        .await;
        state.domains.settings.playback.auto_play_next = true;
        let mut app = Self {
            state,
            running: SelectAll::new(),
            started: vec![],
            handled: vec![],
            contradictions: vec![],
            reports: false,
            server,
        };
        // What the connection says once this device may read them.
        let startup = startup::Message::AccessChanged;
        app.send(DomainMessage::LibraryStartup(startup));
        app.run_until(|app| app.library().is_initialized())
            .await
            .unwrap();
        let steps = std::mem::take(&mut app.handled);
        assert!(app.library().is_initialized(), "no libraries: {steps:?}");
        if series_held {
            let bundle =
                rkyv::to_bytes::<rkyv::rancor::Error>(&home::series_bundle());
            app.library()
                .install_series_bundle(LIBRARY, SERIES, bundle.unwrap())
                .unwrap();
        }
        app
    }

    fn library(&self) -> &Accessor<ReadWrite> {
        &self.state.domains.library.state.repo_accessor
    }

    fn enter(&mut self, situation: Situation) {
        match situation {
            Situation::Alone => {}
            Situation::PartyOpen => {
                let task = remote::party::load_tests::enter_party(
                    &mut self.state,
                    None,
                );
                self.watch(task);
            }
            Situation::Following => remote::follow_test_source(&mut self.state),
        }
    }

    /// Puts what the page itself loaded into the library, and nothing else.
    fn open_page(&mut self, view: ViewState, shown: MediaID) {
        let shown = reference(shown).unwrap();
        if self.library().get(&shown.media_id()).is_err() {
            self.library().upsert(shown, &LIBRARY).unwrap();
        }
        navigation::stack(&mut self.state, &[ViewState::Library, view]);
    }

    /// The library's own page after its query, which found one series.
    fn open_library(&mut self) {
        let state = &mut *self.state;
        let authority = ContentTaskAuthority::capture(state).unwrap();
        let tab = TabId::Library(LIBRARY);
        assert!(state.tab_manager.set_active_tab(tab));
        state.domains.ui.state.scope = Scope::Library(LIBRARY);
        let Some(TabState::Library(grid)) = state.tab_manager.get_tab_mut(tab)
        else {
            unreachable!()
        };
        grid.cached_index_ids = vec![SERIES.0];
        grid.query.applied = Some(AcceptedQuery {
            request: Uuid::new_v4(),
            filters: FilterDraft::default().spec(
                LibraryType::Series,
                SortBy::Title,
                SortOrder::Ascending,
            ),
            authority,
        });
    }

    fn press(&mut self, from: StartFrom) {
        let occurrence = |state: &State| {
            let here = layout::visit(state);
            let shown = layout::snapshot(state).unwrap();
            let key =
                shown.occurrences(&shown.wire().rows[0]).nth(2).unwrap().0;
            (here, key)
        };
        let message = match from {
            StartFrom::EpisodePage => {
                self.open_page(
                    ViewState::EpisodeDetail { episode_id: FIRST },
                    MediaID::Episode(FIRST),
                );
                PlaybackMessage::PlayMediaWithIdAt(
                    MediaID::Episode(FIRST),
                    45.0,
                )
                .into()
            }
            StartFrom::SeriesPage => {
                self.open_page(
                    ViewState::SeriesDetail { series_id: SERIES },
                    MediaID::Series(SERIES),
                );
                PlaybackMessage::PlaySeriesNextEpisode(SERIES).into()
            }
            StartFrom::HomeCard => {
                let (here, key) = occurrence(&self.state);
                actions::poster_action(&self.state, here, &key, Action::Play)
                    .expect("Home offers Play")
            }
            StartFrom::HomeMenu => {
                let (here, key) = occurrence(&self.state);
                let poster = layout::poster_key(here, &key);
                self.send(DomainMessage::Ui(UiMessage::PosterMenu(
                    PosterMenuMessage::Open(poster.clone()),
                )));
                UiMessage::PosterMenu(PosterMenuMessage::ButtonClicked(
                    poster,
                    MenuButton::Play,
                ))
            }
            StartFrom::BrowseCard => {
                self.open_library();
                let series = MediaKey {
                    library_id: LIBRARY,
                    media_id: MediaID::Series(SERIES),
                };
                LibraryUiMessage::BrowseAction(browse_actions::Message::Start(
                    series,
                    browse_actions::Action::Play,
                ))
                .into()
            }
            StartFrom::OtherDevice => {
                let load = remote::load_test_command(FIRST.0);
                return self.send(DomainMessage::Remote(load));
            }
            StartFrom::Party => {
                let Some(Media::Episode(episode)) =
                    reference(MediaID::Episode(FIRST))
                else {
                    unreachable!()
                };
                let media = PartyMedia {
                    item: FIRST.0,
                    file: episode.file.id,
                    title: Text::new("Owned episode").unwrap(),
                    episode: true,
                    duration_us: None,
                };
                let task = remote::party::load_tests::enter_party(
                    &mut self.state,
                    Some(media),
                );
                return self.watch(task);
            }
        };
        self.send(DomainMessage::Ui(message));
    }

    fn watch(&mut self, task: Task<DomainMessage>) {
        if let Some(stream) = iced_runtime::task::into_stream(task) {
            let messages = stream.filter_map(|action| async move {
                match action {
                    iced_runtime::Action::Output(message) => Some(message),
                    _ => None,
                }
            });
            self.running.push(messages.boxed_local());
        }
    }

    fn send(&mut self, message: DomainMessage) {
        let name = message.name();
        self.handled.push(name);
        let task = crate::update::update(&mut self.state, message);
        let found = contradictions(&self.state);
        if !found.is_empty() {
            self.contradictions.push(format!("{found:?} after {name}"));
        }
        self.watch(task);
    }

    fn receive(&mut self, mut message: DomainMessage) {
        while let DomainMessage::ContentScoped {
            authority,
            message: inner,
        } = message
        {
            if !authority.is_current(&self.state) {
                return;
            }
            message = *inner;
        }
        match message {
            DomainMessage::Ui(UiMessage::Playback(
                PlaybackMessage::Ordinary(ordinary::Message::Start(start)),
            )) if !self.reports => self.play(start),
            DomainMessage::Player(PlayerMessage::StreamSourceResolved {
                attempt,
                result,
            }) if self.reports => match result {
                Ok(source) => self.open(attempt, source),
                Err(refusal) => panic!("no source: {}", refusal.message),
            },
            message => self.send(message),
        }
    }

    /// In place of the decoder.
    fn play(&mut self, start: ordinary::Start) {
        let player = &mut self.state.domains.player.state;
        if start.attempt != player.playback_attempt {
            return;
        }
        player.current_media_id = Some(start.media.media_id);
        player.current_media = Some(start.media);
        self.show(None);
    }

    /// In place of the decoder, for a title that the server has admitted.
    fn open(&mut self, attempt: u64, source: PlaybackSource) {
        let player = &mut self.state.domains.player.state;
        if player.pending_source_attempt != Some(attempt) {
            return;
        }
        player.pending_source_attempt = None;
        player.is_resolving_stream_url = false;
        player.set_playback_source(source);
        self.show(Some(EventSequence::FIRST));
    }

    /// The first picture of the title. A decoder counts what it reports.
    fn show(&mut self, event: Option<EventSequence>) {
        let player = &mut self.state.domains.player.state;
        player.playback_generation = player.playback_generation.next().unwrap();
        let mut snapshot = PlaybackSnapshot::new(
            player.playback_generation,
            PlaybackTarget::MPV_NATIVE_WINDOW,
            PlaybackCapabilities::default(),
        );
        snapshot.state = PlaybackState::Playing;
        snapshot.last_sequence = event;
        snapshot.last_position_sequence = event;
        snapshot.first_playing_position = event.map(|sequence| {
            let position = snapshot.position;
            PlaybackPositionObservation { sequence, position }
        });
        player.test_snapshot = Some(snapshot);
        let id = player.current_media_id.unwrap();
        self.state.domains.ui.state.view = ViewState::Player;
        self.started.push(id);
        self.send(DomainMessage::Player(PlayerMessage::ShowControls));
    }

    /// Nobody answers any more, which the connection notices by itself.
    fn lose_the_server(&mut self) {
        self.server.away(true);
        let lost = Err(ConnectionFailure::Network);
        let task = connection::testing::reverify(&mut self.state, lost);
        self.watch(task);
        assert!(self.state.connection.away());
    }

    fn find_the_server(&mut self) {
        self.server.away(false);
        let access = self.state.content_access.as_deref().cloned().unwrap();
        let task = connection::testing::reverify(&mut self.state, Ok(access));
        self.watch(task);
        assert!(self.state.connection.network_actions());
    }

    /// What this screen tells the viewer without being asked.
    fn says(&self) -> Vec<&str> {
        let news = &self.state.domains.ui.state.toast_manager;
        let mut said: Vec<_> =
            news.toasts.iter().map(|t| t.message.as_str()).collect();
        if alerts::count(&self.state) > 0 {
            said.push("a sign for warnings");
        }
        if self.state.ordinary_playback.retry_available() {
            said.push("a sign for playback");
        }
        said
    }

    /// Runs the application until `done`, and then until it is quiet. Whether
    /// it came to `done` is for the caller to check.
    async fn run_until(
        &mut self,
        done: impl Fn(&Self) -> bool,
    ) -> anyhow::Result<()> {
        let limit = tokio::time::Instant::now() + PATIENCE;
        while !done(self) {
            match tokio::time::timeout_at(limit, self.running.next()).await {
                Ok(Some(message)) => self.receive(message),
                Ok(None) | Err(_) => break,
            }
        }
        for _ in 0..2000 {
            match tokio::time::timeout(QUIET, self.running.next()).await {
                Ok(Some(message)) => self.receive(message),
                Ok(None) | Err(_) => {
                    let found = &self.contradictions;
                    ensure!(found.is_empty(), "is at odds: {found:?}");
                    return Ok(());
                }
            }
        }
        bail!("the application never comes to rest")
    }

    /// Reported as the decoder does, so that a party hears of it as well.
    fn reach_the_end(&mut self) {
        let player = &mut self.state.domains.player.state;
        let attempt = player.playback_attempt;
        let snapshot = player.test_snapshot.as_mut().unwrap();
        snapshot.state = PlaybackState::Ended;
        snapshot.end_reason = Some(EndReason::Eof);
        snapshot.last_sequence = snapshot.last_sequence.and_then(|s| s.next());
        let ended = PlayerMessage::PlaybackEnded {
            attempt,
            generation: snapshot.generation,
            sequence: snapshot.last_sequence.map_or(0, |s| s.get()),
        };
        player.pending_eof = Some((attempt, snapshot.clone()));
        self.send(DomainMessage::Player(ended));
    }

    /// Reads the libraries again, as after one was edited or started over. The
    /// new list comes without the titles that this device held.
    async fn read_libraries_again(&mut self) {
        let lost = std::cell::Cell::new(false);
        self.send(DomainMessage::LibraryStartup(startup::Message::Reload));
        self.run_until(|app| {
            let status = series::status(&app.state, SERIES);
            lost.set(lost.get() || status != SeriesStatus::Loaded);
            lost.get()
        })
        .await
        .unwrap();
        assert!(lost.get(), "still held: {:?}", self.handled);
    }

    fn series_is_here(&self) -> bool {
        series::playing(&self.state) == Some(SeriesStatus::Loaded)
    }

    /// What the player offers and shows beside the first episode.
    fn knows_the_series(&self) -> anyhow::Result<()> {
        let player = &self.state.domains.player.state;
        ensure!(
            player.series_episodes == SeriesEpisodes::Known,
            "its episodes stay {:?}",
            player.series_episodes
        );
        ensure!(
            player.queue.as_ref().is_some_and(|queue| queue.can_next),
            "no way to the next episode"
        );
        let series = home::series_bundle().series.title.to_string();
        let title = player.display_title();
        ensure!(
            title.is_some_and(|title| title.starts_with(&series)),
            "is titled {title:?}, without {series:?}"
        );
        Ok(())
    }

    fn left_the_player(&self) -> bool {
        !matches!(
            self.state.domains.ui.state.view,
            ViewState::Player | ViewState::LoadingVideo { .. }
        )
    }

    /// Whether the page on screen has what it shows.
    fn page_opens(&self) -> bool {
        let repo = &self.state.domains.ui.state.repo_accessor;
        match self.state.domains.ui.state.view {
            ViewState::Library => true,
            ViewState::SeriesDetail { series_id } => {
                repo.get_series_yoke(&MediaID::Series(series_id)).is_ok()
                    && repo
                        .get_series_seasons(&series_id)
                        .is_ok_and(|seasons| !seasons.is_empty())
            }
            ViewState::EpisodeDetail { episode_id } => {
                repo.get_episode_yoke(&MediaID::Episode(episode_id)).is_ok()
            }
            _ => false,
        }
    }
}

/// Says what went wrong instead of panicking. A panic ends the whole table and
/// hides the other journeys.
async fn journey(
    app: &mut App,
    from: StartFrom,
    expected: Expected,
) -> anyhow::Result<()> {
    app.press(from);
    if expected == Expected::Offered {
        app.run_until(|app| remote::party::offered(&app.state))
            .await?;
        ensure!(app.started.is_empty(), "plays on its own");
        ensure!(remote::party::offered(&app.state), "nobody is asked");
        return Ok(());
    }
    app.run_until(App::series_is_here).await?;
    let first = [MediaID::Episode(FIRST)];
    ensure!(app.started == first, "starts {:?}", app.started);
    let doing = activity(&app.state);
    let expected = if from == StartFrom::Party {
        Activity::Party
    } else {
        Activity::Alone
    };
    ensure!(doing == expected, "counts as {doing:?}");
    ensure!(
        !remote::series_queue_follower(&app.state),
        "still follows the other device"
    );
    app.knows_the_series()?;
    app.reach_the_end();
    if from == StartFrom::Party {
        // The party says what follows.
        app.run_until(App::left_the_player).await?;
        ensure!(app.started == first, "goes on without the party");
        return Ok(());
    }
    app.run_until(|app| app.started.len() > 1).await?;
    let both = [MediaID::Episode(FIRST), MediaID::Episode(SECOND)];
    ensure!(app.started == both, "the next episode does not follow");
    if from != StartFrom::OtherDevice {
        ensure!(
            crate::domains::player::cut::can_cross(&app.state),
            "autoplay lost the return action"
        );
    }
    app.reach_the_end();
    app.run_until(|app| {
        crate::domains::player::cut::modal(&app.state) || app.left_the_player()
    })
    .await?;
    if crate::domains::player::cut::modal(&app.state) {
        app.send(DomainMessage::Player(PlayerMessage::NavigateBack));
    } else {
        ensure!(
            from == StartFrom::OtherDevice,
            "an ordinary ending was skipped"
        );
    }
    app.run_until(App::left_the_player).await?;
    ensure!(app.left_the_player(), "Done left the player open");
    ensure!(app.started == both, "something follows the last one");
    let view = &app.state.domains.ui.state.view;
    ensure!(app.page_opens(), "ends on {view:?}, which cannot open");
    Ok(())
}

#[tokio::test]
async fn an_episode_plays_the_same_wherever_it_is_started() {
    let mut journeys = Vec::new();
    for from in StartFrom::ALL {
        for series_held in [false, true] {
            for situation in
                [Situation::Alone, Situation::PartyOpen, Situation::Following]
            {
                if let Some(expected) = from.expected(situation) {
                    journeys.push((from, series_held, situation, expected));
                }
            }
        }
    }
    let failed: Vec<_> = futures::stream::iter(journeys)
        .map(|(from, series_held, situation, expected)| async move {
            let what =
                format!("{from:?}, {situation:?}, series held: {series_held}");
            // Should the application panic, these lines tell where.
            println!("{what}: begins");
            let mut app = App::launch(series_held).await;
            app.enter(situation);
            let ended = journey(&mut app, from, expected).await;
            println!("{what}: ends");
            let error = ended.err()?;
            let shown = &app.state.domains.ui.state.error_message;
            let steps = &app.handled;
            Some(format!("{what}: {error}, shows {shown:?} after {steps:?}"))
        })
        .buffer_unordered(TOGETHER)
        .filter_map(std::future::ready)
        .collect()
        .await;
    assert!(failed.is_empty(), "failed:\n{}", failed.join("\n"));
}

/// The server restarts while an episode plays or just as it ends. So it hears
/// late of the end, and admits the next episode only after that. Until then
/// the viewer learns what the player waits for, and has nothing to do.
#[tokio::test]
async fn the_next_episode_follows_when_the_server_restarts() {
    let first = MediaID::Episode(FIRST);
    let second = MediaID::Episode(SECOND);
    let loads = |app: &App| player::view::starts_soon(&app.state);
    for noticed in [true, false] {
        let (mut app, account) = App::launch_reporting().await;
        app.press(StartFrom::EpisodePage);
        app.run_until(|app| app.series_is_here() && orders::owns(&app.state))
            .await
            .unwrap();
        assert_eq!(app.started, [first], "{:?}", app.handled);
        assert!(orders::owns(&app.state), "the queue goes on by itself");

        if noticed {
            // It plays on, so this is nobody's business.
            app.lose_the_server();
            app.run_until(|_| true).await.unwrap();
            assert!(app.says().is_empty(), "{:?}", app.says());
            assert!(!loads(&app));
        } else {
            app.server.away(true);
        }
        app.reach_the_end();
        app.run_until(|_| true).await.unwrap();
        if !noticed {
            app.lose_the_server();
        }
        // More than one attempt passes.
        app.run_until(|app| !app.says().is_empty()).await.unwrap();
        assert_eq!(app.says(), ["Waiting for the server…"]);
        assert!(loads(&app), "the picture stays black");
        assert_eq!(app.started, [first]);
        assert!(!app.left_the_player());

        app.find_the_server();
        app.run_until(|app| app.started.len() > 1).await.unwrap();
        assert_eq!(app.started, [first, second], "{:?}", app.handled);
        assert!(app.says().is_empty(), "{:?}", app.says());
        assert!(orders::owns(&app.state), "the queue goes on");

        // Each of them began once, and the end counts once.
        let mut begins = account.begins.lock().unwrap().clone();
        begins.dedup();
        let begun: Vec<_> = begins.iter().map(|(_, media)| *media).collect();
        assert_eq!(begun, [first, second]);
        assert_eq!(*account.ends.lock().unwrap(), [first]);
    }
}

/// Stop once and a persistent preference both hold the same ordinary
/// continuation. The first press in the dark only reveals the controls.
#[tokio::test]
async fn manual_ending_preserves_order_and_the_way_back() {
    use crate::common::focus::SpatialAction;
    use crate::domains::player::cut;
    for once in [true, false] {
        let mut app = App::launch(true).await;
        app.state.domains.settings.playback.auto_play_next = once;
        app.press(StartFrom::EpisodePage);
        app.run_until(App::series_is_here).await.unwrap();
        if once {
            let toggle = cut::toggle_stop_for_test(&app.state)
                .expect("enabled for this episode");
            app.send(toggle);
        }
        app.reach_the_end();
        app.run_until(|a| cut::modal(&a.state)).await.unwrap();
        assert!(cut::modal(&app.state));
        assert_eq!(app.started, [MediaID::Episode(FIRST)]);
        let activate = |app: &mut App| {
            let task = cut::spatial(&app.state, SpatialAction::Activate)
                .unwrap()
                .task;
            app.watch(task);
        };
        activate(&mut app);
        app.run_until(|_| true).await.unwrap();
        assert_eq!(app.started.len(), 1);
        activate(&mut app);
        app.run_until(|a| a.started.len() == 2).await.unwrap();
        assert_eq!(
            app.started,
            [MediaID::Episode(FIRST), MediaID::Episode(SECOND)]
        );
        assert!(!cut::modal(&app.state));
        assert!(cut::can_cross(&app.state));
        assert_eq!(app.state.domains.settings.playback.auto_play_next, once);
        app.reach_the_end();
        app.run_until(|a| cut::modal(&a.state)).await.unwrap();
        app.send(DomainMessage::Player(PlayerMessage::NavigateBack));
        app.run_until(App::left_the_player).await.unwrap();
        assert!(app.page_opens());
    }
}

/// Hold the ordinary Start in the app loop while the viewer cancels. Even
/// a delivered, already admitted Start cannot undo Stay here or Done.
#[tokio::test]
async fn a_slow_automatic_start_can_be_cancelled_and_late_delivery_is_inert() {
    use crate::common::focus::{SpatialAction, SpatialDirection};
    use crate::domains::player::cut;

    for try_again in [false, true] {
        let mut app = App::launch(true).await;
        app.state.domains.settings.playback.auto_play_next = true;
        app.press(StartFrom::EpisodePage);
        app.run_until(App::series_is_here).await.unwrap();
        app.reach_the_end();
        let deadline = tokio::time::Instant::now() + PATIENCE;
        while !cut::modal(&app.state) {
            let message = tokio::time::timeout_at(deadline, app.running.next())
                .await
                .expect("autoplay did not reach the boundary")
                .unwrap();
            app.receive(message);
        }
        async fn send(app: &mut App, action: SpatialAction) {
            let task = cut::spatial(&app.state, action).unwrap().task;
            let mut stream = iced_runtime::task::into_stream(task).unwrap();
            let Some(iced_runtime::Action::Output(message)) =
                stream.next().await
            else {
                panic!("expected one player control");
            };
            app.send(message);
        }
        send(&mut app, SpatialAction::Activate).await; // wake
        send(&mut app, SpatialAction::Move(SpatialDirection::Up)).await;
        send(&mut app, SpatialAction::Activate).await; // Stay here
        app.run_until(|_| true).await.unwrap();
        assert_eq!(app.started, [MediaID::Episode(FIRST)]);
        assert!(cut::modal(&app.state));
        if try_again {
            send(&mut app, SpatialAction::Activate).await;
            app.run_until(|app| app.started.len() > 1).await.unwrap();
            assert_eq!(
                app.started,
                [MediaID::Episode(FIRST), MediaID::Episode(SECOND)]
            );
            assert!(cut::can_cross(&app.state));
            app.reach_the_end();
            app.run_until(|app| cut::modal(&app.state)).await.unwrap();
        }
        app.send(DomainMessage::Player(PlayerMessage::NavigateBack));
        app.run_until(App::left_the_player).await.unwrap();
        assert!(app.page_opens() && app.left_the_player());
    }
}

#[tokio::test]
async fn an_early_stop_never_enters_an_ending() {
    let mut app = App::launch(true).await;
    app.press(StartFrom::EpisodePage);
    app.run_until(App::series_is_here).await.unwrap();
    app.send(DomainMessage::Player(PlayerMessage::NavigateBack));
    app.run_until(App::left_the_player).await.unwrap();
    assert!(app.left_the_player());
    assert!(!crate::domains::player::cut::modal(&app.state));
    assert_eq!(app.started, [MediaID::Episode(FIRST)]);
}

/// A page can be open before its series arrives. All of its episodes show then,
/// not only the first few.
#[tokio::test]
async fn a_season_that_opened_before_its_series_shows_every_episode() {
    let mut app = App::launch(false).await;
    app.open_page(
        ViewState::EpisodeDetail { episode_id: FIRST },
        MediaID::Episode(FIRST),
    );
    app.send(DomainMessage::Ui(
        UiShellMessage::ViewSeason(SERIES, SEASON).into(),
    ));
    let row = CarouselKey::SeasonEpisodes(SEASON.0);
    let shown = |app: &App| {
        let rows = &app.state.domains.ui.state.carousel_registry;
        rows.get(&row).map(|row| row.total_items)
    };
    assert_eq!(shown(&app), Some(0), "the series is not here yet");
    app.run_until(|app| {
        series::status(&app.state, SERIES) == SeriesStatus::Loaded
    })
    .await
    .unwrap();
    assert_eq!(shown(&app), Some(2));
}

/// The companion app starts an episode without a word to the library.
#[tokio::test]
async fn an_episode_that_the_library_does_not_hold_gets_its_series() {
    let mut app = App::launch(false).await;
    let player = &mut app.state.domains.player.state;
    player.current_media_id = Some(MediaID::Episode(FIRST));
    app.send(DomainMessage::Player(PlayerMessage::ShowControls));
    app.run_until(App::series_is_here).await.unwrap();
    app.knows_the_series().unwrap();
}

#[tokio::test]
async fn libraries_read_again_take_nothing_from_a_page_or_the_player() {
    let mut app = App::launch(true).await;
    app.open_page(
        ViewState::EpisodeDetail { episode_id: FIRST },
        MediaID::Episode(FIRST),
    );
    app.read_libraries_again().await;
    assert!(app.page_opens(), "the page stays empty");

    app.press(StartFrom::EpisodePage);
    app.run_until(App::series_is_here).await.unwrap();
    app.read_libraries_again().await;
    app.knows_the_series().unwrap();
    app.reach_the_end();
    app.run_until(|app| app.started.len() > 1).await.unwrap();
    let both = [MediaID::Episode(FIRST), MediaID::Episode(SECOND)];
    assert_eq!(app.started, both, "the next episode follows");
}
