use super::*;
use crate::domains::ui::{
    home_rows::{
        actions::{self, Action},
        runtime,
    },
    shell_ui::Scope,
    types::ViewState,
    views::library_surface::{self, SurfaceGeometry},
};
use ferrex_core::api::types::discovery::{
    DiscoveryMediaType, DiscoveryPlaybackAction, DiscoveryPlaybackHint,
};
use ferrex_core::{
    api::types::{ApiResponse, collections::CollectionId, home::*},
    domain::content_access::ContentAccessSnapshot,
    player_prelude::{AuthToken, LibraryId, MovieID, Priority},
};
use ferrex_player_api::{
    ApiClient, adapters::ApiClientAdapter, services::api::ApiService,
    testing::TestApiService,
};
use ferrex_player_auth::types::{AuthenticationFlow, AuthenticationMode};
use futures::StreamExt;
use std::{
    io::{Read as _, Write},
    sync::Arc,
    time::Duration,
};

/// Test-only isolated current-cache update after real initial API admission.
/// Keeps the opaque session/authority fence and visit; never admits a new one.
pub(crate) fn mutate_projection(
    state: &mut State,
    change: impl FnOnce(&mut HomeResponse),
) {
    assert!(
        snapshot(state).is_some(),
        "real owner admission is required first"
    );
    let snapshot = state
        .domains
        .ui
        .state
        .home_rows
        .layout
        .snapshot
        .as_mut()
        .unwrap();
    let response = snapshot.response.as_mut().unwrap();
    change(&mut response.wire);
    let grant = snapshot.authority.snapshot.as_ref().unwrap();
    assert_eq!(response.wire.server_id, grant.server_id);
    assert_eq!(
        response.wire.authority.policy_revision,
        grant.policy_revision
    );
    assert_eq!(
        response.wire.authority.corpus_revision,
        grant.corpus_revision
    );
    snapshot.key.layout_revision = response.wire.layout_revision;
    snapshot.key.catalog_revision = response.wire.catalog_revision.clone();
}

pub(crate) async fn fixture() -> State {
    let (state, server) = Box::pin(fixture_transport(|_| {}, vec![])).await;
    server.join().unwrap();
    *state
}

pub(crate) type ResponseRoute = Box<dyn FnOnce(Vec<u8>) -> Vec<u8> + Send>;

fn bounded_request(
    listener: &std::net::TcpListener,
) -> (std::net::TcpStream, Vec<u8>) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5))
            }
            other => panic!("Selected request did not arrive: {other:?}"),
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut request = vec![];
    let mut bytes = [0; 4096];
    loop {
        if let Some(end) = request.windows(4).position(|b| b == b"\r\n\r\n") {
            let headers = std::str::from_utf8(&request[..end]).unwrap();
            let length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            assert!(length <= 65536, "bounded selected request body");
            if request.len() >= end + 4 + length {
                return (stream, request);
            }
        }
        let count = stream.read(&mut bytes).unwrap();
        assert!(count > 0);
        request.extend_from_slice(&bytes[..count]);
        assert!(request.len() <= 70000);
    }
}
fn respond(stream: &mut std::net::TcpStream, body: &[u8]) {
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
    stream.write_all(body).unwrap();
}

