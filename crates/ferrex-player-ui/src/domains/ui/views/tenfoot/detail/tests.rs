//! What the page shows and what its controls start. The remote's way through
//! the rows is tested with the shared controller, and the native loop (measure,
//! scroll, draw) in `shell_ui/remote_scope/controller_tests/detail.rs`.

use super::{
    data::{Cards, READS},
    *,
};
use crate::{
    domains::{
        media::selectors,
        ui::{shell_ui::navigation, types::ViewState, views::detail::page},
    },
    infra::design_tokens::{ScalingContext, SizeProvider},
};
use ferrex_core::player_prelude::{
    EpisodeID, InProgressItem, MediaIDLike, SeasonID, SeriesID, UserWatchState,
};
use ferrex_presentation::couch_detail::CouchRowFact;
use uuid::Uuid;

/// A visit whose remote rests on `focus`, for tests that only carry it.
pub(crate) fn resting_on(focus: CouchFocus) -> TenFootDetailState {
    let mut detail = TenFootDetailState::new();
    let count = focus.index + 1;
    let row = match focus.row {
        CouchRow::Bar => CouchRowFact::Bar {
            controls: vec![BarPlace::Other; count as usize],
        },
        CouchRow::Notices => CouchRowFact::Notices { count },
        CouchRow::About => CouchRowFact::About { pages: count },
        CouchRow::Section { kind } => CouchRowFact::Section {
            kind,
            count,
            selected: None,
            subject: None,
        },
    };
    detail.couch.step(CouchEvent::Show { rows: vec![row] }, NOW);
    detail.couch.step(CouchEvent::Focus { focus }, NOW);
    detail
}

/// Library-backed series detail: `seasons` x `episodes` episodes and
/// `cast` credits installed as one catalogue bundle (the same path the
/// browse profile uses), with a current authority and focused main window.
/// With `tied`, each season's second episode reuses episode number 1, so
/// ordering ties are resolved by the repository's stable order.
pub(crate) async fn series_detail_state(
    seasons: u16,
    episodes: u16,
    cast: usize,
    tied: bool,
) -> (State, SeriesID, Vec<SeasonID>, Vec<EpisodeID>) {
    series_detail_state_with_seasons(
        &(1..=seasons).collect::<Vec<_>>(),
        episodes,
        cast,
        tied,
    )
    .await
}

