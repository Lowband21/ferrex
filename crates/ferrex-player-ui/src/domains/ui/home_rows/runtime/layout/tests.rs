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
    // Only a request that never comes waits this long, on a busy machine too.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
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
    let request = read_request(&mut stream).expect("a complete request");
    (stream, request)
}
fn read_request(stream: &mut std::net::TcpStream) -> Option<Vec<u8>> {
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
                return Some(request);
            }
        }
        let count = stream.read(&mut bytes).ok().filter(|count| *count > 0)?;
        request.extend_from_slice(&bytes[..count]);
        assert!(request.len() <= 70000);
    }
}
fn respond(stream: &mut std::net::TcpStream, body: &[u8]) {
    respond_as(stream, "application/json", body);
}
fn respond_as(stream: &mut std::net::TcpStream, kind: &str, body: &[u8]) {
    reply(stream, "200 OK", kind, body).unwrap();
}
fn reply(
    stream: &mut std::net::TcpStream,
    status: &str,
    kind: &str,
    body: &[u8],
) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}

/// The same production adapter and initial Home admission, with optional
/// selected read endpoints. No replacement service or fabricated opaque fence.
pub(crate) async fn fixture_transport(
    configure: impl FnOnce(&mut HomeResponse),
    routes: Vec<ResponseRoute>,
) -> (Box<State>, std::thread::JoinHandle<()>) {
    fixture_before_home_read(configure, routes, |_| {}).await
}

async fn fixture_before_home_read(
    configure: impl FnOnce(&mut HomeResponse),
    routes: Vec<ResponseRoute>,
    before: impl FnOnce(&mut State),
) -> (Box<State>, std::thread::JoinHandle<()>) {
    signed_in(configure, before, move |listener| {
        for route in routes {
            let (mut stream, request) = bounded_request(listener);
            let line = request.split(|b| *b == b'\r').next().unwrap();
            // Whole series travel in the archive format, not as JSON.
            let kind = if line.windows(16).any(|w| w == b"/series-bundles/") {
                "application/octet-stream"
            } else {
                "application/json"
            };
            respond_as(&mut stream, kind, &route(request));
        }
    })
    .await
}

/// Answers by request line and body, or not at all.
pub(crate) type Answer = Option<(&'static str, Vec<u8>)>;

/// A server that answers whatever the application asks for, in any order. The
/// application can give up on a request, or open a connection that it does not
/// use, so neither may hold up the others or fail a test.
pub(crate) struct AnsweringServer {
    stop: Arc<std::sync::atomic::AtomicBool>,
    away: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl AnsweringServer {
    /// While it is away, as in a restart, it hangs up on everybody.
    pub(crate) fn away(&self, away: bool) {
        self.away.store(away, std::sync::atomic::Ordering::Relaxed);
    }
}
impl Drop for AnsweringServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            // A server that failed has printed why, and nobody got an answer.
            let _ = thread.join();
        }
    }
}

fn answer_one(
    mut stream: std::net::TcpStream,
    answer: &impl Fn(&str, &[u8]) -> Answer,
) -> Option<()> {
    let request = read_request(&mut stream)?;
    let end = request.windows(4).position(|b| b == b"\r\n\r\n")?;
    let line = String::from_utf8_lossy(&request).lines().next()?.to_owned();
    let (status, kind, body) = match answer(&line, &request[end + 4..]) {
        Some((kind, body)) => ("200 OK", kind, body),
        None => ("404 Not Found", "text/plain", vec![]),
    };
    reply(&mut stream, status, kind, &body).ok()
}