/// The same production adapter and initial Home admission, with optional
/// selected read endpoints. No replacement service or fabricated opaque fence.
pub(crate) async fn fixture_transport(
    configure: impl FnOnce(&mut HomeResponse),
    routes: Vec<ResponseRoute>,
) -> (Box<State>, std::thread::JoinHandle<()>) {
    let identity = TestApiService::new("http://127.0.0.1:9");
    let user = identity.fetch_current_user().await.unwrap();
    let permissions = identity.fetch_my_permissions().await.unwrap();
    assert_eq!(permissions.user_id, user.id);
    let now = chrono::Utc::now();
    let grant = ContentAccessSnapshot {
        account_id: user.id,
        server_id: Uuid::new_v4(),
        policy_revision: 3,
        corpus_revision: 4,
        permitted_library_ids: vec![LibraryId(Uuid::from_u128(5))],
        verified_at: now,
        expires_at: now + chrono::Duration::hours(1),
    };
    let movie = MediaID::Movie(MovieID(Uuid::from_u128(7)));
    let poster = Uuid::from_u128(8);
    let backdrop = Uuid::from_u128(9);
    let mut item =
        DiscoveryItem::new(movie, "Disclosed without catalogue hydration");
    item.poster_iid = Some(poster);
    item.backdrop_iid = Some(backdrop);
    let collection = CollectionId(Uuid::from_u128(6));
    let mut series_item = DiscoveryItem::new(
        MediaID::Series(ferrex_core::player_prelude::SeriesID(
            Uuid::from_u128(20),
        )),
        "Exact Continue target",
    );
    series_item.playback = Some(DiscoveryPlaybackAction {
        target_media_id: Uuid::from_u128(21),
        target_media_type: DiscoveryMediaType::Episode,
        hint: DiscoveryPlaybackHint::Play,
    });
    let row = HomeRow {
        row_key: "ordered_occurrences".into(),
        kind: HomeRowKind::Collection,
        title: "Enrolled collection".into(),
        reason: None,
        collection_id: Some(collection),
        definition_revision: Some("12".into()),
        position: 0,
        pinned: true,
        hidden: false,
        state: HomeRowState::Ready,
        items: vec![item.clone(), item, series_item],
        evaluated_at: Some(now),
        can_copy: false,
        unavailable_reason: None,
        source: None,
    };
    let mut hidden = row.clone();
    hidden.row_key = "hidden_preference".into();
    hidden.position = 1;
    hidden.hidden = true;
    hidden.state = HomeRowState::Hidden;
    hidden.items.clear();
    let mut unavailable = row.clone();
    unavailable.row_key = "unavailable_row".into();
    unavailable.position = 2;
    unavailable.state = HomeRowState::Unavailable;
    unavailable.items.clear();
    let mut wire = HomeResponse {
        schema_version: 1,
        server_id: grant.server_id,
        authority: HomeAuthority {
            policy_revision: 3,
            corpus_revision: 4,
        },
        catalog_status: HomeCatalogStatus::Ready,
        catalog_revision: "accepted-catalog".into(),
        layout_revision: 7,
        taste: HomeTaste {
            supported: false,
            enabled: false,
        },
        rows: vec![row, hidden, unavailable],
        suggestions: None,
        row_sources: None,
        channels_config_v1: None,
    };
    configure(&mut wire);
    let capability =
        serde_json::to_vec(&serde_json::json!({"status":"success","data":{
            "schema_version":1,"server_id":grant.server_id,"home":{"version":1}
        }}))
        .unwrap();
    let body = serde_json::to_vec(&ApiResponse::success(wire)).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let (mut cap_stream, cap_request) = bounded_request(&listener);
        assert!(
            cap_request
                .starts_with(b"GET /api/v1/native-capabilities HTTP/1.1\r\n")
        );
        respond(&mut cap_stream, &capability);
        drop(cap_stream);
        let (mut stream, request) = bounded_request(&listener);
        assert!(request.starts_with(
            b"GET /api/v1/home?include_hidden=true&limit=20 HTTP/1.1\r\n"
        ));
        respond(&mut stream, &body);
        drop(stream);
        for route in routes {
            let (mut stream, request) = bounded_request(&listener);
            respond(&mut stream, &route(request));
        }
    });
    let client = Arc::new(ApiClient::new(url.clone()));
    client
        .set_token(Some(AuthToken {
            access_token: "fixture-home-only".into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: Some(user.id),
            scope: Default::default(),
        }))
        .await;
    let mut state = Box::new(State::new(url));
    // Match an initialized empty canonical store, without seeding any title.
    *state.media_repo.write() =
        Some(crate::infra::repository::media_repo::MediaRepo::new_empty());
    // Match startup: poster conversion resolves the registered image service.
    crate::infra::service_registry::init_registry(state.image_service.clone());
    state.api_service = Arc::new(ApiClientAdapter::new(client.clone()));
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.user_permissions = Some(permissions);
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user,
        mode: AuthenticationMode::Online,
    };
    state.content_access = Some(grant);
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.ui.state.view = ViewState::Library;
    state.domains.ui.state.scope = Scope::Home;
    let task = reconcile(&mut state);
    if let Some(mut stream) = iced_runtime::task::into_stream(task) {
        while let Some(iced_runtime::Action::Output(DomainMessage::Ui(
            crate::domains::ui::messages::UiMessage::Library(
                crate::domains::ui::library_ui::LibraryUiMessage::HomeRows(
                    message,
                ),
            ),
        ))) = stream.next().await
        {
            drop(runtime::update(&mut state, message));
        }
    }
    (state, server)
}