pub(crate) async fn series_detail_state_with_seasons(
    season_numbers: &[u16],
    episodes: u16,
    cast: usize,
    tied: bool,
) -> (State, SeriesID, Vec<SeasonID>, Vec<EpisodeID>) {
    use ferrex_core::player_prelude::{
        EpisodeReference, MediaFile, SeasonReference, Series,
        SeriesBundleResponse,
    };
    use ferrex_model::numbers::{EpisodeNumber, SeasonNumber};
    use ferrex_player_api::{
        services::api::ApiService, testing::TestApiService,
    };
    use ferrex_player_auth::{AuthenticationFlow, types::AuthenticationMode};
    use ferrex_player_repository::media_repo::MediaRepo;
    let api = std::sync::Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let user = api.fetch_current_user().await.unwrap();
    let mut libraries = api.fetch_libraries().await.unwrap();
    for library in &mut libraries {
        library.media = None;
    }
    let library_id = libraries[0].id;
    let mut state = State::new("http://127.0.0.1:9".into());
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.is_authenticated = true;
    crate::infra::service_registry::init_registry(state.image_service.clone());
    state.api_service = api.clone();
    state.domains.media.state.api_service = Some(api);
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user,
        mode: AuthenticationMode::Online,
    };
    crate::connection::testing::bind(&mut state);
    state.window_size = iced::Size::new(1920.0, 1080.0);
    state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(1.0));
    let window = iced::window::Id::unique();
    state
        .windows
        .set(crate::domains::ui::windows::WindowKind::Main, window);
    state.windows.focused = Some(window);

    let now = chrono::Utc::now();
    let images = ferrex_model::image::MediaImages::default();
    let series_id = SeriesID(Uuid::from_u128(0x5e_0000_0000));
    let credits = (0..cast)
        .map(|i| {
            serde_json::json!({
                "id": i,
                "name": format!("Performer {i}"),
                "character": format!("Character {i}"),
                "order": i
            })
        })
        .collect::<Vec<_>>();
    let series = Series {
        id: series_id,
        library_id,
        tmdb_id: 1,
        title: "Profile Series".to_string().into(),
        details: serde_json::from_value(serde_json::json!({
            "id": 1,
            "name": "Profile Series",
            "overview": "A synthetic series used to profile the ten-foot detail page.",
            "external_ids": {},
            "images": images,
            "cast": credits,
            "crew": [],
            "available_episodes": season_numbers.len() * episodes as usize
        }))
        .unwrap(),
        endpoint: ferrex_model::urls::SeriesURL::from(
            "/series/profile".to_string(),
        ),
        discovered_at: now,
        created_at: now,
        theme_color: None,
    };
    let mut season_ids = Vec::new();
    let mut episode_ids = Vec::new();
    let mut season_refs = Vec::new();
    let mut episode_refs = Vec::new();
    for &season in season_numbers {
        let season_id =
            SeasonID(Uuid::from_u128(0x5e_0001_0000 + season as u128));
        season_ids.push(season_id);
        season_refs.push(SeasonReference {
            id: season_id,
            library_id,
            season_number: SeasonNumber::new(season),
            series_id,
            tmdb_series_id: 1,
            details: serde_json::from_value(serde_json::json!({
                "id": season,
                "season_number": season,
                "name": format!("Season {season}"),
                "episode_count": episodes,
                "external_ids": {},
                "images": images
            }))
            .unwrap(),
            endpoint: ferrex_model::urls::SeasonURL::from_string(format!(
                "/season/{season}"
            )),
            discovered_at: now,
            created_at: now,
            theme_color: None,
        });
        for episode in 1..=episodes {
            let episode_id = EpisodeID(Uuid::from_u128(
                0x5e_0002_0000 + season as u128 * 1_000 + episode as u128,
            ));
            episode_ids.push(episode_id);
            let number = if tied && episode == 2 { 1 } else { episode };
            episode_refs.push(EpisodeReference {
                id: episode_id,
                library_id,
                episode_number: EpisodeNumber::new(number),
                season_number: SeasonNumber::new(season),
                season_id,
                series_id,
                tmdb_series_id: 1,
                details: serde_json::from_value(serde_json::json!({
                    "id": season as u64 * 1_000 + episode as u64,
                    "episode_number": episode,
                    "season_number": season,
                    "name": format!("Episode {episode} of season {season}"),
                    "cast": [],
                    "external_ids": {},
                    "images": images
                }))
                .unwrap(),
                endpoint: ferrex_model::urls::EpisodeURL::from_string(
                    "/stream/file".to_string(),
                ),
                file: MediaFile {
                    id: episode_id.to_uuid(),
                    media_id: MediaID::Episode(episode_id),
                    path: std::path::PathBuf::from("/tmp/profile.mkv"),
                    filename: "profile.mkv".to_string(),
                    size: 1,
                    discovered_at: now,
                    created_at: now,
                    media_file_metadata: None,
                    library_id,
                },
                discovered_at: now,
                created_at: now,
            });
        }
    }
    // Reverse the bundle order so repository sorting, not insertion
    // order, owns the canonical (season, episode) order.
    season_refs.reverse();
    episode_refs.reverse();
    let mut repo = MediaRepo::new(
        rkyv::to_bytes::<rkyv::rancor::Error>(&libraries).unwrap(),
    )
    .unwrap();
    repo.install_series_bundle_internal(
        library_id,
        series_id,
        rkyv::to_bytes::<rkyv::rancor::Error>(&SeriesBundleResponse {
            library_id,
            series_id,
            series,
            seasons: season_refs,
            episodes: episode_refs,
        })
        .unwrap(),
    )
    .unwrap();
    *state.media_repo.write() = Some(repo);
    state.domains.ui.state.view =
        crate::domains::ui::types::ViewState::SeriesDetail { series_id };
    assert!(LayoutWitness::capture(&state).is_some());
    assert!(presentation_active(&state));
    (state, series_id, season_ids, episode_ids)
}

const SEASONS: CouchRow = CouchRow::Section {
    kind: SectionKind::Seasons,
};