pub(crate) async fn fixture_answering(
    configure: impl FnOnce(&mut HomeResponse),
    before: impl FnOnce(&mut State),
    answer: impl Fn(&str, &[u8]) -> Answer + Send + Sync + 'static,
) -> (Box<State>, AnsweringServer) {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let stop = Arc::new(AtomicBool::new(false));
    let away = Arc::new(AtomicBool::new(false));
    let (stopped, gone) = (stop.clone(), away.clone());
    let answer = Arc::new(answer);
    let (state, thread) = signed_in(configure, before, move |listener| {
        while !stopped.load(Relaxed) {
            match listener.accept() {
                Ok((stream, _)) if gone.load(Relaxed) => drop(stream),
                Ok((stream, _)) => {
                    let answer = answer.clone();
                    std::thread::spawn(move || {
                        answer_one(stream, answer.as_ref())
                    });
                }
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    })
    .await;
    let server = AnsweringServer {
        stop,
        away,
        thread: Some(thread),
    };
    (state, server)
}

/// Signs in on a server that names its capabilities, answers one Home read and
/// then does what `serve` says.
async fn signed_in(
    configure: impl FnOnce(&mut HomeResponse),
    before: impl FnOnce(&mut State),
    serve: impl FnOnce(&std::net::TcpListener) + Send + 'static,
) -> (Box<State>, std::thread::JoinHandle<()>) {
    let (mut state, server) =
        before_first_read(configure, before, move |http| {
            http.success();
            serve(&http.listener);
        })
        .await;
    let reply = layout_reply(reconcile(&mut state)).await;
    drop(runtime::update(&mut state, reply));
    (state, server)
}

struct HomeServer {
    listener: std::net::TcpListener,
    capability: Vec<u8>,
    target: &'static [u8],
    body: Vec<u8>,
}

impl HomeServer {
    fn capabilities(&self) {
        let (mut stream, request) = bounded_request(&self.listener);
        assert!(
            request
                .starts_with(b"GET /api/v1/native-capabilities HTTP/1.1\r\n")
        );
        respond(&mut stream, &self.capability);
    }

    fn success(&self) {
        self.capabilities();
        let (mut stream, request) = bounded_request(&self.listener);
        assert!(request.starts_with(self.target));
        respond(&mut stream, &self.body);
    }

    fn fail(&self, target: &[u8], status: &str) {
        let (mut stream, request) = bounded_request(&self.listener);
        assert!(request.starts_with(target));
        reply(&mut stream, status, "text/plain", b"").unwrap();
    }
}

async fn before_first_read(
    configure: impl FnOnce(&mut HomeResponse),
    before: impl FnOnce(&mut State),
    serve: impl FnOnce(&HomeServer) + Send + 'static,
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
        continue_channel_ids: vec![],
        channel_slots: vec![],
    };
    configure(&mut wire);
    let v2 = wire.schema_version == 2;
    let capability =
        serde_json::to_vec(&serde_json::json!({"status":"success","data":{
            "schema_version":1,"server_id":grant.server_id,"home":{
                "version":1,
                "row_sources":v2.then(||ferrex_core::domain::home::source_support(true)),
                "channel_resume_version":v2.then_some(1)
            }
        }}))
        .unwrap();
    let body = serde_json::to_vec(&ApiResponse::success(wire)).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let target: &[u8] = if v2 {
            b"GET /api/v1/home?include_hidden=true&limit=20&sources_version=2&channel_resume_version=1 HTTP/1.1\r\n"
        } else {
            b"GET /api/v1/home?include_hidden=true&limit=20 HTTP/1.1\r\n"
        };
        serve(&HomeServer {
            listener,
            capability,
            target,
            body,
        });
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
        Some(ferrex_player_repository::media_repo::MediaRepo::new_empty());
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
    state.content_access = Some(
        ferrex_player_api::testing::stubs::api::access_receipt(grant),
    );
    crate::connection::testing::bind(&mut state);
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.ui.state.view = ViewState::Library;
    state.domains.ui.state.scope = Scope::Home;
    before(&mut state);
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
    let play = actions::poster_action(&state, visit, &series_key, Action::Play)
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
    let message =
        actions::poster_action(&state, visit, &key, Action::Details).unwrap();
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
    // The user signs out: the lifecycle ends the session (a new epoch, no
    // authority), which retires every authority captured under it (D6).
    drop(crate::update::update(
        &mut state,
        DomainMessage::Auth(
            crate::domains::auth::messages::AuthMessage::Logout,
        ),
    ));
    assert!(!authority.is_current(&state));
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

fn desktop(state: &mut State) {
    use crate::domains::ui::{tabs::TabId, windows::WindowKind};
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    state.window_size = iced::Size::new(1440., 1080.);
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    state.tab_manager.get_or_create_tab(TabId::Home);
    state.tab_manager.set_active_tab(TabId::Home);
}

async fn desktop_home_pair(
    routes: Vec<ResponseRoute>,
) -> (Box<State>, std::thread::JoinHandle<()>) {
    fixture_before_home_read(
        |wire| {
            disclose_movie_play(wire);
            wire.rows.truncate(1);
            wire.rows[0].items.truncate(1);
            let mut posters = wire.rows[0].clone();
            posters.position = 1;
            wire.rows.push(posters);
            let first = &mut wire.rows[0];
            first.row_key = "continue_watching".into();
            first.kind = HomeRowKind::ContinueWatching;
            first.collection_id = None;
        },
        routes,
        desktop,
    )
    .await
}

#[tokio::test]
async fn desktop_finish_matches_the_disclosed_resume_occurrence_only() {
    use crate::domains::ui::update::update_ui;
    use ferrex_core::api::types::discovery::{
        DiscoveryWatchState, DiscoveryWatchSummary,
    };
    let (mut state, server) = desktop_home_pair(vec![]).await;
    server.join().unwrap();
    let home = snapshot(&state).unwrap();
    let wide = home.occurrences(&home.wire().rows[0]).next().unwrap().0;
    assert!(actions::finish_action(&state, &wide).is_none());
    mutate_projection(&mut state, |wire| {
        let item = &mut wire.rows[0].items[0];
        item.playback.as_mut().unwrap().hint = DiscoveryPlaybackHint::Resume;
        item.watch = Some(DiscoveryWatchSummary {
            state: DiscoveryWatchState::InProgress,
            progress: Some(7150.0 / 7200.0),
            position_seconds: Some(7150.0),
            duration_seconds: Some(7200.0),
            last_watched_epoch_seconds: Some(100),
        });
    });
    let finish = actions::finish_action(&state, &wide).unwrap();
    mutate_projection(&mut state, |wire| {
        wire.rows[0].items[0]
            .watch
            .as_mut()
            .unwrap()
            .position_seconds = Some(7155.0);
    });
    drop(update_ui(&mut state, finish));
    assert!(!state.domains.ui.state.home_rows.actions.has_pending_read());
    mutate_projection(&mut state, |wire| {
        wire.rows[0].items[0].playback.as_mut().unwrap().hint =
            DiscoveryPlaybackHint::NextEpisode;
    });
    assert!(actions::finish_action(&state, &wide).is_none());
}

#[tokio::test]
async fn desktop_wide_save_requires_the_same_layout_and_returns_to_home() {
    use crate::domains::ui::{
        collection_save::{self, CollectionSaveMessage},
        update::update_ui,
        views::library_surface::WideAction,
    };
    let film = MediaID::Movie(MovieID(Uuid::from_u128(7)));
    let (mut state, server) =
        desktop_home_pair(vec![reference_route(film, movie_reference())]).await;
    let home = snapshot(&state).unwrap();
    let wide = home.occurrences(&home.wire().rows[0]).next().unwrap().0;
    let action = actions::wide_action(&state, &wide, WideAction::Save).unwrap();
    // Keep visit, ordinal and title identical. A replacement portrait must
    // not accept a message from the former layout.
    mutate_projection(&mut state, |wire| {
        wire.rows[0].kind = HomeRowKind::Collection
    });
    drop(update_ui(&mut state, action));
    assert!(!state.domains.ui.state.home_rows.actions.has_pending_read());
    mutate_projection(&mut state, |wire| {
        wire.rows[0].kind = HomeRowKind::ContinueWatching;
        wire.rows[0].items[0].playback = None;
    });
    assert!(actions::wide_action(&state, &wide, WideAction::Play).is_none());
    let caller = state.domains.ui.state.navigation.caller();
    let save = actions::wide_action(&state, &wide, WideAction::Save).unwrap();
    let read = update_ui(&mut state, save).task;
    drop(finish_hydration(&mut state, read).await);
    server.join().unwrap();
    let ui = &state.domains.ui.state;
    assert!(ui.collection_save.visible);
    assert_eq!(ui.collection_save.media_id(), Some(film));
    drop(collection_save::update(
        &mut state,
        CollectionSaveMessage::Dismiss,
    ));
    let ui = &state.domains.ui.state;
    assert_eq!(ui.navigation.caller(), caller);
    assert_eq!(ui.scope, Scope::Home);
    assert!(ui.poster_menu_open.is_none());
    assert!(ui.poster_menu_states.is_empty());
}

/// One film in two rails must have exactly one desktop poster menu.
#[tokio::test]
async fn desktop_wide_continue_uses_buttons_even_when_the_film_has_a_poster() {
    use crate::domains::ui::{
        library_ui::LibraryUiMessage,
        menu::{self, PosterMenuMessage},
        messages::UiMessage,
        views::{library, library_surface::WideAction},
    };
    use iced::{
        Event, Point,
        keyboard::key::Named,
        mouse::{Button, Event as Mouse},
    };
    use iced_test::{Simulator, selector::id};
    let (mut state, server) = desktop_home_pair(vec![]).await;
    server.join().unwrap();

    let home = snapshot(&state).unwrap();
    let first = |row| home.occurrences(row).next().unwrap().0;
    let wide = first(&home.wire().rows[0]);
    let portrait = first(&home.wire().rows[1]);
    let here = visit(&state);
    let poster = poster_key(here, &portrait);
    assert_eq!(wide.media_id, portrait.media_id);
    assert!(
        actions::poster_action(&state, here, &wide, Action::Play).is_none()
    );
    assert!(
        actions::wide_action(&state, &portrait, WideAction::Play).is_none()
    );
    let mut ui = Simulator::with_size(
        iced::Settings::default(),
        state.window_size,
        library::view_library(&state),
    );
    let bounds = ui.find(id(desktop_slot_id(&wide))).unwrap().bounds();
    let scale = state.domains.ui.state.scaled_layout.scale;
    // The former menu position and the small, decorative poster under the title.
    for point in [
        Point::new(
            bounds.x + bounds.width - 30. * scale,
            bounds.y + 30. * scale,
        ),
        Point::new(
            bounds.x + 50. * scale,
            bounds.y + 0.41 * bounds.width + 22. * scale,
        ),
    ] {
        ui.point_at(point);
        for button in [Button::Left, Button::Right] {
            ui.simulate([
                Event::Mouse(Mouse::ButtonPressed(button)),
                Event::Mouse(Mouse::ButtonReleased(button)),
            ]);
        }
    }
    let buttons = [WideAction::Play, WideAction::Details, WideAction::Save];
    for button in buttons {
        ui.click(id(format!(
            "desktop-home-action:{}:{button:?}",
            wide.presentation_id()
        )))
        .unwrap();
        ui.tap_key(Named::ContextMenu);
        ui.tap_key(Named::Enter);
    }
    let bounds = ui.find(id(desktop_slot_id(&portrait))).unwrap().bounds();
    ui.point_at(Point::new(bounds.center_x(), bounds.y + 60. * scale));
    ui.simulate([
        Event::Mouse(Mouse::ButtonPressed(Button::Right)),
        Event::Mouse(Mouse::ButtonReleased(Button::Right)),
    ]);
    ui.tap_key(Named::ContextMenu);
    let mut commands = Vec::new();
    let mut menus = Vec::new();
    for message in ui.into_messages() {
        match message {
            UiMessage::Library(LibraryUiMessage::HomeAction(command)) => {
                commands.push(command)
            }
            UiMessage::PosterMenu(event) => menus.push(event),
            _ => {}
        }
    }
    assert_eq!(commands.len(), 6);
    for (pair, button) in commands.chunks_exact(2).zip(buttons) {
        assert!(
            pair.iter()
                .all(|command| command.is_wide_action(here, &wide, button))
        );
    }
    assert!(
        matches!(menus.as_slice(), [
            PosterMenuMessage::Start(a),
            PosterMenuMessage::End(b),
            PosterMenuMessage::Open(c),
        ] if a == &poster && b == &poster && c == &poster),
        "{menus:?}"
    );

    drop(menu::poster_menu_update(
        &mut state,
        PosterMenuMessage::Open(poster.clone()),
    ));
    let stale = poster_key(here, &wide);
    for event in [
        PosterMenuMessage::Open(stale.clone()),
        PosterMenuMessage::Start(stale.clone()),
    ] {
        drop(menu::poster_menu_update(&mut state, event));
        assert_eq!(
            state.domains.ui.state.poster_menu_open.as_ref(),
            Some(&poster)
        );
        assert!(
            !state
                .domains
                .ui
                .state
                .poster_menu_states
                .contains_key(&stale)
        );
    }
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    assert_eq!(occurrence_for_poster(&state, &stale), Some(wide));
}

/// The small poster of a wide card hangs down beside the title. A title of one
/// line with nothing below it still keeps the progress clear of the poster.
#[tokio::test]
async fn the_progress_below_a_short_title_stays_clear_of_the_poster() {
    let state = fixture().await;
    let snapshot = snapshot(&state).unwrap();
    let row = &snapshot.wire().rows[0];
    let key = snapshot.occurrences(row).next().unwrap().0;
    let authority = authority(&state, &key).unwrap();
    let film = MediaID::Movie(MovieID(Uuid::from_u128(7)));
    let item = DiscoveryItem::new(film, "Arrival");
    let geometry = SurfaceGeometry {
        columns: 1,
        row_height: 540.0,
        card_width: 600.0,
        card_height: 520.0,
        gap: 20.0,
    };
    let progress = iced::widget::container(iced::widget::Space::new())
        .width(iced::Length::Fill)
        .height(4.0)
        .id("progress");
    let card = library_surface::view::wide_discovery_card(
        &state,
        &authority,
        "short",
        &item,
        geometry,
        None,
        progress.into(),
    );
    let mut stage = crate::testing::stage::Stage::new(600.0, 520.0);
    let progress = stage
        .find(card, iced::widget::Id::new("progress"))
        .expect("the progress is drawn");
    // The artwork is 220 high, and 84 of the poster's 114 hang below it.
    assert!(progress.y >= 304.0, "{progress:?}");
}

pub(crate) fn reference_route(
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
pub(crate) fn movie_reference() -> ferrex_core::player_prelude::Media {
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
    use crate::domains::ui::{
        library_ui::LibraryUiMessage, messages::UiMessage,
    };
    let mut stream =
        iced_runtime::task::into_stream(task).expect("selected read task");
    // `update_ui` batches sibling work (collection save sync, artwork
    // negotiation) beside the selected read; skip it until the read lands.
    let message = loop {
        match stream.next().await {
            Some(iced_runtime::Action::Output(DomainMessage::Ui(
                message @ UiMessage::Library(LibraryUiMessage::HomeAction(
                    actions::Message::LayoutLoaded(..),
                )),
            ))) => break message,
            Some(_) => {}
            None => panic!(
                "selected hydration completion must remain with its actual Home actor"
            ),
        }
    };
    if let UiMessage::Library(LibraryUiMessage::HomeAction(
        actions::Message::LayoutLoaded(_, result),
    )) = &message
    {
        assert!(
            result.is_ok(),
            "actual selected reference HTTP/authority result: {result:?}"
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
                state
                    .domains
                    .ui
                    .state
                    .collection_save
                    .layer()
                    .map(|layer| layer.media.id.0),
                Some(*movie.as_uuid())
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

pub(crate) fn episode_reference(
    parent: u128,
) -> ferrex_core::player_prelude::Media {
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
        player_prelude::{EpisodeID, InProgressItem, UserWatchState},
    };
    let episode = MediaID::Episode(EpisodeID(Uuid::from_u128(21)));
    for (parent, hint, expected) in [
        (20, DiscoveryPlaybackHint::Resume, 45.0),
        (20, DiscoveryPlaybackHint::NextEpisode, 0.0),
        (22, DiscoveryPlaybackHint::Resume, 45.0),
    ] {
        let configure = |wire: &mut HomeResponse| {
            let item = &mut wire.rows[0].items[2];
            item.playback.as_mut().unwrap().hint = hint;
            item.watch = (hint == DiscoveryPlaybackHint::Resume).then_some(
                DiscoveryWatchSummary {
                    state: DiscoveryWatchState::InProgress,
                    progress: Some(0.25),
                    position_seconds: Some(45.0),
                    duration_seconds: Some(180.0),
                    last_watched_epoch_seconds: None,
                },
            );
        };
        let (mut state, server) = fixture_transport(
            configure,
            vec![reference_route(episode, episode_reference(parent))],
        )
        .await;
        // The same episode is partially watched through a channel. The
        // global cache is newer than the direct Resume or Next Up target.
        let mut watch = UserWatchState {
            resume_policy: Default::default(),
            in_progress: Default::default(),
            completed: Default::default(),
        };
        watch.in_progress.insert(
            *episode.as_uuid(),
            InProgressItem {
                ending_file_id: None,
                media_id: *episode.as_uuid(),
                position: 115.0,
                duration: 180.0,
                last_watched: 2000,
            },
        );
        state.domains.media.state.user_watch_state = Some(watch);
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
            assert!(!state.domains.ui.state.navigation.playing());
            if let Some(mut outputs) = iced_runtime::task::into_stream(next) {
                assert!(
                    outputs.next().await.is_none(),
                    "a refused hydration issues no follow-up work"
                );
            }
        } else {
            assert!(state.domains.ui.state.repo_accessor.get(&episode).is_ok());
            // Home reads one title and starts at once. The series that the
            // player needs beside it follows from what plays.
            let series =
                ferrex_core::player_prelude::SeriesID(Uuid::from_u128(20));
            use crate::domains::library::series::{self, SeriesStatus};
            state.domains.player.state.current_media_id = Some(episode);
            drop(series::reconcile(&mut state));
            assert_eq!(series::status(&state, series), SeriesStatus::Loading);
            state.domains.player.state.current_media_id = None;
            assert!(state.domains.ui.state.navigation.playing());
            assert_eq!(
                state.domains.media.state.pending_resume_position,
                Some(expected)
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
                    assert_eq!(start.position, Some(expected));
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
async fn desktop_home_reaches_the_edge_and_keeps_controls_inset() {
    use crate::domains::{
        settings::update::refresh_scaled_runtime,
        ui::{
            interaction_ui::InteractionMessage, library_ui::LibraryUiMessage,
            messages::UiMessage, update_handlers, views::library::view_library,
        },
    };
    use crate::testing::stage::Stage;
    use iced::widget::Id;

    let (mut state, server) = desktop_home_pair(vec![]).await;
    server.join().unwrap();
    mutate_projection(&mut state, six_by_forty);
    runtime::initialize(&mut state);
    let mut stage = Stage::new(1440., 1080.);
    for (width, scale) in [
        (1440., 1.),
        (1920., 1.25),
        (400., 1.25),
        (930., 1.25),
        (930., 1.),
    ] {
        if width != stage.size.width {
            stage.size.width = width;
            drop(update_handlers::handle_window_resized(
                &mut state, stage.size,
            ));
        }
        if scale != state.domains.ui.state.scaled_layout.scale {
            state.domains.ui.state.scaling_context.set_user_scale(scale);
            refresh_scaled_runtime(&mut state);
        }
        let home = snapshot(&state).unwrap();
        let edge = library_surface::view::content_inset(width, scale);
        for row in &home.wire().rows[..2] {
            let key = runtime::row_key(&row.row_key);
            let rail =
                state.domains.ui.state.carousel_registry.get(&key).unwrap();
            let mut bounds = |id| stage.find(view_library(&state), id).unwrap();
            let clip = bounds(rail.scrollable_id.clone());
            assert!((clip.x + clip.width - width).abs() < 0.5, "{clip:?}");
            assert!((rail.viewport_width - clip.width).abs() < 0.5);
            let next = bounds(Id::from(format!("home-rail-{key:?}-next")));
            assert!((next.x + next.width - (width - edge)).abs() < 0.5);
            // Check the visible cover separately from its virtual slot.
            let first = home.occurrences(row).next().unwrap().0;
            let artwork = if row.kind == HomeRowKind::ContinueWatching {
                bounds(desktop_slot_id(&first))
            } else {
                bounds(Id::from(format!(
                    "desktop-home-details:{}",
                    first.presentation_id()
                )))
            };
            assert!((artwork.x - edge).abs() < 0.5, "{artwork:?}");
        }
    }
    // At 930 px the third wide card starts at x=911, entirely inside the
    // former right margin. Only those first three backdrops should load.
    for message in stage.wait(view_library(&state), 16) {
        if let UiMessage::Library(LibraryUiMessage::HomeRows(
            runtime::Message::LayoutVisible(report),
        )) = message
        {
            install_desktop_visibility(&mut state, report);
        }
    }
    let demands = image_demands(&state);
    let home = snapshot(&state).unwrap();
    for (index, item) in home.wire().rows[0].items.iter().enumerate() {
        assert_eq!(
            demands.iter().any(|r| Some(r.iid) == item.backdrop_iid),
            index < 3,
            "backdrop {index}"
        );
    }

    // The vertical thumb now overlaps the exposed sliver. Dragging it must
    // scroll Home without activating the card underneath.
    let x = stage.size.width - 5.;
    stage.point(view_library(&state), x, 120.);
    let mut drag = stage.press(view_library(&state));
    drag.extend(stage.point(view_library(&state), x, 240.));
    drag.extend(stage.release(view_library(&state)));
    assert!(drag.iter().any(|m| matches!(m,
        UiMessage::Interaction(InteractionMessage::HomeScrolled(v))
            if v.absolute_offset().y > 0.
    )));
    assert!(!drag.iter().any(|m| matches!(
        m,
        UiMessage::Library(LibraryUiMessage::HomeAction(_))
    )));
}

#[tokio::test]
async fn desktop_home_only_opens_the_left_margin_for_a_cut_cover() {
    use crate::domains::ui::{
        messages::UiMessage, update_handlers, views::library::view_library,
    };
    use crate::testing::stage::Stage;
    use iced::{Event, mouse};

    let (mut state, server) = desktop_home_pair(vec![]).await;
    server.join().unwrap();
    mutate_projection(&mut state, |wire| {
        six_by_forty(wire);
        wire.rows.truncate(1);
        wire.rows[0].items.truncate(8);
    });
    runtime::initialize(&mut state);
    let mut stage = Stage::new(930., 540.);
    drop(update_handlers::handle_window_resized(
        &mut state, stage.size,
    ));
    let home = snapshot(&state).unwrap();
    let row = &home.wire().rows[0];
    let key = runtime::row_key(&row.row_key);
    let slots: Vec<_> = home
        .occurrences(row)
        .map(|(item, _)| desktop_slot_id(&item))
        .collect();
    stage.point(view_library(&state), 240., 120.);
    // A 31 px inset is wider than the 16 px gap between wide cards.
    // Even after the window of mounted cards moves, a previous card
    // should never peek through beside an intact leading one.
    let mut previous = 0.;
    for (offset, index, x, width) in [
        (430., 1, 41., 424.),  // in the gap
        (440., 1, 31., 424.),  // aligned
        (450., 1, 21., 424.),  // enough room for the whole card
        (490., 1, 0., 405.),   // part still outside the window
        (2605., 5, 0., 50.),   // last stop
        (2200., 5, 31., 424.), // back to alignment
        (0., 0, 31., 424.),
    ] {
        let wheel = Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels {
                x: previous - offset,
                y: 0.,
            },
        });
        for message in stage.send(view_library(&state), &[wheel]) {
            if let UiMessage::VirtualCarousel(event) = message {
                drop(update_handlers::handle_virtual_carousel_message(
                    &mut state, event,
                ));
            }
        }
        previous = offset;
        let rail = state.domains.ui.state.carousel_registry.get(&key).unwrap();
        assert_eq!(rail.scroll_x, offset);
        assert_eq!(rail.viewport_width, 899.);
        assert_eq!(rail.max_scroll, 2605.);
        let bounds = stage
            .find(view_library(&state), slots[index].clone())
            .unwrap();
        assert_eq!((bounds.x, bounds.width), (x, width), "offset {offset}");
        if index > 0 {
            assert!(
                stage
                    .find(view_library(&state), slots[index - 1].clone())
                    .is_none()
            );
        }
    }
}

#[tokio::test]
async fn desktop_home_scroll_ends_at_the_last_cover() {
    use crate::domains::ui::{
        library_ui::LibraryUiMessage, messages::UiMessage, update_handlers,
        views::library::view_library,
    };
    use crate::testing::stage::Stage;
    use iced::advanced::widget::operation::scrollable::{
        AbsoluteOffset, scroll_to,
    };
    use iced::widget::Id;

    let (mut state, server) = desktop_home_pair(vec![]).await;
    server.join().unwrap();
    mutate_projection(&mut state, |wire| {
        six_by_forty(wire);
        wire.rows[1].items.truncate(4);
        // Draw real placeholder covers without waiting for textures.
        for item in &mut wire.rows[1].items {
            item.poster_iid = None;
        }
    });
    state.domains.settings.display.grid_poster_gap = 15.;
    crate::domains::settings::update::refresh_scaled_runtime(&mut state);
    let home = snapshot(&state).unwrap();
    let row = &home.wire().rows[1];
    let key = runtime::row_key(&row.row_key);
    let first = home.occurrences(row).next().unwrap().0;
    let leading =
        Id::from(format!("desktop-home-details:{}", first.presentation_id()));
    let last = home.occurrences(row).last().unwrap().0;
    let cover =
        Id::from(format!("desktop-home-details:{}", last.presentation_id()));

    // Four 200 px posters at a 245 px stride occupy 935 px. At 970 px
    // they fit, even though an extra effect margin would overflow.
    let mut stage = Stage::new(970., 1080.);
    drop(update_handlers::handle_window_resized(
        &mut state, stage.size,
    ));
    let rail = state.domains.ui.state.carousel_registry.get(&key).unwrap();
    assert_eq!(rail.max_scroll, 0.);
    assert!(stage.find(view_library(&state), cover.clone()).is_some());

    stage.size.width = 930.;
    drop(update_handlers::handle_window_resized(
        &mut state, stage.size,
    ));
    let rail = state
        .domains
        .ui
        .state
        .carousel_registry
        .get_mut(&key)
        .unwrap();
    assert!((rail.max_scroll - 36.).abs() < 0.5);
    rail.set_scroll_x(rail.max_scroll);
    let end = scroll_to(
        rail.scrollable_id.clone(),
        AbsoluteOffset {
            x: Some(rail.scroll_x),
            y: None,
        },
    );
    stage.operate(view_library(&state), end);
    let check_end = |stage: &mut Stage, state: &State| {
        let bounds = stage.find(view_library(state), cover.clone()).unwrap();
        let width = state.domains.ui.state.scaled_layout.poster_width;
        // Iced rounds scroll translations to the nearest pixel. At 110%
        // the final offset here is exactly halfway between two pixels.
        assert!((bounds.width - width).abs() <= 0.5, "{bounds:?}");
        assert!(
            (bounds.x + bounds.width - stage.size.width).abs() <= 0.5,
            "{bounds:?}"
        );
        // At the last stop, show as much of the first poster as the
        // window can hold without moving any of the other three.
        let first = stage.find(view_library(state), leading.clone()).unwrap();
        let rail = state.domains.ui.state.carousel_registry.get(&key).unwrap();
        let left = stage.size.width - 3. * (width + rail.item_spacing) - width;
        assert!((first.x - left.max(0.)).abs() <= 0.5, "{first:?}");
        assert!(
            (first.width - (width + left.min(0.))).abs() <= 0.5,
            "{first:?}"
        );
        bounds
    };
    let bounds = check_end(&mut stage, &state);

    // A correct layout can still draw both overlays behind the artwork.
    // Compare the same pixels with and without focus and thumb hover so
    // the test is independent of the current theme.
    let rest = stage.draw(view_library(&state));
    stage.operate(
        view_library(&state),
        ferrex_player_kit::focus::on::<()>(cover.clone()),
    );
    let thumb_x = stage.size.width - 5.;
    stage.point(view_library(&state), thumb_x, 120.);
    let active = stage.draw(view_library(&state));
    let changed = |x: f32, y: f32| {
        let i = 4 * (y as usize * stage.size.width as usize + x as usize);
        rest[i..i + 3] != active[i..i + 3]
    };
    let edge = stage.size.width - 1.;
    let height = state.domains.ui.state.scaled_layout.poster_height;
    assert!(changed(thumb_x, 120.), "thumb is behind the wide card");
    assert!(
        changed(edge, bounds.y + height / 2.),
        "ring is behind the cover"
    );
    assert!(
        !changed(edge, bounds.y + height + 14.),
        "ring crosses the title"
    );

    // The part revealed inside the usual margin is also a click target.
    stage.point(view_library(&state), 5., bounds.y + height / 2.);
    stage.press(view_library(&state));
    assert!(stage.release(view_library(&state)).iter().any(|message| {
        matches!(message, UiMessage::Library(LibraryUiMessage::HomeAction(_)))
    }));

    // The same last stop needs a different pixel offset after either
    // change. The native row must agree even before a scroll callback.
    // At 950 px the whole leading cover fits inside the window.
    stage.size.width = 950.;
    drop(update_handlers::handle_window_resized(
        &mut state, stage.size,
    ));
    check_end(&mut stage, &state);
    stage.size.width = 900.;
    drop(update_handlers::handle_window_resized(
        &mut state, stage.size,
    ));
    check_end(&mut stage, &state);
    state.domains.ui.state.scaling_context.set_user_scale(1.1);
    crate::domains::settings::update::refresh_scaled_runtime(&mut state);
    check_end(&mut stage, &state);
    // Scrolling Home vertically may unmount and rebuild a whole row.
    stage.reset(stage.size);
    check_end(&mut stage, &state);
    state.domains.ui.state.scaling_context.set_user_scale(1.);
    crate::domains::settings::update::refresh_scaled_runtime(&mut state);
    check_end(&mut stage, &state);
}

#[tokio::test]
async fn continue_watching_reaches_its_final_card_when_the_window_fits_both_but_the_rail_does_not()
 {
    use crate::domains::ui::{
        tabs::TabId,
        update_handlers,
        views::virtual_carousel::{
            messages::VirtualCarouselMessage, registry::MotionState,
        },
    };
    let (mut state, server) = fixture_transport(|_| {}, vec![]).await;
    server.join().unwrap();
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    state.tab_manager.set_active_tab(TabId::Home);
    state.tab_manager.get_or_create_tab(TabId::Home);
    mutate_projection(&mut state, |wire| {
        six_by_forty(wire);
        wire.rows.truncate(1);
        wire.rows[0].items.truncate(2);
    });
    runtime::initialize(&mut state);
    let key = runtime::row_key("measured_row_0");
    let resize = |state: &mut State, w| {
        drop(update_handlers::handle_window_resized(
            state,
            iced::Size::new(w, 560.),
        ))
    };
    // Two 424 px cards and a 16 px gap fit in the 870 px after the
    // heading's left margin. A second margin would add a spurious arrow.
    resize(&mut state, 900.);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .carousel_registry
            .get(&key)
            .unwrap()
            .max_scroll,
        0.
    );
    // At 870 px the 29 px left margin leaves 841 px. The first arrow
    // press must reveal the remaining 23 px even after a scale refresh.
    resize(&mut state, 870.);
    for refresh_scale in [false, true] {
        if refresh_scale {
            crate::domains::settings::update::refresh_scaled_runtime(
                &mut state,
            );
        }
        let rail = state.domains.ui.state.carousel_registry.get(&key).unwrap();
        assert!((rail.max_scroll - 23.).abs() < 0.6);
    }
    drop(update_handlers::handle_virtual_carousel_message(
        &mut state,
        VirtualCarouselMessage::NextItem(key.clone()),
    ));
    let MotionState::Snap { target_x, .. } =
        state.domains.ui.state.carousel_registry.motion_state(&key)
    else {
        panic!("the last card is still clipped");
    };
    assert!((target_x - 23.).abs() < 0.6);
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
    ferrex_player_api::testing::stubs::api::edit_receipt(
        state.content_access.as_mut().unwrap(),
        |a| a.policy_revision += 1,
    );
    crate::connection::testing::bind(&mut state);
    assert!(snapshot(&state).is_none());
    assert!(begin(&mut state).is_some());
}

#[tokio::test]
async fn both_home_layouts_request_a_repeated_wide_backdrop_once_without_a_poster()
 {
    use crate::state::InterfaceMode;
    use ferrex_core::player_prelude::ImageSize;

    let (mut state, server) = desktop_home_pair(vec![]).await;
    server.join().unwrap();
    mutate_projection(&mut state, |wire| {
        let wide = &mut wire.rows[0].items;
        wide[0].poster_iid = None;
        wide.push(wide[0].clone());
        // The ordinary row should request just its poster.
        wire.rows[1].items[0].backdrop_iid = Some(Uuid::from_u128(12));
    });
    let home = snapshot(&state).unwrap();
    let report = DesktopVisibility {
        context: desktop_visibility_context(&state).unwrap(),
        visible: home
            .wire()
            .rows
            .iter()
            .flat_map(|row| home.occurrences(row).map(|(key, _)| key))
            .collect(),
    };
    install_desktop_visibility(&mut state, report);
    for mode in [InterfaceMode::Desktop, InterfaceMode::TenFoot] {
        state.interface_mode = mode;
        let requests = image_demands(&state);
        assert_eq!(requests.len(), 2, "{mode:?}: {requests:?}");
        assert_eq!(requests[0].iid, Uuid::from_u128(9));
        assert!(matches!(requests[0].size, ImageSize::Backdrop(_)));
        assert_eq!(requests[1].iid, Uuid::from_u128(8));
        assert!(matches!(requests[1].size, ImageSize::Poster(_)));
    }
}

async fn deliver_home_image_retry(state: &mut State) {
    let wake =
        runtime::image_wake(state).expect("failed demand has a deadline");
    let mut timer = Box::pin(runtime::image_timer(wake));
    let tick = tokio::time::timeout(Duration::from_secs(3), timer.next())
        .await
        .unwrap()
        .unwrap();
    let DomainMessage::Ui(crate::domains::ui::messages::UiMessage::Library(
        crate::domains::ui::library_ui::LibraryUiMessage::HomeRows(message),
    )) = tick
    else {
        panic!("image timer did not target Home");
    };
    drop(runtime::update(state, message));
}

#[tokio::test]
async fn desktop_home_recovers_the_continue_backdrop_beside_a_loaded_poster() {
    use crate::domains::{
        metadata::image_service::ImageFailure,
        ui::{
            library_ui::LibraryUiMessage, messages::UiMessage,
            views::library::view_library,
        },
    };
    use crate::testing::stage::Stage;
    use iced::widget::image::Handle;

    let (mut state, server) = desktop_home_pair(vec![]).await;
    server.join().unwrap();
    state.domains.settings.display.reduce_poster_motion = true;
    let mut stage =
        Stage::new(state.window_size.width, state.window_size.height);
    for message in stage.wait(view_library(&state), 16) {
        if let UiMessage::Library(LibraryUiMessage::HomeRows(message)) = message
        {
            drop(runtime::update(&mut state, message));
        }
    }
    let home = snapshot(&state).unwrap();
    let (key, item) = home.occurrences(&home.wire().rows[0]).next().unwrap();
    let slot = stage
        .find(view_library(&state), desktop_slot_id(&key))
        .unwrap();
    let requests = image_demands(&state);
    let poster = requests
        .iter()
        .find(|r| Some(r.iid) == item.poster_iid)
        .unwrap();
    let backdrop = requests
        .iter()
        .find(|r| Some(r.iid) == item.backdrop_iid)
        .unwrap();
    let service = state.image_service.clone();
    assert!(service.remove_from_queue(poster));
    service.mark_loading(poster);
    service.mark_loaded(
        poster,
        Handle::from_rgba(4, 6, [255, 0, 0, 255].repeat(24)),
        96,
    );
    assert!(service.remove_from_queue(backdrop));
    service.mark_loading(backdrop);
    service.mark_failed(backdrop, ImageFailure::Transient);
    let before = stage.draw(view_library(&state));
    deliver_home_image_retry(&mut state).await;
    assert!(service.is_loaded(poster));
    assert!(!service.is_queued(poster));
    assert!(service.remove_from_queue(backdrop));
    service.mark_loading(backdrop);
    service.mark_loaded(
        backdrop,
        Handle::from_rgba(16, 9, [0, 255, 0, 255].repeat(144)),
        576,
    );
    assert!(runtime::image_wake(&state).is_none());
    let after = stage.draw(view_library(&state));
    // Sample inside the wide artwork, away from the inset poster and controls.
    let x = (slot.x + slot.width / 2.) as usize;
    let y = (slot.y + 50.) as usize;
    let i = 4 * (y * stage.size.width as usize + x);
    assert_ne!(before[i..i + 3], after[i..i + 3]);
    assert!(after[i + 1] > after[i] && after[i + 1] > after[i + 2]);
}

#[tokio::test]
async fn desktop_home_retries_in_place_without_an_input_or_companion_tick() {
    use crate::domains::{
        metadata::image_service::ImageFailure, ui::windows::WindowKind,
    };
    let mut state = fixture().await;
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    assert!(begin(&mut state).is_none());
    let key = {
        let home = snapshot(&state).unwrap();
        home.occurrences(&home.wire().rows[0]).next().unwrap().0
    };
    let report = DesktopVisibility {
        context: desktop_visibility_context(&state).unwrap(),
        visible: vec![key],
    };
    let _ =
        runtime::update(&mut state, runtime::Message::LayoutVisible(report));
    let service = state.image_service.clone();
    let image = service.get_next_request().expect("visible demand");
    service.mark_loading(&image);
    service.mark_failed(&image, ImageFailure::Transient);
    deliver_home_image_retry(&mut state).await;
    assert!(service.is_queued(&image));
    assert!(
        runtime::image_wake(&state).is_none(),
        "no timer loop while queued"
    );

    service.remove_from_queue(&image);
    service.mark_loading(&image);
    service.mark_pending(&image, 60_000);
    let (epoch, due) = runtime::image_wake(&state).unwrap();
    assert!(due > std::time::Instant::now() + Duration::from_secs(55));
    state.domains.ui.state.scope = Scope::BrowseAll;
    assert!(runtime::image_wake(&state).is_none());
    drop(runtime::update(
        &mut state,
        runtime::Message::RetryImages { epoch, due },
    ));
    assert!(!service.is_queued(&image));
}

#[tokio::test]
async fn desktop_home_cards_stay_measurable_while_home_revalidates() {
    use crate::domains::ui::windows::WindowKind;
    let mut state = fixture().await;
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    assert!(
        begin(&mut state).is_none(),
        "mode change reuses accepted rows"
    );
    let key = {
        let snapshot = snapshot(&state).expect("accepted Home");
        let row = &snapshot.wire().rows[0];
        snapshot.occurrences(row).next().expect("an occurrence").0
    };
    let report = |state: &State| DesktopVisibility {
        context: desktop_visibility_context(state)
            .expect("drawn desktop Home is measurable"),
        visible: vec![key.clone()],
    };
    let before = report(&state);
    install_desktop_visibility(&mut state, before);
    assert_eq!(desktop_visible(&state), std::slice::from_ref(&key));

    invalidate(&mut state);
    assert!(begin(&mut state).is_some(), "the invalidation reads again");
    assert!(snapshot(&state).is_some(), "the retained rows stay drawn");
    // Their cards stay measurable during the read, so they are not blanked.
    let during = report(&state);
    install_desktop_visibility(&mut state, during);
    assert_eq!(desktop_visible(&state), std::slice::from_ref(&key));
}

#[tokio::test]
async fn retained_home_requires_current_permitted_libraries_and_drops_on_reset()
{
    use ferrex_player_api::testing::stubs::api::access_receipt;
    let mut state = fixture().await;
    let old = state.content_access.as_deref().cloned().unwrap();
    let mut fresh = old.clone();
    fresh.expires_at += chrono::Duration::minutes(1);
    state.content_access = Some(access_receipt(fresh.clone()));
    assert!(snapshot(&state).is_some());
    assert!(begin(&mut state).is_none());
    let response = snapshot(&state).unwrap().response.clone().unwrap();
    invalidate(&mut state);
    let read = begin(&mut state).unwrap().0;
    fresh.permitted_library_ids.clear();
    state.content_access = Some(access_receipt(fresh));
    assert!(snapshot(&state).is_none());
    install(&mut state, read, Ok(response));
    assert!(snapshot(&state).is_none());
    crate::common::messages::cross_domain::clear_cached_content(&mut state);
    state.content_access = Some(access_receipt(old));
    assert!(state.domains.ui.state.home_rows.layout.snapshot.is_none());
    assert!(snapshot(&state).is_none());
}

#[tokio::test]
async fn missing_and_empty_desktop_receipts_are_distinct_across_visits() {
    let mut state = fixture().await;
    state.windows.set(
        crate::domains::ui::windows::WindowKind::Main,
        iced::window::Id::unique(),
    );
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    assert!(begin(&mut state).is_none());
    assert!(desktop_measurement(&state).is_none());
    let empty = DesktopVisibility {
        context: desktop_visibility_context(&state).unwrap(),
        visible: vec![],
    };
    install_desktop_visibility(&mut state, empty.clone());
    assert!(desktop_measurement(&state).is_some_and(|items| items.is_empty()));
    state.domains.ui.state.view = ViewState::Player;
    assert!(begin(&mut state).is_none());
    state.domains.ui.state.view = ViewState::Library;
    assert!(begin(&mut state).is_none());
    install_desktop_visibility(&mut state, empty);
    assert!(desktop_measurement(&state).is_none());
    assert!(image_demands(&state).is_empty());
    assert!(snapshot(&state).is_some());
}

#[tokio::test]
async fn home_refresh_reuses_v2_then_explicit_retry_negotiates_after_downgrade()
{
    let original = Arc::new(std::sync::OnceLock::<HomeResponse>::new());
    let caps = original.clone();
    let legacy = original.clone();
    let (mut state,server)=fixture_transport(|wire|{
        original.set(wire.clone()).unwrap();
        wire.schema_version=2;
        wire.row_sources=Some(ferrex_core::domain::home::source_support(true));
    },vec![
        Box::new(|request| {
            assert!(request.starts_with(b"GET /api/v1/home?include_hidden=true&limit=20&sources_version=2&channel_resume_version=1 HTTP/1.1\r\n"));
            b"{}".to_vec()
        }),
        Box::new(move |request| {
            assert!(request.starts_with(b"GET /api/v1/native-capabilities HTTP/1.1\r\n"));
            serde_json::to_vec(&serde_json::json!({"status":"success","data":{
                "schema_version":1,"server_id":caps.get().unwrap().server_id,"home":{"version":1}
            }})).unwrap()
        }),
        Box::new(move |request| {
            assert!(request.starts_with(b"GET /api/v1/home?include_hidden=true&limit=20 HTTP/1.1\r\n"));
            serde_json::to_vec(&ApiResponse::success(legacy.get().unwrap().clone())).unwrap()
        }),
    ]).await;
    assert_eq!(snapshot(&state).unwrap().wire().schema_version, 2);
    invalidate(&mut state);
    let (read, request) = begin(&mut state).unwrap();
    assert!(state.api_service.read_home_layout(request).await.is_err());
    install(&mut state, read, Err(ReadFailure::Unavailable));
    assert_eq!(snapshot(&state).unwrap().wire().schema_version, 2);
    assert!(begin(&mut state).is_none(), "no automatic retry loop");
    invalidate(&mut state);
    let (read, request) = begin(&mut state).unwrap();
    let response = state.api_service.read_home_layout(request).await.unwrap();
    install(&mut state, read, Ok(response));
    assert_eq!(snapshot(&state).unwrap().wire().schema_version, 1);
    server.join().unwrap();
}

#[tokio::test]
async fn nearly_expired_home_is_replaced_only_under_a_newer_valid_grant() {
    use ferrex_player_api::testing::stubs::api::access_receipt;
    let (mut state, server) = fixture_before_home_read(
        |_| {},
        vec![],
        |state| {
            let mut short = state.content_access.as_deref().cloned().unwrap();
            short.expires_at =
                chrono::Utc::now() + chrono::Duration::seconds(45);
            state.content_access = Some(access_receipt(short));
        },
    )
    .await;
    server.join().unwrap();
    assert!(snapshot(&state).is_some());
    assert!(begin(&mut state).is_none(), "no new grant yet");
    let mut extended = state.content_access.as_deref().cloned().unwrap();
    extended.expires_at += chrono::Duration::minutes(30);
    state.content_access = Some(access_receipt(extended));
    let (read, _) =
        begin(&mut state).expect("obtain a replacement before expiry");
    assert!(snapshot(&state).is_some());
    assert!(begin(&mut state).is_none());
    install(&mut state, read, Err(ReadFailure::Unavailable));
    assert!(snapshot(&state).is_some());
    assert!(begin(&mut state).is_none(), "no retry loop");
}

#[tokio::test]
async fn home_refresh_left_mid_read_is_read_again_on_return() {
    let mut state = fixture().await;
    invalidate(&mut state);
    assert!(begin(&mut state).is_some(), "the invalidation reads");
    state.domains.ui.state.view = ViewState::MovieDetail {
        movie_id: MovieID(Uuid::from_u128(7)),
    };
    assert!(begin(&mut state).is_none(), "no Home read while away");
    state.domains.ui.state.view = ViewState::Library;
    assert!(
        begin(&mut state).is_some(),
        "the refresh dropped by leaving is issued again"
    );
}

#[tokio::test]
async fn login_progress_does_not_repeat_home_in_either_completion_order() {
    use crate::domains::auth::update_handlers::handle_watch_status_loaded;
    use ferrex_core::player_prelude::UserWatchState;

    let mut state = fixture().await;
    let response = snapshot(&state).unwrap().response.clone().unwrap();
    for watch_first in [true, false] {
        revoke(&mut state);
        state.domains.media.state.user_watch_state = None;
        let (read, _) = begin(&mut state).unwrap();
        if !watch_first {
            install(&mut state, read.clone(), Ok(response.clone()));
        }
        let mut progress = UserWatchState::new();
        let id = Uuid::new_v4();
        progress.completed.insert(id);
        drop(handle_watch_status_loaded(&mut state, Ok(progress)));
        assert!(
            state
                .domains
                .media
                .state
                .user_watch_state
                .as_ref()
                .unwrap()
                .completed
                .contains(&id)
        );
        if watch_first {
            install(&mut state, read, Ok(response.clone()));
        }
        assert!(snapshot(&state).is_some());
        assert!(begin(&mut state).is_none(), "one Home read per login");
        invalidate(&mut state);
        assert!(
            begin(&mut state).is_some(),
            "later server changes still refresh"
        );
    }
}

async fn layout_reply(task: Task<DomainMessage>) -> runtime::Message {
    use crate::domains::ui::{
        library_ui::LibraryUiMessage, messages::UiMessage,
    };
    let mut stream =
        iced_runtime::task::into_stream(task).expect("Home request");
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Library(LibraryUiMessage::HomeRows(
                message @ runtime::Message::LayoutLoaded(..),
            )),
        )) = action
        {
            return message;
        }
    }
    panic!("missing Home reply")
}

async fn queued_desktop_home() -> (Box<State>, DomainMessage) {
    let (mut state, server) =
        before_first_read(|_| {}, desktop, HomeServer::success).await;
    let reply = layout_reply(reconcile(&mut state)).await;
    server.join().unwrap();
    (state, runtime::message(reply))
}

#[tokio::test]
async fn desktop_home_first_reply_survives_a_successful_connection_recheck() {
    use crate::connection::{self, Stream, testing};
    use ferrex_player_api::api_client::StreamEnd;

    let (mut state, reply) = queued_desktop_home().await;
    let authority = state.connection.authority().unwrap().clone();
    let access = state.content_access.as_deref().unwrap().clone();
    // An unrelated event stream closes during startup. Its probe and
    // verification can finish before the first Home GET reaches the UI.
    let ended = connection::update(
        &mut state,
        connection::Message::StreamEnded {
            stream: Stream::MediaEvents,
            end: StreamEnd::Unreachable,
        },
    );
    drop(connection::settle(&mut state, ended));
    assert_eq!(testing::requested(&state), Some("probe"));
    drop(testing::answer_pending(
        &mut state,
        &authority.server,
        &authority.account,
        Ok(access.clone()),
    ));
    assert_eq!(state.connection.authority(), Some(&authority));
    // More checks of the same session must not start Home from scratch.
    drop(testing::reverify(&mut state, Ok(access)));
    assert!(
        begin(&mut state).is_none(),
        "the first read still owns the slot"
    );
    assert!(snapshot(&state).is_none());
    drop(crate::update::update(&mut state, reply));
    assert!(
        snapshot(&state).is_some(),
        "show the first authorized response"
    );
    assert_eq!(runtime::specs(&state)[0].total, 3);
    assert!(loading(&state), "one follow-up covers the rechecks");
    assert_eq!(home_controls(&state, &mut headless_renderer()), 3);
}

#[tokio::test]
async fn desktop_home_first_reply_cannot_cross_an_outage_or_library_change() {
    use crate::connection::testing;
    use ferrex_presentation::connection_lifecycle::ConnectionFailure;

    for outage in [false, true] {
        let (mut state, reply) = queued_desktop_home().await;
        let mut access = state.content_access.as_deref().unwrap().clone();
        if outage {
            drop(testing::reverify(
                &mut state,
                Err(ConnectionFailure::Network),
            ));
            assert!(!state.connection.network_actions());
            assert!(!loading(&state), "retire an interrupted request");
            assert!(begin(&mut state).is_none());
        } else {
            access.corpus_revision += 1;
        }
        drop(testing::reverify(&mut state, Ok(access)));
        assert!(state.connection.network_actions());
        let (replacement, _) = begin(&mut state).expect("read Home again now");
        drop(crate::update::update(&mut state, reply));
        assert!(snapshot(&state).is_none());
        assert_eq!(
            state
                .domains
                .ui
                .state
                .home_rows
                .layout
                .pending
                .as_ref()
                .unwrap()
                .request_id,
            replacement.request_id,
        );
    }
}

#[tokio::test]
async fn desktop_home_recovers_once_from_a_gateway_failure_at_either_get() {
    for capabilities in [false, true] {
        let (mut state, server) = before_first_read(
            |_| {},
            desktop,
            move |http| {
                if capabilities {
                    http.fail(
                        b"GET /api/v1/native-capabilities ",
                        "504 Gateway Timeout",
                    );
                } else {
                    http.capabilities();
                    http.fail(http.target, "502 Bad Gateway");
                }
                http.success();
            },
        )
        .await;
        let reply = layout_reply(reconcile(&mut state)).await;
        drop(runtime::update(&mut state, reply));
        assert!(snapshot(&state).is_none());
        assert!(
            state.domains.ui.state.home_rows.layout.error.is_none(),
            "recover without clicking Retry"
        );
        let next = layout_reply(reconcile(&mut state)).await;
        drop(runtime::update(&mut state, next));
        server.join().unwrap();
        assert_eq!(runtime::specs(&state)[0].total, 3);
        assert!(begin(&mut state).is_none());
    }
}

#[tokio::test]
async fn desktop_home_stops_after_a_second_gateway_failure_or_a_refusal() {
    for (status, attempts) in [("502 Bad Gateway", 2), ("403 Forbidden", 1)] {
        let (mut state, server) = before_first_read(
            |_| {},
            desktop,
            move |http| {
                for _ in 0..attempts {
                    http.capabilities();
                    http.fail(http.target, status);
                }
            },
        )
        .await;
        for _ in 0..attempts {
            let reply = layout_reply(reconcile(&mut state)).await;
            drop(runtime::update(&mut state, reply));
        }
        server.join().unwrap();
        assert!(snapshot(&state).is_none());
        assert!(state.domains.ui.state.home_rows.layout.error.is_some());
        assert!(begin(&mut state).is_none(), "wait for an explicit retry");
    }
}

#[tokio::test]
async fn desktop_home_gateway_retry_belongs_only_to_the_failed_visit() {
    let (mut state, server) = before_first_read(
        |_| {},
        desktop,
        |http| {
            http.capabilities();
            http.fail(http.target, "502 Bad Gateway");
            http.success();
        },
    )
    .await;
    let old = layout_reply(reconcile(&mut state)).await;
    runtime::start_visit(&mut state);
    let current = layout_reply(reconcile(&mut state)).await;
    server.join().unwrap();
    drop(runtime::update(&mut state, old));
    assert!(loading(&state));
    drop(runtime::update(&mut state, current));
    assert!(snapshot(&state).is_some());
    assert!(
        begin(&mut state).is_none(),
        "no extra refresh for the old visit"
    );
}

#[tokio::test]
async fn home_invalidations_during_a_read_coalesce_into_one_follow_up() {
    let mut state = fixture().await;
    invalidate(&mut state);
    let (first, _) = begin(&mut state).expect("the invalidation reads");
    invalidate(&mut state);
    invalidate(&mut state);
    assert!(begin(&mut state).is_none(), "the read in flight is kept");
    install(&mut state, first, Err(ReadFailure::Unavailable));
    let (trailing, _) =
        begin(&mut state).expect("one follow-up for the whole burst");
    assert!(begin(&mut state).is_none());
    install(&mut state, trailing, Err(ReadFailure::Unavailable));
    assert!(
        state.domains.ui.state.home_rows.layout.error.is_some(),
        "a failure nothing superseded is shown"
    );
    invalidate(&mut state);
    assert!(begin(&mut state).is_some());
    restart(&mut state);
    assert!(
        begin(&mut state).is_some(),
        "a restart does not wait for the read in flight"
    );
}

/// Six visible rows of forty supplied occurrences. Row 0 is Continue Watching
/// with admitted Play targets for the inline controls. The remaining rows
/// are ordinary collection rails with poster menus.
pub(crate) fn six_by_forty(wire: &mut HomeResponse) {
    use ferrex_core::api::types::discovery::DiscoveryPlaybackAction;
    let template = wire.rows[0].clone();
    wire.rows = (0..6u32)
        .map(|r| {
            let mut row = template.clone();
            row.row_key = format!("measured_row_{r}");
            row.title = format!("Measured row {r}");
            row.position = r;
            row.pinned = false;
            row.kind = if r == 0 {
                HomeRowKind::ContinueWatching
            } else {
                HomeRowKind::Collection
            };
            if r == 0 {
                row.collection_id = None;
            }
            row.items = (0..40u128)
                .map(|i| {
                    let id = Uuid::from_u128(10_000 + u128::from(r) * 100 + i);
                    let mut item = DiscoveryItem::new(
                        MediaID::Movie(MovieID(id)),
                        format!("Measured title {r}.{i}"),
                    );
                    item.poster_iid =
                        Some(Uuid::from_u128(20_000 + u128::from(r) * 100 + i));
                    item.backdrop_iid =
                        Some(Uuid::from_u128(30_000 + u128::from(r) * 100 + i));
                    if r == 0 {
                        item.playback = Some(DiscoveryPlaybackAction {
                            target_media_id: id,
                            target_media_type: DiscoveryMediaType::Movie,
                            hint: DiscoveryPlaybackHint::Play,
                        });
                    }
                    item
                })
                .collect();
            row
        })
        .collect();
}

pub(crate) fn headless_renderer() -> iced::Renderer {
    use iced::advanced::renderer::Headless;
    futures::executor::block_on(<iced::Renderer as Headless>::new(
        iced::Font::with_name("Fira Sans"),
        iced::Pixels(16.0),
        std::env::var("ICED_TEST_BACKEND").ok().as_deref(),
    ))
    .expect("headless renderer")
}

/// Build (view + layout) one interface and deliver `events` to it.
pub(crate) fn build_and_deliver(
    element: iced::Element<'_, crate::domains::ui::messages::UiMessage>,
    renderer: &mut iced::Renderer,
    size: iced::Size,
    cursor: iced::mouse::Cursor,
    events: &[iced::Event],
) -> Vec<crate::domains::ui::messages::UiMessage> {
    let mut ui = iced_runtime::UserInterface::build(
        element,
        size,
        iced_runtime::user_interface::Cache::default(),
        renderer,
    );
    let mut messages = Vec::new();
    if !events.is_empty() {
        let _ = ui.update(
            events,
            cursor,
            renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
    }
    messages
}

fn drain_images(state: &State) {
    while state.image_service.get_next_request().is_some() {}
}

fn timing_summary(name: &str, mut samples: Vec<Duration>) {
    samples.sort();
    let total: Duration = samples.iter().sum();
    let n = samples.len().max(1);
    println!(
        "home-rows-timing {name}: n={} median_us={} p90_us={} mean_us={} max_us={}",
        samples.len(),
        samples[n / 2].as_micros(),
        samples[(n * 9 / 10).min(n - 1)].as_micros(),
        (total / n as u32).as_micros(),
        samples[n - 1].as_micros(),
    );
}

/// Count real Details controls in the native tree, independently of the
/// retained layout and the last viewport report. A slot alone is not a card.
fn home_controls(state: &State, renderer: &mut iced::Renderer) -> usize {
    build_home(state, renderer).0
}

fn build_home<'a>(
    state: &'a State,
    renderer: &mut iced::Renderer,
) -> (
    usize,
    iced_runtime::UserInterface<
        'a,
        crate::domains::ui::messages::UiMessage,
        iced::Theme,
        iced::Renderer,
    >,
) {
    use iced::advanced::widget::Operation;
    struct Cards {
        expected: std::collections::HashSet<iced::widget::Id>,
        count: usize,
    }
    impl Operation for Cards {
        fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
            f(self);
        }
        fn custom(
            &mut self,
            id: Option<&iced::widget::Id>,
            _: iced::Rectangle,
            _: &mut dyn std::any::Any,
        ) {
            if id.is_some_and(|id| self.expected.contains(id)) {
                self.count += 1;
            }
        }
    }
    let mut ui = iced_runtime::UserInterface::build(
        crate::domains::ui::views::library::view_library(state),
        state.window_size,
        iced_runtime::user_interface::Cache::default(),
        renderer,
    );
    let snapshot = snapshot(state).expect("current Home");
    let expected = visible_rows(state)
        .flat_map(|row| snapshot.occurrences(row))
        .map(|(key, _)| {
            iced::widget::Id::from(format!(
                "desktop-home-details:{}",
                key.presentation_id()
            ))
        })
        .collect();
    let mut cards = Cards { expected, count: 0 };
    ui.operate(renderer, &mut cards);
    (cards.count, ui)
}

/// Cold, authorized desktop host through HTTP, admission, first layout,
/// viewport receipt and first image request. Supply a known local RGBA tile to
/// measure a populated card independently of an image server or disk cache.
#[tokio::test]
#[ignore = "explicit desktop Home first-window profile, requires a headless renderer"]
async fn home_rows_view_build_timing_cold() {
    use crate::domains::ui::{
        library_ui::LibraryUiMessage, messages::UiMessage, tabs::TabId,
        windows::WindowKind,
    };
    use std::time::Instant;
    let size = iced::Size::new(1920., 1080.);
    let mut renderer = headless_renderer();
    for run in 0..7 {
        let mut start = Instant::now();
        let (mut state, server) = fixture_before_home_read(
            |wire| {
                six_by_forty(wire);
                for row in &mut wire.rows {
                    row.items.truncate(20);
                }
            },
            vec![],
            |state| {
                state
                    .windows
                    .set(WindowKind::Main, iced::window::Id::unique());
                state.window_size = size;
                state.interface_mode = crate::state::InterfaceMode::Desktop;
                state.tab_manager.get_or_create_tab(TabId::Home);
                state.tab_manager.set_active_tab(TabId::Home);
                start = Instant::now();
            },
        )
        .await;
        let ms = || start.elapsed().as_secs_f64() * 1000.;
        let data = ms();
        assert_eq!(snapshot(&state).unwrap().wire().rows.len(), 6);
        let (first, mut ui) = build_home(&state, &mut renderer);
        let first_layout = ms();
        assert!(
            first > 0,
            "the first admitted layout must include the cards"
        );
        assert!(
            state.image_service.get_next_request().is_none(),
            "first layout cannot fetch unmeasured artwork"
        );
        // Deliver the receipt on the tree we just measured. Rebuilding
        // before RedrawRequested charges a second layout to image demand.
        let mut messages = Vec::new();
        let _ = ui.update(
            &[iced::Event::Window(iced::window::Event::RedrawRequested(
                Instant::now(),
            ))],
            iced::mouse::Cursor::Unavailable,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        drop(ui);
        for message in messages {
            if let UiMessage::Library(LibraryUiMessage::HomeRows(message)) =
                message
            {
                drop(runtime::update(&mut state, message));
            }
        }
        let visible = desktop_visible(&state).len();
        let request = state
            .image_service
            .get_next_request()
            .expect("first image demand");
        let art = ms();
        let bytes = 180 * 270 * 4;
        state.image_service.mark_loaded(
            &request,
            iced::widget::image::Handle::from_rgba(
                180,
                270,
                vec![128u8; bytes],
            ),
            bytes as u64,
        );
        let settled = home_controls(&state, &mut renderer);
        let populated = ms();
        assert!(
            settled > 0
                && visible > 0
                && state.image_service.is_loaded(&request)
        );
        println!(
            "FIRST_DISPLAY home_cold run={run} data_ms={data:.2} first_layout_ms={first_layout:.2} controls={first} first_art_request_ms={art:.2} local_tile_layout_ms={populated:.2} measured_controls={settled} visible={visible}"
        );
        server.join().unwrap();
    }
}

/// Exercise the real playback origin and return reducers. The player is
/// stopped without opening a stream. Delivery of a new Home read is withheld
/// until after measuring the first frame and its replacement artwork demand.
#[tokio::test]
#[ignore = "explicit Home return check, requires a headless renderer"]
async fn first_display_profile_home_playback_return() {
    use crate::domains::ui::{
        library_ui::{LibraryUiMessage, all_libraries},
        messages::UiMessage,
        playback_ui::{PlaybackMessage, origin, update_playback_ui},
        shell_ui::navigation,
        tabs::TabId,
        windows::WindowKind,
    };
    use ferrex_player_foundation::units::ByteSize;
    use std::time::Instant;
    let mut renderer = headless_renderer();
    for home in [false, true] {
        for evicted in [false, true] {
            let (mut state, server) = fixture_before_home_read(
                |wire| {
                    six_by_forty(wire);
                    for row in &mut wire.rows {
                        row.items.truncate(20);
                    }
                },
                vec![],
                |state| {
                    state
                        .windows
                        .set(WindowKind::Main, iced::window::Id::unique());
                    state.window_size = iced::Size::new(1920., 1080.);
                    state.interface_mode = crate::state::InterfaceMode::Desktop;
                    state.tab_manager.get_or_create_tab(TabId::Home);
                    state.tab_manager.set_active_tab(TabId::Home);
                    navigation::stack(state, &[ViewState::Library]);
                },
            )
            .await;
            server.join().unwrap();
            let measure = |state: &mut State, renderer: &mut iced::Renderer| {
                let (count, mut ui) = build_home(state, renderer);
                let mut messages = vec![];
                let _ = ui.update(
                    &[iced::Event::Window(
                        iced::window::Event::RedrawRequested(Instant::now()),
                    )],
                    iced::mouse::Cursor::Unavailable,
                    renderer,
                    &mut iced::advanced::clipboard::Null,
                    &mut messages,
                );
                drop(ui);
                for message in messages {
                    if let UiMessage::Library(LibraryUiMessage::HomeRows(
                        message,
                    )) = message
                    {
                        drop(runtime::update(state, message));
                    }
                }
                count
            };
            let before = measure(&mut state, &mut renderer);
            let requests = image_demands(&state);
            assert!(before > 0 && !requests.is_empty());
            drain_images(&state);
            for req in &requests {
                state.image_service.mark_loaded(
                    req,
                    iced::widget::image::Handle::from_rgba(1, 1, vec![127; 4]),
                    4,
                );
            }
            let original = visit(&state);
            origin::capture(&mut state);
            assert!(state.domains.ui.state.navigation.playing());
            let attempt =
                state.domains.player.state.begin_playback_attempt().unwrap();
            state.domains.ui.state.view = ViewState::Player;
            assert!(begin(&mut state).is_none());
            // Playback progress changes while the Home scene is inactive.
            all_libraries::invalidate(&mut state);
            let mut renewed = state.content_access.as_deref().cloned().unwrap();
            renewed.expires_at += chrono::Duration::seconds(10);
            state.content_access = Some(
                ferrex_player_api::testing::stubs::api::access_receipt(renewed),
            );
            if evicted {
                let budget = state.image_service.ram_max_bytes();
                state.image_service.set_ram_max_bytes(ByteSize::ZERO);
                state
                    .image_service
                    .set_ram_max_bytes(ByteSize::from_bytes(budget));
                assert!(
                    requests.iter().all(|r| !state.image_service.is_loaded(r))
                );
            }
            state.domains.player.state.reset();
            let start = Instant::now();
            drop(update_playback_ui(
                &mut state,
                PlaybackMessage::NavigateAfterPlayback { attempt, home },
            ));
            assert_eq!(state.domains.ui.state.scope, Scope::Home);
            assert!(matches!(state.domains.ui.state.view, ViewState::Library));
            drop(runtime::reconcile(&mut state));
            assert!(loading(&state));
            assert_eq!(original, visit(&state));
            let returned = measure(&mut state, &mut renderer);
            let elapsed = start.elapsed().as_secs_f64() * 1000.;
            assert!(returned >= before);
            let resident = requests
                .iter()
                .filter(|r| state.image_service.is_loaded(r))
                .count();
            let queued = requests
                .iter()
                .filter(|r| state.image_service.is_queued(r))
                .count();
            assert_eq!(resident + queued, requests.len());
            assert_eq!(resident, if evicted { 0 } else { requests.len() });
            println!(
                "FIRST_DISPLAY playback home={home} evicted={evicted} before={before} returned={returned} retained={resident} reissued={queued} layout_ms={elapsed:.2}"
            );
        }
    }
}

/// Before/after evidence for the Home row lane. Run in a release-like profile:
/// `cargo test --profile priority -p ferrex-player-ui home_rows_view_build_timing -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "timing evidence; requires a headless renderer"]
async fn home_rows_view_build_timing() {
    use crate::domains::ui::{
        tabs::{TabId, TabState},
        views::tenfoot::home::{
            LayoutFocusId, TenFootFocusId, TenFootHomeMessage,
            update_tenfoot_home, view_tenfoot_home,
        },
        windows::WindowKind,
    };
    const ITERATIONS: usize = 150;
    let size = iced::Size::new(1920.0, 1080.0);
    let mut renderer = headless_renderer();
    let redraw = [iced::Event::Window(iced::window::Event::RedrawRequested(
        std::time::Instant::now(),
    ))];

    // Ten-foot: the rows live inside `responsive`, so a layout pass is what
    // actually constructs cards; measure view + layout together.
    let mut tenfoot = fixture().await;
    tenfoot.window_size = size;
    mutate_projection(&mut tenfoot, six_by_forty);
    let focus = {
        let snapshot = snapshot(&tenfoot).unwrap();
        let row = &snapshot.wire().rows[1];
        snapshot.occurrences(row).nth(12).unwrap().0
    };
    let focus_visit = visit(&tenfoot);
    drop(update_tenfoot_home(
        &mut tenfoot,
        TenFootHomeMessage::Focus(TenFootFocusId::Layout(
            LayoutFocusId::Item {
                visit: focus_visit,
                occurrence: focus,
                menu: false,
            },
        )),
    ));
    let mut samples = Vec::with_capacity(ITERATIONS);
    for _ in 0..ITERATIONS + 5 {
        let start = std::time::Instant::now();
        let element = view_tenfoot_home(&tenfoot);
        drop(build_and_deliver(
            element,
            &mut renderer,
            size,
            iced::mouse::Cursor::Unavailable,
            &[],
        ));
        samples.push(start.elapsed());
        drain_images(&tenfoot);
    }
    samples.drain(..5);
    timing_summary("tenfoot_view_layout", samples);
    let mut samples = Vec::with_capacity(ITERATIONS);
    for _ in 0..ITERATIONS + 5 {
        let start = std::time::Instant::now();
        let demands = image_demands(&tenfoot);
        samples.push(start.elapsed());
        assert!(!demands.is_empty());
    }
    samples.drain(..5);
    timing_summary("tenfoot_image_demands", samples);

    // Desktop: an actual Main window/Home scene and a real installed viewport
    // receipt, so visible cards and the visibility observer are constructed.
    let mut desktop = fixture().await;
    desktop.window_size = size;
    desktop
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    desktop.interface_mode = crate::state::InterfaceMode::Desktop;
    desktop.tab_manager.set_active_tab(TabId::Home);
    desktop.tab_manager.get_or_create_tab(TabId::Home);
    if let Some(TabState::Home(home)) =
        desktop.tab_manager.get_tab_mut(TabId::Home)
    {
        home.focus.viewport_height = size.height;
    }
    assert!(begin(&mut desktop).is_none());
    mutate_projection(&mut desktop, six_by_forty);
    runtime::initialize(&mut desktop);
    assert!(desktop_visibility_context(&desktop).is_some());
    for message in build_and_deliver(
        crate::domains::ui::home_rows::view::content(&desktop),
        &mut renderer,
        size,
        iced::mouse::Cursor::Unavailable,
        &redraw,
    ) {
        if let crate::domains::ui::messages::UiMessage::Library(
            crate::domains::ui::library_ui::LibraryUiMessage::HomeRows(message),
        ) = message
        {
            drop(runtime::update(&mut desktop, message));
        }
    }
    let visible = desktop_visible(&desktop).len();
    assert!(visible > 0, "a real receipt admits visible cards");
    println!("home-rows-timing desktop_visible_cards={visible}");
    drain_images(&desktop);
    let mut samples = Vec::with_capacity(ITERATIONS);
    for _ in 0..ITERATIONS + 5 {
        let start = std::time::Instant::now();
        drop(crate::domains::ui::home_rows::view::content(&desktop));
        samples.push(start.elapsed());
        drain_images(&desktop);
    }
    samples.drain(..5);
    timing_summary("desktop_view_only", samples);
    let mut samples = Vec::with_capacity(ITERATIONS);
    for _ in 0..ITERATIONS + 5 {
        let start = std::time::Instant::now();
        drop(build_and_deliver(
            crate::domains::ui::home_rows::view::content(&desktop),
            &mut renderer,
            size,
            iced::mouse::Cursor::Unavailable,
            &[],
        ));
        samples.push(start.elapsed());
        drain_images(&desktop);
    }
    samples.drain(..5);
    timing_summary("desktop_view_layout", samples);
    // Pointer motion over a built interface: the observer's per-event cost.
    let moves = (0..ITERATIONS)
        .map(|i| {
            iced::Event::Mouse(iced::mouse::Event::CursorMoved {
                position: iced::Point::new(
                    200.0 + i as f32,
                    300.0 + (i % 7) as f32,
                ),
            })
        })
        .collect::<Vec<_>>();
    let mut ui = iced_runtime::UserInterface::build(
        crate::domains::ui::home_rows::view::content(&desktop),
        size,
        iced_runtime::user_interface::Cache::default(),
        &mut renderer,
    );
    let mut messages = Vec::new();
    let mut samples = Vec::with_capacity(ITERATIONS);
    for event in &moves {
        let iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) =
            event
        else {
            unreachable!()
        };
        let start = std::time::Instant::now();
        let _ = ui.update(
            std::slice::from_ref(event),
            iced::mouse::Cursor::Available(*position),
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        samples.push(start.elapsed());
    }
    timing_summary("desktop_cursor_moved_event", samples);
    drop(ui);

    // Warm resident handles isolate mounting a card from a network image load.
    let images = image_demands(&desktop);
    for request in &images {
        desktop.image_service.mark_loaded(
            request,
            iced::widget::image::Handle::from_rgba(1, 1, vec![128u8; 4]),
            4,
        );
    }
    let settled = home_controls(&desktop, &mut renderer);
    assert!(settled > 0);
    // Library metadata can be in flight when navigation returns to Home.
    // Verify the enclosing library view as well as the retained rows.
    desktop.loading = true;
    runtime::invalidate(&mut desktop);
    let refresh = home_controls(&desktop, &mut renderer);
    desktop.domains.ui.state.view = ViewState::Player;
    assert!(begin(&mut desktop).is_none());
    desktop.domains.ui.state.view = ViewState::Library;
    assert!(begin(&mut desktop).is_some());
    runtime::initialize(&mut desktop);
    let returning = home_controls(&desktop, &mut renderer);
    assert!(
        refresh >= settled && returning >= settled,
        "refresh and return must keep the visible controls mounted"
    );
    assert!(
        image_demands(&desktop).is_empty(),
        "the old visibility report must stay retired"
    );
    let retained = images
        .iter()
        .filter(|r| desktop.image_service.is_loaded(r))
        .count();
    assert_eq!(retained, images.len());
    println!(
        "FIRST_DISPLAY home_controls settled={settled} refresh={refresh} returning={returning} resident={retained}/{}",
        images.len()
    );
}

/// The two episodes of the series that Home resumes in these tests.
pub(crate) fn series_bundle()
-> ferrex_core::player_prelude::SeriesBundleResponse {
    use ferrex_core::player_prelude::{EpisodeID, Media, SeasonID, SeriesID};
    let series = SeriesID(Uuid::from_u128(20));
    let mut bundle =
        crate::domains::ui::search_surface::tests::nested_bundle_fixture(
            LibraryId(Uuid::from_u128(5)),
        );
    bundle.series_id = series;
    bundle.series.id = series;
    bundle.seasons[0].id = SeasonID(Uuid::from_u128(23));
    bundle.seasons[0].series_id = series;
    let Media::Episode(first) = episode_reference(20) else {
        unreachable!()
    };
    let mut second = (*first).clone();
    second.id = EpisodeID(Uuid::from_u128(24));
    second.episode_number = 2.into();
    second.file.id = Uuid::from_u128(240);
    second.file.media_id = MediaID::Episode(second.id);
    bundle.episodes = vec![*first, second];
    bundle
}

/// Answers the request for that series, or fails it when `found` is false.
pub(crate) fn series_route(found: bool) -> ResponseRoute {
    Box::new(move |request| {
        let line = String::from_utf8_lossy(&request)
            .lines()
            .next()
            .unwrap()
            .to_owned();
        let (library, series) = (Uuid::from_u128(5), Uuid::from_u128(20));
        assert!(
            line.starts_with("GET ")
                && line
                    .contains(&format!("/{library}/series-bundles/{series} ")),
            "the player asks for its series, not {line}"
        );
        if found {
            rkyv::to_bytes::<rkyv::rancor::Error>(&series_bundle())
                .unwrap()
                .to_vec()
        } else {
            b"not a series".to_vec()
        }
    })
}

/// Resuming from Home on the desktop, up to the point where the player reports
/// the episode as playing. No decoder runs.
async fn resumed_from_home(
    routes: Vec<ResponseRoute>,
) -> (Box<State>, std::thread::JoinHandle<()>, u64) {
    use crate::domains::ui::{
        shell_ui::navigation, tabs::TabId, windows::WindowKind,
    };
    use ferrex_core::{
        api::types::discovery::{DiscoveryWatchState, DiscoveryWatchSummary},
        player_prelude::EpisodeID,
    };
    let episode = MediaID::Episode(EpisodeID(Uuid::from_u128(21)));
    let mut all = vec![reference_route(episode, episode_reference(20))];
    all.extend(routes);
    let (mut state, server) = fixture_before_home_read(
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
        all,
        |state| {
            state
                .windows
                .set(WindowKind::Main, iced::window::Id::unique());
            state.window_size = iced::Size::new(1920., 1080.);
            state.interface_mode = crate::state::InterfaceMode::Desktop;
            state.tab_manager.get_or_create_tab(TabId::Home);
            state.tab_manager.set_active_tab(TabId::Home);
            navigation::stack(state, &[ViewState::Library]);
        },
    )
    .await;
    let key = snapshot(&state)
        .unwrap()
        .occurrences(&snapshot(&state).unwrap().wire().rows[0])
        .nth(2)
        .unwrap()
        .0;
    let here = visit(&state);
    let click = actions::poster_action(&state, here, &key, Action::Play)
        .expect("Home offers Play");
    let task = crate::domains::ui::update::update_ui(&mut state, click).task;
    drop(finish_hydration(&mut state, task).await);
    assert!(state.domains.ui.state.navigation.playing());
    state.domains.player.state.current_media_id = Some(episode);
    state.domains.ui.state.view = ViewState::Player;
    crate::domains::player::queue::refresh(&mut state);
    let attempt = state.domains.player.state.playback_attempt;
    (state, server, attempt)
}

/// Runs the loader until its request is answered and the answer is applied.
async fn load_series(state: &mut State) {
    use crate::domains::library::series;
    let task = series::reconcile(state);
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    let Some(iced_runtime::Action::Output(DomainMessage::LibrarySeries(
        answer @ series::Message::Loaded { .. },
    ))) = stream.next().await
    else {
        panic!("the player asks for the series of what it plays")
    };
    drop(series::update(state, answer));
}

fn end_of_episode(state: &mut State, attempt: u64) {
    use crate::domains::ui::playback_ui::{
        PlaybackMessage, update_playback_ui,
    };
    state.domains.player.state.current_media_id = None;
    state.domains.player.state.last_finished_attempt = Some(attempt);
    drop(update_playback_ui(
        state,
        PlaybackMessage::NavigateAfterPlayback {
            attempt,
            home: false,
        },
    ));
}

#[tokio::test]
async fn an_episode_resumed_from_home_gets_its_neighbours_beside_the_picture() {
    use ferrex_core::player_prelude::{EpisodeID, SeriesID};
    use ferrex_player_playback::state::SeriesEpisodes;
    use ferrex_presentation::queue::QueueSource;
    let (mut state, server, attempt) =
        resumed_from_home(vec![series_route(true)]).await;
    let player = &state.domains.player.state;
    let queue = player.queue.as_ref().unwrap();
    assert_eq!(queue.facts.source, QueueSource::Series, "never a film");
    assert!(!queue.can_next && !queue.can_previous);
    assert_eq!(player.series_episodes, SeriesEpisodes::Loading);

    // The arrival alone brings the arrows, with no input to the player.
    load_series(&mut state).await;
    server.join().unwrap();
    let player = &state.domains.player.state;
    let queue = player.queue.as_ref().unwrap();
    assert!(queue.can_next && !queue.can_previous);
    assert_eq!(player.series_episodes, SeriesEpisodes::Known);
    let next = queue.facts.next.as_ref().unwrap().media_id.unwrap();
    assert_eq!(EpisodeID(next.0), EpisodeID(Uuid::from_u128(24)));

    end_of_episode(&mut state, attempt);
    let series_id = SeriesID(Uuid::from_u128(20));
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::SeriesDetail { series_id: shown } if shown == series_id
    ));
    let repo = &state.domains.ui.state.repo_accessor;
    assert!(repo.get_series_yoke(&MediaID::Series(series_id)).is_ok());
}