#[tokio::test]
async fn completion_home_http_projection_preserves_occurrences_supplied_art_and_rejects_stale_visit_or_authority()
 {
    let mut state = fixture().await;
    let movie = MediaID::Movie(MovieID(Uuid::from_u128(7)));
    let poster = Uuid::from_u128(8);
    let backdrop = Uuid::from_u128(9);
    let snapshot = snapshot(&state).unwrap();
    assert_eq!(snapshot.wire().rows.len(), 3);
    assert!(snapshot.wire().rows[1].hidden && snapshot.wire().rows[0].pinned);
    assert_eq!(
        visible_rows(&state)
            .map(|row| row.row_key.as_str())
            .collect::<Vec<_>>(),
        ["ordered_occurrences", "unavailable_row"]
    );
    let occurrences = snapshot
        .occurrences(&snapshot.wire().rows[0])
        .collect::<Vec<_>>();
    let key = occurrences[0].0.clone();
    let item = occurrences[0].1;
    assert_ne!(
        key, occurrences[1].0,
        "KeepAll duplicate media keeps separate actual occurrence identity"
    );
    assert!(state.domains.ui.state.repo_accessor.get(&movie).is_err());
    let series_key = occurrences[2].0.clone();
    let authority = authority(&state, &key).unwrap();
    let geometry = SurfaceGeometry {
        columns: 1,
        row_height: 540.0,
        card_width: 600.0,
        card_height: 520.0,
        gap: 20.0,
    };
    drop(library_surface::view::wide_discovery_card(
        &state,
        &authority,
        &key.presentation_id(),
        item,
        geometry,
        Priority::Visible,
        iced::widget::text("Details").into(),
    ));
    let mut requests = vec![];
    while let Some(request) = state.image_service.get_next_request() {
        requests.push(request.iid);
    }
    assert!(
        requests.contains(&poster) && requests.contains(&backdrop),
        "actual authorized Home Wide caller requests both supplied IIDs without a catalogue reference"
    );
    assert!(state.domains.ui.state.repo_accessor.get(&movie).is_err());
    let visit = visit(&state);
    let play = actions::layout_message(
        &state,
        visit,
        series_key.clone(),
        poster_key(visit, &series_key),
        Action::Play,
    )
    .unwrap();
    // Isolate the exact intent fence: keep wire revisions/visit/generation and
    // media occurrence unchanged while current progress discloses another target.
    mutate_projection(&mut state, |wire| {
        wire.rows[0].items[2]
            .playback
            .as_mut()
            .unwrap()
            .target_media_id = Uuid::from_u128(22)
    });
    assert_eq!(
        occurrence(&state, &series_key).unwrap().media_id,
        series_key.media_id
    );
    let crate::domains::ui::messages::UiMessage::Library(
        crate::domains::ui::library_ui::LibraryUiMessage::HomeAction(play),
    ) = play
    else {
        panic!()
    };
    drop(actions::update(&mut state, play));
    assert!(
        !state.domains.ui.state.home_rows.actions.has_pending_read(),
        "a same-key changed playback target must refuse the captured click rather than retarget it"
    );
    let visual = poster_key(visit, &key);
    let message = actions::layout_message(
        &state,
        visit,
        key.clone(),
        visual,
        Action::Details,
    )
    .unwrap();
    revoke(&mut state);
    let crate::domains::ui::messages::UiMessage::Library(
        crate::domains::ui::library_ui::LibraryUiMessage::HomeAction(message),
    ) = message
    else {
        panic!()
    };
    drop(actions::update(&mut state, message));
    assert!(
        !state.domains.ui.state.home_rows.actions.has_pending_read(),
        "a rendered old-visit action cannot enter a later Home visit"
    );
    state.is_authenticated = false;
    let mut rejected = DiscoveryItem::new(movie, "Retired authority");
    rejected.poster_iid = Some(Uuid::from_u128(10));
    rejected.backdrop_iid = Some(Uuid::from_u128(11));
    drop(library_surface::view::wide_discovery_card(
        &state,
        &authority,
        "retired",
        &rejected,
        geometry,
        Priority::Visible,
        iced::widget::text("Details").into(),
    ));
    assert!(
        state.image_service.get_next_request().is_none(),
        "retired authority cannot request art or advertise actions"
    );
}

