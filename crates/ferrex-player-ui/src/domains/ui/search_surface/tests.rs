use super::*;
use crate::infra::services::api::ApiService;
use ferrex_core::api::types::library::SeriesBundleResponse;
use ferrex_core::player_prelude::*;
use ferrex_model::{
    details::ExternalIds, image::MediaImages, titles::SeriesTitle,
    urls::SeriesURL,
};
use ferrex_player_api::testing::TestApiService;
use ferrex_player_search::types::{SearchMediaTab, SearchResponse};
use std::sync::Arc;
use uuid::Uuid;

fn detached_scroll(
    state: &mut State,
    identity: viewport::Identity,
    message: crate::domains::search::SearchMessage,
) {
    let DomainMessage::Ui(
        crate::domains::ui::messages::UiMessage::SearchSession(message),
    ) = identity.bind(DomainMessage::Search(message))
    else {
        panic!("detached scroll must carry its native viewport identity")
    };
    drop(super::super::search_sessions::update(state, message));
}

#[tokio::test]
async fn detached_prefetch_preserves_its_view_and_retires_old_scroll_callbacks()
{
    use crate::domains::search::SearchMessage;
    let (mut state, _, _) = fixture().await;
    state.domains.search.state.next_cursor = Some("next".into());
    drop(pop_out(&mut state));
    let before = viewport::identity(&state).unwrap();
    let generation = state.domains.search.state.generation;
    detached_scroll(
        &mut state,
        before,
        SearchMessage::ResultsViewport {
            generation,
            cursor: Some("next".into()),
            offset: 498.0,
            near_end: true,
        },
    );
    let after = viewport::identity(&state).unwrap();
    assert_ne!(before, after);
    assert!(state.domains.search.state.is_searching);
    assert_eq!(viewport::position(&state, after).0, 498.0);
    assert_eq!(state.domains.search.state.window_scroll_offset, 317.0);
    detached_scroll(&mut state, before, SearchMessage::ResultsScrolled(999.0));
    assert_eq!(viewport::position(&state, after).0, 498.0);
}

#[tokio::test]
async fn detached_viewport_reflow_and_card_scroll_preserve_the_parent_cursor() {
    use crate::domains::search::SearchMessage;
    let (mut s, _, _) = fixture().await;
    s.domains.ui.state.view = super::super::types::ViewState::Search(
        super::super::search_sessions::Route::Results(
            s.domains.ui.state.search_sessions.active,
        ),
    );
    let card = format!(
        "search-reading:{}",
        s.domains.search.state.results[0].group_id
    );
    s.domains
        .search
        .state
        .card_scroll_offsets
        .insert(card.clone(), 43.0);
    let session = s.domains.ui.state.search_sessions.active;
    let generation = s.domains.search.state.generation;
    let query = s.domains.search.state.query.clone();
    let selected = s.domains.search.state.selected_index;
    let input_generation = s.focus.input_generation();
    drop(pop_out(&mut s));
    let detached = viewport::identity(&s).unwrap();
    assert_ne!(
        viewport::results_id(&s, false),
        viewport::results_id(&s, true)
    );
    assert_eq!(viewport::position(&s, detached).0, 317.0);
    assert_eq!(viewport::position(&s, detached).1[&card], 43.0);

    // Independent measured reflow/scroll callbacks must not become a second
    // writer of the parent's absolute position or its nested reading cursor.
    detached_scroll(&mut s, detached, SearchMessage::ResultsScrolled(498.0));
    detached_scroll(
        &mut s,
        detached,
        SearchMessage::CardScrolled(card.clone(), 91.0),
    );
    assert_eq!(s.domains.search.state.window_scroll_offset, 317.0);
    assert_eq!(s.domains.search.state.card_scroll_offsets[&card], 43.0);
    drop(crate::domains::search::update::update(
        &mut s,
        SearchMessage::ResultsScrolled(341.0),
    ));
    assert_eq!(viewport::position(&s, detached).0, 498.0);
    drop(pop_out(&mut s));
    assert_eq!(viewport::identity(&s), Some(detached));
    assert_eq!(viewport::position(&s, detached).0, 498.0);

    // A suspended Detail/Save caller retains the detached tree's own cursor;
    // generic parent scroll restoration addresses a different native widget.
    s.domains.search.state.presentation = SearchPresentation::Hidden;
    assert_eq!(
        viewport::position(&s, viewport::identity(&s).unwrap()).0,
        498.0
    );
    detached_scroll(&mut s, detached, SearchMessage::ResultsScrolled(999.0));
    assert_eq!(viewport::position(&s, detached).0, 498.0);
    s.domains.search.state.presentation = SearchPresentation::DetachedWindow;
    drop(close(&mut s));
    assert_eq!(
        s.domains.search.state.presentation,
        SearchPresentation::Page
    );
    assert_eq!(s.domains.search.state.window_scroll_offset, 341.0);
    assert_eq!(s.domains.search.state.card_scroll_offsets[&card], 43.0);
    assert_eq!(s.domains.search.state.tab_scroll_offsets, [19.0, 317.0]);
    assert_eq!(s.domains.search.state.query, query);
    assert_eq!(s.domains.search.state.media_tab, SearchMediaTab::Series);
    assert_eq!(s.domains.search.state.selected_index, selected);
    assert_eq!(s.domains.search.state.generation, generation);
    assert_eq!(s.domains.ui.state.search_sessions.active, session);
    assert_eq!(s.focus.input_generation(), input_generation);
    assert!(
        s.domains
            .ui
            .state
            .search_sessions
            .detached_viewport
            .is_none()
    );
}