#[tokio::test]
async fn an_episode_whose_series_never_arrives_returns_to_where_it_began() {
    use crate::domains::library::series::{self, SeriesStatus};
    use ferrex_core::player_prelude::{EpisodeID, SeriesID};
    use ferrex_player_playback::{
        messages::PlayerMessage, state::SeriesEpisodes,
    };
    let (mut state, server, attempt) =
        resumed_from_home(vec![series_route(false), series_route(false)]).await;
    load_series(&mut state).await;
    let series_id = SeriesID(Uuid::from_u128(20));
    assert_eq!(series::status(&state, series_id), SeriesStatus::Failed);
    let player = &state.domains.player.state;
    assert_eq!(player.series_episodes, SeriesEpisodes::Failed);
    assert!(player.queue.as_ref().is_some_and(|queue| !queue.can_next));

    // The end asks once more, without waiting out the pause between attempts.
    let episode = EpisodeID(Uuid::from_u128(21));
    drop(series::update(
        &mut state,
        series::Message::Ended { episode, attempt },
    ));
    load_series(&mut state).await;
    server.join().unwrap();
    assert!(series::unknown_end(&state).is_none());
    let task = series::reconcile(&mut state);
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    assert!(matches!(
        stream.next().await,
        Some(iced_runtime::Action::Output(DomainMessage::Player(
            PlayerMessage::EndOfStream
        )))
    ));
    assert_eq!(series::unknown_end(&state), Some(episode));

    end_of_episode(&mut state, attempt);
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    assert_eq!(state.domains.ui.state.scope, Scope::Home);
}