/// The messages a press sends, once its tasks have run. What it measures on
/// screen is for the native loop to test.
async fn sent(result: DomainUpdateResult) -> Vec<String> {
    use futures::StreamExt;
    let Some(mut stream) = iced_runtime::task::into_stream(result.task) else {
        return Vec::new();
    };
    let mut messages = Vec::new();
    while let Some(action) = stream.next().await {
        match action {
            iced_runtime::Action::Output(message) => {
                messages.push(format!("{message:?}"));
            }
            iced_runtime::Action::Widget(_) => {}
            _ => panic!("a press sends messages and measures"),
        }
    }
    messages
}

async fn send(state: &mut State, message: TenFootDetailMessage) -> Vec<String> {
    sent(update_tenfoot_detail(state, message)).await
}

fn go(state: &mut State, direction: SpatialDirection) {
    drop(update_tenfoot_detail(
        state,
        TenFootDetailMessage::Move(direction),
    ));
}

fn at(state: &State) -> (CouchRow, u32) {
    let focus = state.domains.ui.state.tenfoot_detail.focus().unwrap();
    (focus.row, focus.index)
}

fn open_series(state: &mut State, series_id: SeriesID) {
    navigation::stack(
        state,
        &[ViewState::Library, ViewState::SeriesDetail { series_id }],
    );
}

fn select(state: &mut State, series_id: SeriesID, season_id: SeasonID) {
    drop(navigation::open(
        state,
        ViewState::SeasonDetail {
            series_id,
            season_id,
        },
        None,
    ));
}

/// The labels in a season's own panel, and why any cannot be used.
fn season_controls(state: &State) -> Vec<(String, Option<String>)> {
    Page::read(state)
        .seasons
        .unwrap()
        .bar
        .all()
        .into_iter()
        .map(|(_, control)| (control.label.clone(), control.reason.clone()))
        .collect()
}

fn in_progress(watch: &mut UserWatchState, id: EpisodeID, position: f32) {
    watch.in_progress.insert(
        id.to_uuid(),
        InProgressItem {
            ending_file_id: None,
            media_id: id.to_uuid(),
            position,
            duration: 1_200.0,
            last_watched: 1,
        },
    );
}

/// A real offline test repository and the native lifecycle grant used by
/// Story. No player, decoder or network service is needed.
pub(crate) async fn story_details() -> (Box<State>, SeriesID, Vec<EpisodeID>) {
    story_details_with_seasons(&[1], 3).await
}