fn reference_route(
    expected: MediaID,
    media: ferrex_core::player_prelude::Media,
) -> ResponseRoute {
    Box::new(move |request| {
        use ferrex_core::api::types::media_references::*;
        assert!(request.starts_with(
            b"POST /api/v1/media/references:resolve HTTP/1.1\r\n"
        ));
        let start =
            request.windows(4).position(|b| b == b"\r\n\r\n").unwrap() + 4;
        let wire: ResolveMediaReferencesRequest =
            serde_json::from_slice(&request[start..]).unwrap();
        assert_eq!(
            wire.media_ids,
            [expected],
            "hydrate exactly the selected disclosed typed reference"
        );
        assert_ne!(wire.request_id, Uuid::nil());
        let library = LibraryId(Uuid::from_u128(5));
        serde_json::to_vec(&ApiResponse::success(
            ResolveMediaReferencesResponse {
                schema_version: 1,
                request_id: wire.request_id,
                authority: wire.expected.unwrap(),
                items: vec![ResolvedMediaReference {
                    media_id: expected,
                    library_id: Some(library),
                    reference: Some(media),
                }],
            },
        ))
        .unwrap()
    })
}
fn movie_reference() -> ferrex_core::player_prelude::Media {
    let mut movie = ferrex_player_api::testing::media_fixtures::movie_reference(
        LibraryId(Uuid::from_u128(5)),
        ferrex_core::player_prelude::MovieBatchId(30),
        1,
    );
    movie.id = MovieID(Uuid::from_u128(7));
    movie.file.media_id = MediaID::Movie(movie.id);
    ferrex_core::player_prelude::Media::Movie(Box::new(movie))
}
fn disclose_movie_play(wire: &mut HomeResponse) {
    for item in &mut wire.rows[0].items[..2] {
        item.playback = Some(DiscoveryPlaybackAction {
            target_media_id: Uuid::from_u128(7),
            target_media_type: DiscoveryMediaType::Movie,
            hint: DiscoveryPlaybackHint::Play,
        });
    }
}
async fn finish_hydration(
    state: &mut State,
    task: iced::Task<DomainMessage>,
) -> iced::Task<DomainMessage> {
    let mut stream =
        iced_runtime::task::into_stream(task).expect("selected read task");
    let Some(iced_runtime::Action::Output(DomainMessage::Ui(message))) =
        stream.next().await
    else {
        panic!("actual selected hydration result");
    };
    if let crate::domains::ui::messages::UiMessage::Library(
        crate::domains::ui::library_ui::LibraryUiMessage::HomeAction(
            actions::Message::LayoutLoaded(_, result),
        ),
    ) = &message
    {
        assert!(
            result.is_ok(),
            "actual selected reference HTTP/authority result: {result:?}"
        );
    } else {
        panic!(
            "selected hydration completion must remain with its actual Home actor"
        );
    }
    let task = crate::domains::ui::update::update_ui(state, message).task;
    if let Some(error) = state.domains.ui.state.error_message.as_ref() {
        eprintln!("selected actor result: {error}");
    }
    task
}