#[tokio::test]
async fn detached_viewport_rejects_retired_windows_queries_tabs_and_sessions() {
    use crate::domains::search::SearchMessage;
    let (mut s, _, _) = fixture().await;
    s.domains.ui.state.view = super::super::types::ViewState::Search(
        super::super::search_sessions::Route::Results(
            s.domains.ui.state.search_sessions.active,
        ),
    );
    drop(pop_out(&mut s));
    let retired = viewport::identity(&s).unwrap();
    drop(close(&mut s));
    drop(pop_out(&mut s));
    let current = viewport::identity(&s).unwrap();
    let current_window = s.search_window_id;
    let previous_session = s.domains.ui.state.search_sessions.active;
    assert_ne!(retired, current);
    detached_scroll(&mut s, retired, SearchMessage::ResultsScrolled(999.0));
    assert_eq!(viewport::position(&s, current).0, 317.0);
    detached_scroll(&mut s, current, SearchMessage::ResultsScrolled(498.0));
    drop(crate::domains::search::update::update(
        &mut s,
        SearchMessage::UpdateQuery("new intention".into()),
    ));
    let new_query = viewport::identity(&s).unwrap();
    assert_eq!(s.search_window_id, current_window);
    assert_ne!(s.domains.ui.state.search_sessions.active, previous_session);
    assert_eq!(
        s.domains.search.state.presentation,
        SearchPresentation::DetachedWindow
    );
    assert_ne!(new_query, current);
    detached_scroll(&mut s, current, SearchMessage::ResultsScrolled(999.0));
    assert_eq!(
        viewport::position(&s, new_query).0,
        s.domains.search.state.window_scroll_offset
    );
    detached_scroll(&mut s, new_query, SearchMessage::ResultsScrolled(173.0));
    assert_eq!(viewport::position(&s, new_query).0, 173.0);
    drop(crate::domains::search::update::update(
        &mut s,
        SearchMessage::SetMediaTab(SearchMediaTab::Movies),
    ));
    let new_tab = viewport::identity(&s).unwrap();
    detached_scroll(&mut s, new_query, SearchMessage::ResultsScrolled(999.0));
    assert_eq!(
        viewport::position(&s, new_tab).0,
        s.domains.search.state.window_scroll_offset
    );
    detached_scroll(&mut s, new_tab, SearchMessage::ResultsScrolled(88.0));
    drop(crate::domains::search::update::update(
        &mut s,
        SearchMessage::SetMediaTab(SearchMediaTab::Series),
    ));
    let previous_session = viewport::identity(&s).unwrap();
    assert_eq!(viewport::position(&s, previous_session).0, 173.0);
    // Returning to the same tab must not revive its previous callbacks.
    detached_scroll(&mut s, new_query, SearchMessage::ResultsScrolled(999.0));
    assert_eq!(viewport::position(&s, previous_session).0, 173.0);
    s.domains.ui.state.search_sessions.active = Uuid::new_v4();
    let new_session = viewport::identity(&s).unwrap();
    detached_scroll(
        &mut s,
        previous_session,
        SearchMessage::ResultsScrolled(999.0),
    );
    assert_eq!(
        viewport::position(&s, new_session).0,
        s.domains.search.state.window_scroll_offset
    );
    assert_eq!(s.domains.search.state.query, "new intention");
}