pub(crate) async fn story_details_with_seasons(
    seasons: &[u16],
    per_season: u16,
) -> (Box<State>, SeriesID, Vec<EpisodeID>) {
    let (state, series, _, episodes) = Box::pin(
        series_detail_state_with_seasons(seasons, per_season, 0, false),
    )
    .await;
    let mut state = Box::new(state);
    let account = state.content_access.as_ref().unwrap().account_id;
    state
        .companion_api
        .set_token(Some(ferrex_core::player_prelude::AuthToken {
            access_token: "story-details-fixture".into(),
            refresh_token: String::new(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: Some(account),
            scope: Default::default(),
        }))
        .await;
    // This fixture uses a separate repository API stub. Mirror its test
    // grant onto the native client, as the ordinary production adapter does.
    state
        .companion_api
        .publish_content_access(state.content_access.clone());
    assert!(state.companion_api.story_connection(account).is_ok());
    open_series(&mut state, series);
    (state, series, episodes)
}

pub(crate) async fn story_movie_details()
-> (Box<State>, ferrex_core::player_prelude::MovieID) {
    use ferrex_core::player_prelude::{
        Media, MovieBatchId, MovieReferenceBatchResponse,
    };
    use ferrex_model::MediaID;
    use rkyv::rancor::Error;
    let (mut state, _, episodes) = story_details().await;
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    let Media::Episode(episode) = state
        .domains
        .ui
        .state
        .repo_accessor
        .get(&MediaID::Episode(episodes[0]))
        .unwrap()
    else {
        unreachable!()
    };
    let library_id = episode.library_id;
    let batch_id = MovieBatchId::new(1).unwrap();
    let movie = ferrex_player_api::testing::media_fixtures::movie_reference(
        library_id, batch_id, 43,
    );
    let movie_id = movie.id;
    state
        .media_repo
        .write()
        .as_mut()
        .unwrap()
        .install_movie_reference_batch_internal(
            library_id,
            batch_id,
            rkyv::to_bytes::<Error>(&MovieReferenceBatchResponse {
                library_id,
                batch_id,
                movies: vec![movie],
            })
            .unwrap(),
        )
        .unwrap();
    navigation::stack(
        &mut state,
        &[ViewState::Library, ViewState::MovieDetail { movie_id }],
    );
    let yoke = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_movie_yoke(&MediaID::Movie(movie_id))
        .unwrap();
    state
        .domains
        .ui
        .state
        .movie_yoke_cache
        .insert(movie_id.0, std::sync::Arc::new(yoke));
    (state, movie_id)
}

#[tokio::test]
async fn story_finder_can_open_beside_play_and_return_focus_on_the_couch() {
    use crate::{
        common::focus::SpatialAction,
        domains::ui::playback_ui::ordinary::{self, finder},
    };
    let (mut state, _, episodes) = story_details().await;
    finder::tests::enable(&mut state).await;
    let mut watch = UserWatchState::new();
    watch.completed.insert(episodes[0].to_uuid());
    state.domains.media.state.user_watch_state = Some(watch);
    let attempt = state.domains.player.state.playback_attempt;
    go(&mut state, SpatialDirection::Up);
    let page = Page::read(&state);
    assert_eq!(page.bar.row()[..2], [BarPlace::Primary, BarPlace::Other]);
    let (_, control) = page.bar.at(BarPlace::Other).unwrap();
    assert_eq!(control.label, "Find my place");
    assert!(
        page.bar
            .more()
            .iter()
            .any(|(_, c)| c.label == "Catch me up")
    );
    go(&mut state, SpatialDirection::Right);
    assert_eq!(at(&state), (CouchRow::Bar, 1));
    let press = control.press.as_ref().unwrap();
    assert_eq!(
        send(&mut state, TenFootDetailMessage::Activate).await,
        [format!("{press:?}")]
    );
    let DomainMessage::Ui(UiMessage::Playback(PlaybackMessage::Ordinary(
        message,
    ))) = press
    else {
        panic!("expected the local picker")
    };
    assert!(matches!(message, ordinary::Message::Finder(_)));
    drop(ordinary::update(&mut state, message.clone()));
    assert!(finder::active(&state));
    // Back is available while the server is still preparing the first picture.
    drop(finder::spatial(&mut state, SpatialAction::Back).unwrap());
    assert!(!finder::active(&state));
    assert_eq!(at(&state), (CouchRow::Bar, 1));
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
}

#[tokio::test]
async fn catch_up_on_the_couch_is_local_and_uses_the_displayed_episode() {
    let (mut state, _, episodes) = story_details().await;
    let mut watch = UserWatchState::new();
    state.domains.media.state.user_watch_state = Some(watch.clone());
    assert!(Page::read(&state).bar.at(BarPlace::Other).is_none());
    watch.completed.insert(episodes[0].to_uuid());
    state.domains.media.state.user_watch_state = Some(watch.clone());
    let page = Page::read(&state);
    let (_, control) = page.bar.at(BarPlace::Other).unwrap();
    assert_eq!(control.label, "Catch me up");
    assert_eq!(page.bar.row()[1], BarPlace::Other);
    let Some(DomainMessage::Ui(UiMessage::Playback(PlaybackMessage::CatchUp(
        request,
    )))) = &control.press
    else {
        panic!("expected local paused start")
    };
    assert!(matches!(
        request.activation(&state),
        Some(PlaybackMessage::PlayMediaWithIdAt(MediaID::Episode(id), 0.0))
            if id == episodes[1]
    ));
    // A new next-up decision must not start the episode we drew before it.
    watch.completed.insert(episodes[1].to_uuid());
    state.domains.media.state.user_watch_state = Some(watch);
    assert!(request.activation(&state).is_none());
}

/// Right beside Play, one trailer plays at once and several open a list. The
/// remote stays where it is when they are known late.
#[tokio::test]
async fn trailers_stand_beside_play_and_several_open_a_list() {
    use crate::domains::ui::playback_ui::trailers::{self, tests::known};
    let (mut state, series, _, _) = series_detail_state(1, 2, 0, false).await;
    state.domains.media.state.user_watch_state = Some(UserWatchState::new());
    open_series(&mut state, series);
    go(&mut state, SpatialDirection::Up);
    assert!(Page::read(&state).bar.at(BarPlace::Season).is_none());

    let files = known(&mut state, 1);
    assert_eq!(at(&state), (CouchRow::Bar, 0));
    let bar = Page::read(&state).bar;
    assert_eq!(bar.row()[..2], [BarPlace::Primary, BarPlace::Season]);
    assert_eq!(bar.at(BarPlace::Season).unwrap().1.label, "Trailer");
    go(&mut state, SpatialDirection::Right);
    assert_eq!(at(&state), (CouchRow::Bar, 1));
    let plays =
        |file| format!("{:?}", DomainMessage::Ui(trailers::press(file)));
    assert_eq!(
        send(&mut state, TenFootDetailMessage::Activate).await,
        [plays(&files[0])]
    );

    let files = known(&mut state, 3);
    let list = |state: &State| {
        let options = state.domains.ui.state.tenfoot_detail.options?;
        let page = Page::read(state);
        let slots = options.slots(&page).into_iter();
        Some(slots.map(|(_, c)| c.label.clone()).collect::<Vec<_>>())
    };
    let quiet = [""; 0];
    assert_eq!(
        send(&mut state, TenFootDetailMessage::Activate).await,
        quiet
    );
    assert_eq!(
        list(&state).unwrap(),
        ["Trailer 1 · 1:31", "Trailer 2 · 2:31", "Trailer 3 · 3:31"]
    );
    go(&mut state, SpatialDirection::Down);
    assert_eq!(
        send(&mut state, TenFootDetailMessage::Activate).await,
        [plays(&files[1])]
    );
    assert_eq!(list(&state), None);

    // Back closes the list, on the control that opened it.
    drop(send(&mut state, TenFootDetailMessage::Activate).await);
    assert!(list(&state).is_some());
    assert_eq!(send(&mut state, TenFootDetailMessage::Back).await, quiet);
    assert_eq!(list(&state), None);
    assert_eq!(at(&state), (CouchRow::Bar, 1));

    // Without the server it says why, and does nothing.
    state.connection = Default::default();
    let bar = Page::read(&state).bar;
    let (_, control) = bar.at(BarPlace::Season).unwrap();
    assert_eq!(control.label, "Trailers");
    assert!(!control.enabled() && control.reason.is_some());
    assert_eq!(
        send(&mut state, TenFootDetailMessage::Activate).await,
        quiet
    );

    let (mut state, _) = story_movie_details().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    known(&mut state, 1);
    assert_eq!(Page::read(&state).bar.row()[1], BarPlace::Season);
}

/// Specials have their own controls behind their tab. A press made on them
/// after another season was opened does nothing: it never plays or marks a
/// season it was not drawn for.
#[tokio::test]
async fn a_seasons_panel_acts_on_that_season_alone() {
    let (mut state, series, seasons, episodes) =
        series_detail_state_with_seasons(&[1, 0], 2, 0, false).await;
    let mut watch = UserWatchState::new();
    watch
        .completed
        .extend(episodes[..2].iter().map(|id| id.to_uuid()));
    state.domains.media.state.user_watch_state = Some(watch);
    open_series(&mut state, series);
    select(&mut state, series, seasons[1]);

    go(&mut state, SpatialDirection::Down);
    assert_eq!(at(&state), (SEASONS, 1), "the season shown");
    assert!(
        send(&mut state, TenFootDetailMessage::Activate)
            .await
            .is_empty()
    );
    assert_eq!(
        season_controls(&state)
            .into_iter()
            .map(|(label, _)| label)
            .collect::<Vec<_>>(),
        ["Play S0 E1", "Mark season watched", "Mark season unwatched"]
    );
    let drawn = Drawn::current(&state);
    let press = |index| TenFootDetailMessage::PressOption { index, drawn };
    let started = send(&mut state, press(0)).await;
    assert!(
        started[0].contains(&episodes[2].to_uuid().to_string()),
        "{started:?}"
    );

    send(&mut state, TenFootDetailMessage::Activate).await;
    select(&mut state, series, seasons[0]);
    for index in 0..3 {
        assert_eq!(send(&mut state, press(index)).await, [""; 0]);
        send(&mut state, TenFootDetailMessage::Activate).await;
    }
}

/// Nothing starts before the saved position is known, and a control that is
/// off says why. When the position cannot be read, playing from the beginning
/// is offered beside a retry.
#[tokio::test]
async fn a_control_that_is_off_says_why_and_does_nothing() {
    let (mut state, series, _, _) = series_detail_state(1, 2, 0, false).await;
    open_series(&mut state, series);
    let loading = season_controls(&state);
    assert_eq!(loading[0].0, "Checking watch progress…");
    assert!(loading[0].1.is_some());

    state.domains.ui.state.watch_status_unavailable = true;
    assert_eq!(
        season_controls(&state)[0],
        ("Play from beginning".into(), None)
    );
    let season = Page::read(&state).seasons.unwrap().tabs[0].id;
    select(&mut state, series, season);

    state.domains.ui.state.watch_status_unavailable = false;
    state.domains.media.state.user_watch_state = Some(UserWatchState::new());
    go(&mut state, SpatialDirection::Up);
    let ready = Drawn::current(&state);
    state.connection = Default::default();
    let page = Page::read(&state);
    let (_, play) = page.bar.at(BarPlace::Primary).unwrap();
    assert!(!play.enabled() && play.reason.is_some());
    let press = TenFootDetailMessage::Press {
        focus: CouchFocus {
            row: CouchRow::Bar,
            index: 0,
        },
        drawn: ready,
    };
    assert_eq!(send(&mut state, press).await, [""; 0]);
    assert_eq!(at(&state), (CouchRow::Bar, 0), "it still takes focus");
}

#[tokio::test]
async fn the_series_bar_and_next_episode_agree_on_a_late_resume() {
    let (mut state, series, episodes) = story_details().await;
    let mut watch = UserWatchState::new();
    // A 96% stop leaves 48 seconds in this 20-minute episode.
    in_progress(&mut watch, episodes[1], 1_152.);
    state.domains.media.state.user_watch_state = Some(watch.clone());
    assert_eq!(
        selectors::select_next_episode_for_series(&state, series),
        Some(episodes[0])
    );

    watch.resume_policy.completion_threshold = 0.98;
    watch.resume_policy.resume_min_remaining_seconds = 48.;
    state.domains.media.state.user_watch_state = Some(watch);
    assert_eq!(
        selectors::select_next_episode_for_series(&state, series),
        Some(episodes[1])
    );
    let view = Page::read(&state);
    let (_, play) = view.bar.at(BarPlace::Primary).unwrap();
    assert_eq!(play.label, "Resume S1 E2 · 19:12");
    assert_eq!(view.progress, Some(0.96));
}

/// Whatever has been watched, Play names and starts the episode the player's
/// own selector would, and Start over goes back to the first.
#[tokio::test]
async fn play_starts_the_episode_it_names() {
    let (mut state, series, _, episodes) =
        series_detail_state(3, 4, 0, true).await;
    let watch = |completed: &[EpisodeID], started: &[EpisodeID]| {
        let mut watch = UserWatchState::new();
        watch
            .completed
            .extend(completed.iter().map(|id| id.to_uuid()));
        for id in started {
            in_progress(&mut watch, *id, 30.0);
        }
        watch
    };
    for case in [
        None,
        Some(watch(&episodes[..2], &[])),
        // Episodes 1 and 2 of each season share episode number 1.
        Some(watch(&[], &[episodes[1], episodes[0]])),
        Some(watch(&[], &[episodes[5]])),
        Some(watch(&episodes[..6], &[episodes[9]])),
        Some(watch(&episodes, &[])),
    ] {
        let all_watched = case
            .as_ref()
            .is_some_and(|watch| watch.completed.len() == episodes.len());
        state.domains.media.state.user_watch_state = case;
        let next =
            selectors::select_next_episode_for_series(&state, series).unwrap();
        let first =
            selectors::select_first_episode_for_series(&state, series).unwrap();
        let resumes = matches!(
            ferrex_presentation::play_intent::start_choice(
                &page::progress(&state, MediaID::Episode(next)),
                &crate::domains::ui::playback_ui::start::resume_policy(&state),
            ),
            ferrex_presentation::play_intent::StartChoice::Resume { .. }
        );
        let page = Page::read(&state);
        let (_, play) = page.bar.at(BarPlace::Primary).unwrap();
        let starts = format!("{:?}", play.press.as_ref().unwrap());
        let from_first = page
            .bar
            .more()
            .into_iter()
            .find(|(_, control)| control.label == "Start series over")
            .map(|(_, control)| format!("{:?}", control.press));
        if resumes {
            assert!(
                play.label.starts_with("Resume S")
                    && play.label.ends_with(" · 0:30"),
                "{}",
                play.label
            );
            assert!(starts.contains("PlaySeriesNextEpisode"), "{starts}");
            assert!(from_first.unwrap().contains(&first.to_uuid().to_string()));
        } else {
            assert!(from_first.is_none());
            assert!(play.label.starts_with("Play S"), "{}", play.label);
            if all_watched {
                assert_eq!(play.label, "Play S1 E1");
                assert!(starts.contains(&first.to_uuid().to_string()));
            }
        }
        // The rail opens on the same episode.
        let rail = page.rail(SectionKind::Episodes).unwrap();
        let shown = rail.selected.and_then(|index| rail.episode(index));
        if let Some(shown) = shown {
            assert_eq!(shown.id, next);
        }
    }
}

/// OK opens an episode, Menu plays it, and reading along the cast or the facts
/// starts and opens nothing.
#[tokio::test]
async fn episodes_open_or_play_and_people_do_neither() {
    let (mut state, series, _, episodes) =
        series_detail_state(1, 3, 4, false).await;
    state.domains.media.state.user_watch_state = Some(UserWatchState::new());
    open_series(&mut state, series);
    let quiet = [""; 0];
    go(&mut state, SpatialDirection::Down);
    go(&mut state, SpatialDirection::Down);
    go(&mut state, SpatialDirection::Right);
    let second = episodes[1].to_uuid().to_string();
    let opened = send(&mut state, TenFootDetailMessage::Activate).await;
    assert!(opened[0].contains("ViewEpisode") && opened[0].contains(&second));
    let played = send(&mut state, TenFootDetailMessage::Menu).await;
    assert!(
        played[0].contains("PlayMediaWithId") && played[0].contains(&second)
    );

    go(&mut state, SpatialDirection::Down);
    let cast = CouchRow::Section {
        kind: SectionKind::Cast,
    };
    assert_eq!(at(&state), (cast, 0));
    assert_eq!(
        send(&mut state, TenFootDetailMessage::Activate).await,
        quiet
    );
    assert_eq!(send(&mut state, TenFootDetailMessage::Menu).await, quiet);
    go(&mut state, SpatialDirection::Down);
    assert_eq!(at(&state), (CouchRow::About, 0));
    assert_eq!(
        send(&mut state, TenFootDetailMessage::Activate).await,
        quiet
    );
}

/// Every episode of a series is read to draw its page, so a press reads the
/// page once, however much it does.
#[tokio::test]
async fn one_press_reads_the_page_once() {
    let (mut state, series, _, _) = series_detail_state(2, 3, 2, false).await;
    state.domains.media.state.user_watch_state = Some(UserWatchState::new());
    open_series(&mut state, series);
    go(&mut state, SpatialDirection::Down);
    let focus = state.domains.ui.state.tenfoot_detail.focus().unwrap();
    let witness = LayoutWitness::capture(&state).unwrap();
    let drawn = Drawn::current(&state);
    use TenFootDetailMessage as M;
    for message in [
        M::LayoutReady { focus, witness },
        M::Press { focus, drawn },
        M::Move(SpatialDirection::Down),
        M::Activate,
        M::Activate,
        M::Move(SpatialDirection::Down),
        M::Menu,
    ] {
        READS.set(0);
        let name = format!("{message:?}");
        drop(update_tenfoot_detail(&mut state, message));
        assert!(
            READS.get() <= 1,
            "{name} read the page {} times",
            READS.get()
        );
    }
}

/// Each rail shows its cards from the one before the focused card to the one
/// after it, and moves no further than that takes.
#[test]
fn a_rail_keeps_the_focused_card_and_its_neighbours() {
    for total in 1..24_usize {
        for visible in 1..8 {
            let mut first = 0;
            for focus in (0..total).chain((0..total).rev()) {
                let next = window_start(first, focus, total, visible);
                let shown = next..(next + visible).min(total);
                assert!(shown.contains(&focus));
                if visible > 2 {
                    assert!(focus == 0 || shown.contains(&(focus - 1)));
                    assert!(focus + 1 == total || shown.contains(&(focus + 1)));
                }
                assert!(next.abs_diff(first) <= 1, "one step at a time");
                assert!(total <= visible || shown.len() == visible);
                first = next;
            }
        }
    }
}

/// Another season is a change of the page, not a new one: its scroll and the
/// way back stay, also after moving between the season's episodes.
#[tokio::test]
async fn selecting_a_season_keeps_the_page_where_it_was() {
    use crate::state::InterfaceMode;
    use ferrex_presentation::navigation::{BackSource, series_selection};

    // Both native presentations, including the synchronous Restore effect.
    for mode in [InterfaceMode::Desktop, InterfaceMode::TenFoot] {
        let (mut state, series_id, seasons, episodes) =
            series_detail_state(2, 3, 0, false).await;
        state.interface_mode = mode;
        open_series(&mut state, series_id);
        let series_frame = state.domains.ui.state.navigation.view().top.id;
        state
            .domains
            .ui
            .state
            .background_shader_state
            .set_vertical_scroll_px(731.0);
        state.domains.ui.state.tenfoot_detail.scroll_y = 731.0;

        select(&mut state, series_id, seasons[1]);
        assert_eq!(
            navigation::primary_scroll(&state).unwrap().1,
            731.0,
            "{mode:?}: season selection"
        );
        for episode_id in [episodes[3], episodes[4], episodes[5]] {
            drop(navigation::open(
                &mut state,
                ViewState::EpisodeDetail { episode_id },
                None,
            ));
            assert_eq!(state.domains.ui.state.navigation.view().depth, 3);
        }
        drop(navigation::back(&mut state, BackSource::System));
        let top = &state.domains.ui.state.navigation.view().top;
        assert_eq!(top.id, series_frame);
        let selection = series_selection(top).unwrap();
        assert_eq!(selection.season.0, seasons[1].to_uuid());
        assert_eq!(selection.episode.unwrap().0, episodes[5].to_uuid());
        assert_eq!(
            navigation::primary_scroll(&state).unwrap().1,
            731.0,
            "{mode:?}: Back from sibling"
        );
    }
}

/// An episode's page has its season's other episodes under it and leads back
/// to that season; its people come after.
#[tokio::test]
async fn an_episode_shows_its_season() {
    let (mut state, series, seasons, episodes) =
        series_detail_state(2, 3, 0, false).await;
    state.domains.media.state.user_watch_state = Some(UserWatchState::new());
    open_series(&mut state, series);
    drop(navigation::open(
        &mut state,
        ViewState::EpisodeDetail {
            episode_id: episodes[4],
        },
        None,
    ));
    let page = Page::read(&state);
    assert_eq!(page.parent.as_deref(), Some("Profile Series • S2 E2"));
    let (_, season) = page.bar.at(BarPlace::Season).unwrap();
    let opens = format!("{:?}", season.press);
    assert!(
        season.label == "Season 2"
            && opens.contains(&seasons[1].to_uuid().to_string()),
        "{} {opens}",
        season.label
    );
    let rail = page.rail(SectionKind::SiblingEpisodes).unwrap();
    assert_eq!(rail.selected, Some(1));
    let Cards::Episodes(cards) = &rail.cards else {
        panic!("an episode's siblings are episodes");
    };
    assert_eq!(
        cards.iter().map(|card| card.id).collect::<Vec<_>>(),
        episodes[3..]
    );
}

/// Another device takes an episode up where Play here would.
#[tokio::test]
async fn play_on_another_device_resumes_too() {
    use ferrex_remote_core::wire::From;
    let (mut state, series, _, episodes) =
        series_detail_state(1, 2, 0, false).await;
    let mut watch = UserWatchState::new();
    in_progress(&mut watch, episodes[1], 600.0);
    state.domains.media.state.user_watch_state = Some(watch);
    open_series(&mut state, series);
    for (episode_id, starts) in [
        (episodes[1], From::At { us: 600_000_000 }),
        (episodes[0], From::Start),
    ] {
        drop(navigation::open(
            &mut state,
            ViewState::EpisodeDetail { episode_id },
            None,
        ));
        let page = Page::read(&state);
        let from =
            page.bar
                .more()
                .into_iter()
                .find_map(|(_, control)| match &control.press {
                    Some(DomainMessage::Remote(
                        crate::remote::Message::PlayOn { from, .. },
                    )) => Some(from.clone()),
                    _ => None,
                });
        assert_eq!(from, Some(starts));
    }
}