#[tokio::test]
async fn completion_home_layout_menu_hydrates_cold_details_and_save_and_restores_exact_caller()
 {
    use crate::domains::ui::{
        collection_save::{self, CollectionSaveMessage},
        menu::{self, MenuButton, PosterMenuMessage},
        views::tenfoot::home::{
            self, LayoutFocusId, TenFootFocusId, TenFootHomeMessage,
        },
    };
    let movie = MediaID::Movie(MovieID(Uuid::from_u128(7)));
    for action in [MenuButton::Details, MenuButton::Save] {
        let (mut state, server) = fixture_transport(
            disclose_movie_play,
            vec![reference_route(movie, movie_reference())],
        )
        .await;
        state
            .tab_manager
            .get_or_create_tab(crate::domains::ui::tabs::TabId::Home);
        state
            .tab_manager
            .set_active_tab(crate::domains::ui::tabs::TabId::Home);
        let key = snapshot(&state)
            .unwrap()
            .occurrences(&snapshot(&state).unwrap().wire().rows[0])
            .nth(1)
            .unwrap()
            .0;
        let focus = TenFootFocusId::Layout(LayoutFocusId::Item {
            visit: visit(&state),
            occurrence: key.clone(),
            menu: true,
        });
        drop(home::update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::Focus(focus.clone()),
        ));
        let scroll_id =
            state.domains.ui.state.tenfoot_home.scrollable_id.clone();
        state.domains.ui.state.tenfoot_home.scroll_y = 173.0;
        let poster = poster_key(visit(&state), &key);
        assert!(state.domains.ui.state.repo_accessor.get(&movie).is_err());
        drop(menu::update::poster_menu_update(
            &mut state,
            PosterMenuMessage::Open(poster.clone()),
        ));
        let task = menu::update::poster_menu_update(
            &mut state,
            PosterMenuMessage::ButtonClicked(poster, action),
        )
        .task;
        assert!(
            state.domains.ui.state.home_rows.actions.has_pending_read(),
            "the actual shared menu enters qualified StartLayout for a cold occurrence"
        );
        drop(finish_hydration(&mut state, task).await);
        server.join().unwrap();
        assert!(state.domains.ui.state.repo_accessor.get(&movie).is_ok());
        assert!(
            state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&MediaID::Series(ferrex_core::player_prelude::SeriesID(
                    Uuid::from_u128(20)
                )))
                .is_err(),
            "no neighboring card hydration"
        );
        if action == MenuButton::Details {
            assert!(
                matches!(state.domains.ui.state.view, ViewState::MovieDetail { movie_id, .. } if movie_id.0 == Uuid::from_u128(7))
            );
            // This exact cold caller becomes a read-only global watch context
            // in both modes; none of its queued read tasks is polled here.
            use crate::{
                domains::search::types::SearchPresentation,
                domains::ui::windows::WindowKind, state::InterfaceMode,
            };
            state
                .windows
                .set(WindowKind::Main, iced::window::Id::unique());
            for mode in [InterfaceMode::Desktop, InterfaceMode::TenFoot] {
                state.interface_mode = mode;
                drop(crate::update::update(&mut state, DomainMessage::NoOp));
                assert_eq!(
                    state.domains.ui.state.channels.personal.watch_context,
                    Some(movie)
                );
                assert!(
                    state
                        .domains
                        .ui
                        .state
                        .channels
                        .personal
                        .follow_context
                        .is_none(),
                    "Movie never borrows Series Follow identity"
                );
                assert!(
                    !state.domains.ui.state.channels.personal.visible,
                    "global detail reads do not open Channels"
                );
                state.domains.search.state.presentation =
                    SearchPresentation::Overlay;
                drop(crate::update::update(&mut state, DomainMessage::NoOp));
                assert!(
                    state
                        .domains
                        .ui
                        .state
                        .channels
                        .personal
                        .watch_context
                        .is_none(),
                    "Search hides the original Detail read context"
                );
                state.domains.search.state.presentation =
                    SearchPresentation::Hidden;
                state.domains.ui.state.collection_save.visible = true;
                drop(crate::update::update(&mut state, DomainMessage::NoOp));
                assert!(
                    state
                        .domains
                        .ui
                        .state
                        .channels
                        .personal
                        .watch_context
                        .is_none(),
                    "Save cannot retain background manual actions"
                );
                state.domains.ui.state.collection_save.visible = false;
                state.domains.ui.state.tenfoot_shell.confirm_sign_out = true;
                drop(crate::update::update(&mut state, DomainMessage::NoOp));
                assert!(
                    state
                        .domains
                        .ui
                        .state
                        .channels
                        .personal
                        .watch_context
                        .is_none()
                );
                state.domains.ui.state.tenfoot_shell.confirm_sign_out = false;
                drop(crate::update::update(&mut state, DomainMessage::NoOp));
                assert_eq!(
                    state.domains.ui.state.channels.personal.watch_context,
                    Some(movie)
                );
                assert!(
                    matches!(state.domains.ui.state.view, ViewState::MovieDetail { movie_id, .. } if MediaID::Movie(movie_id) == movie)
                );
                assert!(
                    state.domains.player.state.current_media_id.is_none(),
                    "global watch count context never starts playback"
                );
            }
            drop(crate::domains::ui::shell_ui::update_shell_ui(
                &mut state,
                crate::domains::ui::shell_ui::UiShellMessage::NavigateBack,
            ));
            drop(crate::update::update(&mut state, DomainMessage::NoOp));
            assert!(
                state
                    .domains
                    .ui
                    .state
                    .channels
                    .personal
                    .watch_context
                    .is_none(),
                "exact Back retires the detail read context"
            );
        } else {
            assert!(state.domains.ui.state.collection_save.visible);
            assert_eq!(
                state.domains.ui.state.collection_save.media_id,
                Some(movie)
            );
            drop(collection_save::update(
                &mut state,
                CollectionSaveMessage::Dismiss,
            ));
        }
        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        assert_eq!(state.domains.ui.state.scope, Scope::Home);
        assert_eq!(state.domains.ui.state.tenfoot_home.focus_id, Some(focus));
        assert_eq!(
            state.domains.ui.state.tenfoot_home.scrollable_id,
            scroll_id
        );
        assert_eq!(state.domains.ui.state.tenfoot_home.scroll_y, 173.0);
    }
}