async fn state() -> State {
    use ferrex_player_auth::types::{AuthenticationFlow, AuthenticationMode};
    let mut s = State::new("http://127.0.0.1:9".into());
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let user = api.fetch_current_user().await.unwrap();
    let id = user.id;
    s.api_service = api;
    s.is_authenticated = true;
    s.domains.auth.state.is_authenticated = true;
    s.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user,
        mode: AuthenticationMode::Online,
    };
    s.domains.auth.state.user_permissions =
        Some(ferrex_core::domain::users::rbac::UserPermissions {
            user_id: id,
            ..Default::default()
        });
    let now = chrono::Utc::now();
    s.content_access =
        Some(ferrex_player_api::testing::stubs::api::access_receipt(
            ferrex_core::domain::content_access::ContentAccessSnapshot {
                account_id: id,
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            },
        ));
    crate::connection::testing::bind(&mut s);
    s
}
fn stub_series_details(id: u64, name: &str) -> EnhancedSeriesDetails {
    EnhancedSeriesDetails {
        episode_run_time: Vec::new(),
        original_language: None,
        metadata_coverage: Vec::new(),
        id,
        name: name.to_string(),
        original_name: None,
        overview: None,
        first_air_date: None,
        last_air_date: None,
        number_of_seasons: None,
        number_of_episodes: None,
        available_seasons: None,
        available_episodes: None,
        vote_average: None,
        vote_count: None,
        popularity: None,
        content_rating: None,
        content_ratings: Vec::new(),
        release_dates: Vec::new(),
        genres: Vec::new(),
        networks: Vec::new(),
        origin_countries: Vec::new(),
        spoken_languages: Vec::new(),
        production_companies: Vec::new(),
        production_countries: Vec::new(),
        homepage: None,
        status: None,
        tagline: None,
        in_production: None,
        poster_path: None,
        backdrop_path: None,
        logo_path: None,
        primary_poster_iid: None,
        primary_backdrop_iid: None,
        images: MediaImages::default(),
        cast: Vec::new(),
        crew: Vec::new(),
        videos: Vec::new(),
        keywords: Vec::new(),
        external_ids: ExternalIds::default(),
        alternative_titles: Vec::new(),
        translations: Vec::new(),
        episode_groups: Vec::new(),
        recommendations: Vec::new(),
        similar: Vec::new(),
    }
}