#[tokio::test]
async fn completion_home_nonwide_prefetch_admits_only_current_supplied_iids_and_menu_never_retargets()
 {
    use crate::domains::ui::menu::{self, MenuButton, PosterMenuMessage};
    let mut state = fixture().await;
    state.window_size = iced::Size::new(1280.0, 720.0);
    let requests = image_demands(&state);
    assert!(
        requests.iter().any(|r| r.iid == Uuid::from_u128(8)
            && matches!(
                r.size,
                ferrex_core::player_prelude::ImageSize::Poster(_)
            )),
        "actual non-wide Home demand selects its supplied IID"
    );
    runtime::prefetch(&mut state);
    let mut queued = vec![];
    while let Some(request) = state.image_service.get_next_request() {
        queued.push(request);
    }
    assert!(queued.iter().any(|r| r.iid == Uuid::from_u128(8)));
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .get(&MediaID::Movie(MovieID(Uuid::from_u128(7))))
            .is_err()
    );
    let key = snapshot(&state)
        .unwrap()
        .occurrences(&snapshot(&state).unwrap().wire().rows[0])
        .nth(2)
        .unwrap()
        .0;
    let poster = poster_key(visit(&state), &key);
    drop(menu::update::poster_menu_update(
        &mut state,
        PosterMenuMessage::Open(poster.clone()),
    ));
    mutate_projection(&mut state, |wire| {
        wire.rows[0].items[2]
            .playback
            .as_mut()
            .unwrap()
            .target_media_id = Uuid::from_u128(22)
    });
    drop(menu::update::poster_menu_update(
        &mut state,
        PosterMenuMessage::ButtonClicked(poster, MenuButton::Play),
    ));
    assert!(
        !state.domains.ui.state.home_rows.actions.has_pending_read(),
        "menu keeps its captured Episode21 intent and refuses Episode22 replacement"
    );
    state.is_authenticated = false;
    assert!(image_demands(&state).is_empty());
    runtime::prefetch(&mut state);
    assert!(
        state.image_service.get_next_request().is_none(),
        "retired authority cannot enqueue supplied art"
    );
}

fn episode_reference(parent: u128) -> ferrex_core::player_prelude::Media {
    use ferrex_core::player_prelude::{EpisodeID, SeasonID, SeriesID};
    let ferrex_core::player_prelude::Media::Movie(movie) = movie_reference()
    else {
        unreachable!()
    };
    let mut file = movie.file.clone();
    let id = EpisodeID(Uuid::from_u128(21));
    file.media_id = MediaID::Episode(id);
    let now = chrono::Utc::now();
    let details = serde_json::from_value(serde_json::json!({
        "id": 1, "episode_number": 1, "season_number": 1, "name": "Owned episode",
        "overview": null, "air_date": null, "runtime": 20, "still_path": null,
        "vote_average": null, "vote_count": null,
    })).unwrap();
    ferrex_core::player_prelude::Media::Episode(Box::new(
        ferrex_model::EpisodeReference {
            id,
            library_id: LibraryId(Uuid::from_u128(5)),
            episode_number: 1.into(),
            season_number: 1.into(),
            season_id: SeasonID(Uuid::from_u128(23)),
            series_id: SeriesID(Uuid::from_u128(parent)),
            tmdb_series_id: 1,
            details,
            endpoint: ferrex_model::urls::EpisodeURL::from(
                "/media/episode21".to_string(),
            ),
            file,
            discovered_at: now,
            created_at: now,
        },
    ))
}

#[tokio::test]
async fn completion_home_supplied_episode_resume_hydrates_only_exact_target_and_refuses_parent_change()
 {
    use crate::domains::ui::{
        menu::{self, MenuButton, PosterMenuMessage},
        messages::UiMessage,
        playback_ui::{self, PlaybackMessage},
    };
    use ferrex_core::{
        api::types::discovery::{DiscoveryWatchState, DiscoveryWatchSummary},
        player_prelude::EpisodeID,
    };
    let episode = MediaID::Episode(EpisodeID(Uuid::from_u128(21)));
    for parent in [20, 22] {
        let configure = |wire: &mut HomeResponse| {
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
        };
        let (mut state, server) = fixture_transport(
            configure,
            vec![reference_route(episode, episode_reference(parent))],
        )
        .await;
        let key = snapshot(&state)
            .unwrap()
            .occurrences(&snapshot(&state).unwrap().wire().rows[0])
            .nth(2)
            .unwrap()
            .0;
        let poster = poster_key(visit(&state), &key);
        drop(menu::update::poster_menu_update(
            &mut state,
            PosterMenuMessage::Open(poster.clone()),
        ));
        let task = menu::update::poster_menu_update(
            &mut state,
            PosterMenuMessage::ButtonClicked(poster, MenuButton::Play),
        )
        .task;
        let next = finish_hydration(&mut state, task).await;
        server.join().unwrap();
        if parent == 22 {
            assert!(
                state.domains.ui.state.repo_accessor.get(&episode).is_err(),
                "wrong parent is refused before cache installation"
            );
            assert!(state.domains.ui.state.playback_origin.is_none());
            assert!(iced_runtime::task::into_stream(next).is_none());
        } else {
            assert!(state.domains.ui.state.repo_accessor.get(&episode).is_ok());
            assert!(
                state
                    .domains
                    .ui
                    .state
                    .repo_accessor
                    .get(&MediaID::Series(
                        ferrex_core::player_prelude::SeriesID(Uuid::from_u128(
                            20
                        ))
                    ))
                    .is_err()
            );
            assert!(state.domains.ui.state.playback_origin.is_some());
            assert_eq!(
                state.domains.media.state.pending_resume_position,
                Some(45.0)
            );
            let mut outputs = iced_runtime::task::into_stream(next).unwrap();
            let mut starts = 0;
            while let Some(output) = outputs.next().await {
                if let iced_runtime::Action::Output(DomainMessage::Ui(
                    UiMessage::Playback(PlaybackMessage::Ordinary(
                        playback_ui::ordinary::Message::Start(start),
                    )),
                )) = output
                {
                    assert_eq!(start.media.media_id, episode);
                    assert_eq!(start.position, Some(45.0));
                    starts += 1;
                }
            }
            assert_eq!(
                starts, 1,
                "one concrete existing ordinary playback command, with supplied Resume position; no decoder started"
            );
        }
    }
}