pub(crate) fn nested_bundle_fixture(
    library_id: LibraryId,
) -> SeriesBundleResponse {
    use ferrex_core::player_prelude::*;
    use ferrex_model::{
        numbers::{EpisodeNumber, SeasonNumber},
        urls::{EpisodeURL, SeasonURL},
    };
    use std::path::PathBuf;
    fn stub_season_details(id: u64, season_number: u16) -> SeasonDetails {
        SeasonDetails {
            id,
            season_number,
            name: format!("Season {}", season_number),
            overview: None,
            air_date: None,
            episode_count: 1,
            poster_path: None,
            primary_poster_iid: None,
            runtime: None,
            external_ids: ExternalIds::default(),
            images: MediaImages::default(),
            videos: Vec::new(),
            keywords: Vec::new(),
            translations: Vec::new(),
        }
    }

    fn stub_episode_details(
        id: u64,
        season_number: u16,
        episode_number: u16,
    ) -> EpisodeDetails {
        EpisodeDetails {
            cast: Vec::new(),
            metadata_coverage: Vec::new(),
            id,
            episode_number,
            season_number,
            name: format!("S{:02}E{:02}", season_number, episode_number),
            overview: None,
            air_date: None,
            runtime: None,
            still_path: None,
            primary_still_iid: None,
            vote_average: None,
            vote_count: None,
            production_code: None,
            external_ids: ExternalIds::default(),
            images: MediaImages::default(),
            videos: Vec::new(),
            keywords: Vec::new(),
            translations: Vec::new(),
            guest_stars: Vec::new(),
            crew: Vec::new(),
            content_ratings: Vec::new(),
        }
    }

    let series_uuid = Uuid::now_v7();
    let series_id = SeriesID(series_uuid);
    let season_uuid = Uuid::now_v7();
    let season_id = ferrex_core::player_prelude::SeasonID(season_uuid);
    let episode_uuid = Uuid::now_v7();
    let episode_id = ferrex_core::player_prelude::EpisodeID(episode_uuid);

    let series = Series {
        id: series_id,
        library_id,
        tmdb_id: 1,
        title: SeriesTitle::new("Test Series".to_string())
            .expect("valid series title"),
        details: stub_series_details(1, "Test Series"),
        endpoint: SeriesURL::from_string(format!("/series/{}", series_uuid)),
        discovered_at: ferrex_model::chrono::Utc::now(),
        created_at: ferrex_model::chrono::Utc::now(),
        theme_color: None,
    };

    let season = SeasonReference {
        id: season_id,
        library_id,
        season_number: SeasonNumber::new(1),
        series_id,
        tmdb_series_id: 1,
        details: stub_season_details(10, 1),
        endpoint: SeasonURL::from_string(format!("/media/{}", season_uuid)),
        discovered_at: ferrex_model::chrono::Utc::now(),
        created_at: ferrex_model::chrono::Utc::now(),
        theme_color: None,
    };

    let file = MediaFile {
        id: Uuid::now_v7(),
        media_id: MediaID::Episode(episode_id),
        path: PathBuf::from("/tmp/test.mkv"),
        filename: "test.mkv".to_string(),
        size: 123,
        discovered_at: ferrex_model::chrono::Utc::now(),
        created_at: ferrex_model::chrono::Utc::now(),
        media_file_metadata: None,
        library_id,
    };

    let episode = EpisodeReference {
        id: episode_id,
        library_id,
        episode_number: EpisodeNumber::new(1),
        season_number: SeasonNumber::new(1),
        season_id,
        series_id,
        tmdb_series_id: 1,
        details: stub_episode_details(100, 1, 1),
        endpoint: EpisodeURL::from_string("/stream/file".to_string()),
        file,
        discovered_at: ferrex_model::chrono::Utc::now(),
        created_at: ferrex_model::chrono::Utc::now(),
    };

    SeriesBundleResponse {
        library_id,
        series_id,
        series,
        seasons: vec![season],
        episodes: vec![episode],
    }
}

async fn fixture() -> (State, SeriesBundleResponse, Media) {
    let mut s = state().await;
    let libraries = s.api_service.fetch_libraries().await.unwrap();
    let library = libraries[0].id;
    ferrex_player_api::testing::stubs::api::edit_receipt(
        s.content_access.as_mut().unwrap(),
        |a| a.permitted_library_ids = vec![library],
    );
    *s.media_repo.write() = Some(
        ferrex_player_repository::media_repo::MediaRepo::new(
            rkyv::to_bytes::<rkyv::rancor::Error>(&libraries).unwrap(),
        )
        .unwrap(),
    );
    let bundle = nested_bundle_fixture(library);
    let media = Media::Series(Box::new(bundle.series.clone()));
    let search = &mut s.domains.search.state;
    search.presentation = SearchPresentation::Overlay;
    search.query = "original typed query".into();
    search.media_tab = SearchMediaTab::Series;
    search.window_scroll_offset = 317.0;
    search.tab_scroll_offsets = [19.0, 317.0];
    search.results = vec![SearchResponse {
        media_ref: Some(media.clone()),
        title: "Display only".into(),
        subtitle: None,
        year: None,
        poster_url: None,
        match_label: "Exact".into(),
        search_match: None,
        group_id: "series-result".into(),
        is_episode_match: false,
        discovery_facts: vec![],
        discovery_interpretation: None,
        discovery_selection_rationale: None,
        match_field: ferrex_core::query::types::SearchField::Title,
        library_id: Some(library),
    }];
    (s, bundle, media)
}
fn checked(
    media: &Media,
    bytes: rkyv::util::AlignedVec,
) -> Result<crate::domains::library::series::SeriesBundle, String> {
    let (library, series) = series_parent(media).unwrap();
    crate::domains::library::series::SeriesBundle::check(library, series, bytes)
}
fn finish(
    s: &mut State,
    media: Media,
    result: Result<rkyv::util::AlignedVec, String>,
) {
    let request = s
        .domains
        .ui
        .state
        .search_sessions
        .detail_request
        .as_ref()
        .unwrap()
        .id;
    let session = s.domains.ui.state.search_sessions.active;
    let generation = s.domains.search.state.generation;
    let result = result.and_then(|bytes| checked(&media, bytes));
    drop(detail_loaded(
        s, request, session, generation, media, result,
    ));
}