#[tokio::test]
async fn desktop_server_rows_retain_carousels_and_skip_home_read_after_details_back()
 {
    use crate::domains::ui::tabs::{TabId, TabState};
    let (mut state, server) = fixture_transport(|_| {}, vec![]).await;
    server.join().unwrap();
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    state.tab_manager.set_active_tab(TabId::Home);
    state.tab_manager.get_or_create_tab(TabId::Home);
    assert!(
        begin(&mut state).is_none(),
        "mode change reuses accepted rows"
    );
    mutate_projection(&mut state, |wire| {
        let row = &mut wire.rows[0];
        row.kind = HomeRowKind::Collection;
        row.items = std::iter::repeat_n(row.items[0].clone(), 20).collect();
    });
    runtime::initialize(&mut state);
    let key = runtime::row_key("ordered_occurrences");
    let retained_visit = visit(&state);
    let count = runtime::specs(&state).len();
    assert_eq!(
        count, 2,
        "hidden rows and library catalogue rails are absent"
    );
    let registry = &mut state.domains.ui.state.carousel_registry;
    let carousel = registry.get_mut(&key).expect("original virtual carousel");
    carousel.set_index_position(3.0);
    carousel.set_reference_index(3.0);
    let x = carousel.scroll_x;
    assert!(x > 0.0);
    if let Some(TabState::Home(home)) =
        state.tab_manager.get_tab_mut(TabId::Home)
    {
        home.focus.scroll_y = 127.0;
        home.focus.active_carousel = Some(key.clone());
    }
    state.domains.ui.state.view = ViewState::MovieDetail {
        movie_id: MovieID(Uuid::from_u128(7)),
        backdrop_handle: None,
    };
    assert!(begin(&mut state).is_none());
    assert!(
        snapshot(&state).is_some(),
        "leaving does not discard loaded Home"
    );
    state.domains.ui.state.view = ViewState::Library;
    assert!(
        begin(&mut state).is_none(),
        "Back must not evaluate Home again"
    );
    runtime::initialize(&mut state);
    assert_eq!(visit(&state), retained_visit);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .carousel_registry
            .get(&key)
            .unwrap()
            .scroll_x,
        x
    );
    assert_eq!(runtime::specs(&state).len(), count);
    let Some(TabState::Home(home)) = state.tab_manager.get_tab(TabId::Home)
    else {
        panic!("Home retained")
    };
    assert_eq!(home.focus.scroll_y, 127.0);
    // A real authority change must still revoke the retained projection.
    state.content_access.as_mut().unwrap().policy_revision += 1;
    assert!(snapshot(&state).is_none());
    assert!(begin(&mut state).is_some());
}