#[tokio::test]
async fn cold_search_detail_installs_canonical_hierarchy_and_retains_typed_origin()
 {
    let (mut s, bundle, media) = fixture().await;
    drop(inspect_result(&mut s, media.clone()));
    let request = s
        .domains
        .ui
        .state
        .search_sessions
        .detail_request
        .as_ref()
        .unwrap()
        .id;
    drop(inspect_result(&mut s, media.clone()));
    assert_eq!(
        s.domains
            .ui
            .state
            .search_sessions
            .detail_request
            .as_ref()
            .unwrap()
            .id,
        request,
        "same result must not duplicate its in-flight load"
    );
    assert!(s.domains.ui.state.navigation.depth() == 1);
    finish(
        &mut s,
        media.clone(),
        Ok(rkyv::to_bytes::<rkyv::rancor::Error>(&bundle).unwrap()),
    );
    let access = &s.domains.library.state.repo_accessor;
    assert!(
        access
            .is_series_backed_by_bundle(&bundle.series_id)
            .unwrap()
    );
    assert_eq!(
        access.get_series_seasons(&bundle.series_id).unwrap()[0].id,
        bundle.seasons[0].id
    );
    assert_eq!(
        access.get_season_episodes(&bundle.seasons[0].id).unwrap()[0].id,
        bundle.episodes[0].id
    );
    // The overlay became the search frame the result's detail returns to.
    assert_eq!(
        s.domains.ui.state.navigation.view().top.surface,
        ferrex_presentation::navigation::Surface::Search
    );
    assert_eq!(s.domains.search.state.query, "original typed query");
    assert_eq!(s.domains.search.state.media_tab, SearchMediaTab::Series);
    assert_eq!(s.domains.search.state.tab_scroll_offsets, [19.0, 317.0]);
    assert_eq!(s.domains.search.state.window_scroll_offset, 317.0);
    assert_eq!(s.domains.search.state.selected_index, Some(0));
    assert_eq!(
        s.domains.search.state.presentation,
        SearchPresentation::Hidden
    );
}

/// Whoever comes back to the search would be told once more that the title did
/// not open, although it did.
#[tokio::test]
async fn a_title_that_opens_ends_what_was_said_about_a_title() {
    let attempts: [(fn(MediaID) -> Attempt, bool); 4] = [
        (Attempt::Open, false),
        (Attempt::Save, false),
        (|_| Attempt::Page, true),
        (|_| Attempt::Search, true),
    ];
    for (attempt, stays) in attempts {
        let (mut s, bundle, media) = fixture().await;
        let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&bundle).unwrap();
        let repo = &s.domains.library.state.repo_accessor;
        repo.install_series_bundle(bundle.library_id, bundle.series_id, bytes)
            .unwrap();
        let attempt = attempt(media.media_id());
        s.domains.search.state.fail(attempt, "No answer.");
        drop(inspect_result(&mut s, media));
        let search = &s.domains.search.state;
        assert_eq!(search.presentation, SearchPresentation::Hidden);
        assert_eq!(search.error.is_some(), stays, "{attempt:?}");
    }
}

#[tokio::test]
async fn failed_search_detail_load_is_retryable_without_changing_episode_identity()
 {
    let (mut s, bundle, _) = fixture().await;
    let media = Media::Episode(Box::new(bundle.episodes[0].clone()));
    s.domains.search.state.results[0].media_ref = Some(media.clone());
    drop(inspect_result(&mut s, media.clone()));
    let request = s
        .domains
        .ui
        .state
        .search_sessions
        .detail_request
        .as_ref()
        .unwrap()
        .id;
    finish(&mut s, media.clone(), Err("transport failed".into()));
    assert!(s.domains.ui.state.search_sessions.detail_request.is_none());
    assert!(s.domains.ui.state.navigation.depth() == 1);
    assert!(s.domains.search.state.presentation.is_open());
    assert!(
        s.domains
            .search
            .state
            .error
            .as_deref()
            .unwrap()
            .contains("Try Details again")
    );
    drop(inspect_result(&mut s, media.clone()));
    assert_ne!(
        s.domains
            .ui
            .state
            .search_sessions
            .detail_request
            .as_ref()
            .unwrap()
            .id,
        request
    );
    assert!(s.domains.search.state.error.is_none());
    finish(
        &mut s,
        media.clone(),
        Ok(rkyv::to_bytes::<rkyv::rancor::Error>(&bundle).unwrap()),
    );
    assert_eq!(
        s.domains.ui.state.navigation.view().top.surface,
        ferrex_presentation::navigation::Surface::Search,
        "episode match must still navigate to the episode after its parent bundle loads"
    );
}

#[tokio::test]
async fn a_title_that_did_not_open_can_be_opened_again_from_its_message() {
    use crate::{
        domains::{
            search::SearchMessage,
            ui::{
                search_sessions::Workspace, views::components::search_workspace,
            },
        },
        testing::stage::Stage,
    };
    let (mut s, _, media) = fixture().await;
    s.domains.search.state.next_cursor = Some("more".into());
    drop(inspect_result(&mut s, media.clone()));
    finish(&mut s, media.clone(), Err("transport failed".into()));
    let mut stage = Stage::new(900.0, 700.0);
    // A draft that is ready did not stop because of it either.
    for workspace in [Workspace::Search, Workspace::Builder] {
        s.domains.ui.state.search_sessions.workspace = workspace;
        s.is_authenticated = true;
        let view = || {
            crate::domains::ui::feedback_ui::alerts::compose(
                &s,
                crate::domains::ui::windows::WindowKind::Search,
                search_workspace::view(&s, false),
            )
        };
        let title = "The title did not open";
        assert!(stage.find(view(), title).is_some(), "{workspace:?}");
        let again = iced::widget::Id::new("search-retry-action");
        let again = stage.find(view(), again).unwrap().center();
        stage.point(view(), again.x, again.y);
        stage.press(view());
        let said = stage.release(view());
        let [DomainMessage::Search(SearchMessage::SelectResult(opens))] =
            &said[..]
        else {
            panic!("{workspace:?}: {said:?}");
        };
        assert_eq!(opens, &media);
    }
}

#[tokio::test]
async fn stale_search_detail_callbacks_cannot_install_or_navigate() {
    for replacement in ["route", "account", "session", "query", "closed"] {
        let (mut s, bundle, media) = fixture().await;
        drop(inspect_result(&mut s, media.clone()));
        let request = s
            .domains
            .ui
            .state
            .search_sessions
            .detail_request
            .as_ref()
            .unwrap()
            .id;
        let session = s.domains.ui.state.search_sessions.active;
        let generation = s.domains.search.state.generation;
        match replacement {
            "route" => s.focus.synchronize_input_scene("another route".into()),
            "account" => ferrex_player_api::testing::stubs::api::edit_receipt(
                s.content_access.as_mut().unwrap(),
                |a| a.policy_revision += 1,
            ),
            "session" => {
                s.domains.ui.state.search_sessions.active = Uuid::new_v4()
            }
            "query" => s.domains.search.state.generation += 1,
            "closed" => {
                s.domains.search.state.presentation = SearchPresentation::Hidden
            }
            _ => unreachable!(),
        }
        crate::connection::testing::bind(&mut s);
        if matches!(replacement, "route" | "account" | "closed") {
            reconcile_detail_request(&mut s);
            assert!(
                s.domains.ui.state.search_sessions.detail_request.is_none(),
                "revoked loading status must clear even if ContentScoped drops the callback"
            );
        }
        let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&bundle).unwrap();
        let answer = checked(&media, bytes);
        drop(detail_loaded(
            &mut s, request, session, generation, media, answer,
        ));
        assert!(
            !s.domains
                .library
                .state
                .repo_accessor
                .is_series_backed_by_bundle(&bundle.series_id)
                .unwrap(),
            "stale {replacement} callback installed canonical data"
        );
        assert!(
            s.domains.ui.state.navigation.depth() == 1,
            "stale {replacement} callback navigated"
        );
    }
}
