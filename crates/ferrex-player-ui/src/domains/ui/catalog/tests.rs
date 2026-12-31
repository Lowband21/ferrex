//! Opt-in loopback exercise. The server fixture owns both users and generated
//! media. Drive rendered controls, the live API and the same in-process mpv
//! session as desktop, substituting only the output devices.
use super::*;
use crate::domains::ui::{
    interaction_ui::InteractionMessage,
    settings_ui::SettingsUiMessage,
    shell_ui::{Destination, UiShellMessage, destinations},
};
use crate::{
    domains::player::{messages::PlayerMessage, update::update_player},
    testing::connection as fixture,
};
use ferrex_core::player_prelude::{AuthToken, User};
use ferrex_player_playback::contract::PlaybackState;
use futures::StreamExt;
use std::collections::VecDeque;

async fn signed_in(endpoint: &str, id: &str, token: &str) -> State {
    let mut state = State::new(endpoint.to_owned());
    let id = Uuid::parse_str(id).unwrap();
    let api = state.companion_api.clone();
    api.set_token(Some(AuthToken {
        access_token: token.into(),
        refresh_token: String::new(),
        expires_in: 900,
        session_id: None,
        device_session_id: None,
        user_id: Some(id),
        scope: Default::default(),
    }))
    .await;
    let verified = api
        .verify_content_access(Uuid::new_v4().simple().to_string())
        .await
        .unwrap();
    assert_eq!(verified.snapshot.account_id, id);
    let now = chrono::Utc::now();
    let user = User {
        id,
        username: "catalog".into(),
        display_name: "Catalog".into(),
        avatar_url: None,
        created_at: now,
        updated_at: now,
        last_login: None,
        is_active: true,
        email: None,
        preferences: Default::default(),
    };
    let permissions = state.api_service.fetch_my_permissions().await.unwrap();
    use crate::domains::auth::types::{AuthenticationFlow, AuthenticationMode};
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.user_permissions = Some(permissions.clone());
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user: user.clone(),
        mode: AuthenticationMode::Online,
    };
    drop(fixture::install_session(
        &mut state,
        user,
        permissions,
        verified.snapshot,
    ));
    assert!(state.content_access.is_some());
    state.domains.ui.state.view = ViewState::Library;
    assert!(
        state.companion_api.catalog_connection(id).is_ok(),
        "verified catalog connection required"
    );
    state.window_size = iced::Size::new(1320., 960.);
    assert!(libraries(&state).next().is_none());
    drive(&mut state, Task::none()).await;
    state
}

async fn client(endpoint: &str, id: &str, token: &str) -> State {
    let state = signed_in(endpoint, id, token).await;
    assert!(surface(&state).session.is_some());
    state
}

async fn drive(state: &mut State, task: Task<DomainMessage>) {
    let mut queue = VecDeque::from([task, synchronize(state)]);
    while let Some(task) = queue.pop_front() {
        let Some(mut stream) = iced_runtime::task::into_stream(task) else {
            continue;
        };
        while let Some(response) = stream.next().await {
            let iced_runtime::Action::Output(message) = response else {
                continue;
            };
            let task = match message {
                DomainMessage::Ui(
                    input @ (UiMessage::Catalog(_)
                    | UiMessage::Shell(_)
                    | UiMessage::Settings(_)
                    | UiMessage::Library(_)),
                ) => crate::domains::ui::update::update_ui(state, input).task,
                DomainMessage::Remote(input) => {
                    crate::remote::update(state, input)
                }
                DomainMessage::Player(input) => {
                    // As in the root update, the group reads the terminal
                    // generation before the decoder is reset.
                    let end = crate::remote::party::terminal(state, &input);
                    Task::batch([end, update_player(state, input).task])
                }
                DomainMessage::LibraryStartup(input) => {
                    crate::domains::library::startup::update(state, input)
                }
                DomainMessage::Connection(
                    crate::connection::Message::AccessStale { .. },
                ) => {
                    let verified = state
                        .companion_api
                        .verify_content_access(
                            Uuid::new_v4().simple().to_string(),
                        )
                        .await
                        .unwrap();
                    drop(fixture::reverify(state, Ok(verified.snapshot)));
                    Task::none()
                }
                DomainMessage::Ui(UiMessage::Playback(input)) => {
                    crate::domains::ui::playback_ui::update_playback_ui(
                        state, input,
                    )
                    .task
                }
                _ => continue,
            };
            queue.push_back(task);
            queue.push_back(synchronize(state));
        }
    }
}
/// Exercise ordinary startup from a cold login, with no preloaded repository.
/// The catalog is already usable while this separate list and metadata load.
async fn load_ordinary(state: &mut State) {
    use crate::domains::library::startup;
    let task = startup::reconcile(state);
    drive(state, task).await;
    assert!(
        viewing::ready(state),
        "ordinary library load failed: {:?}",
        startup::error(state)
    );
}

async fn send(state: &mut State, input: Message) {
    let task =
        crate::domains::ui::update::update_ui(state, UiMessage::Catalog(input))
            .task;
    drive(state, task).await
}
fn surface(state: &State) -> &Surface {
    state.catalog.surface.as_ref().expect("catalog visit")
}
async fn dispatch(state: &mut State, input: UiMessage) {
    let task = crate::domains::ui::update::update_ui(state, input).task;
    drive(state, task).await;
}

/// What pressing a word sends, or a control with an ID that has a dash.
fn press(state: &State, label: &str) -> UiMessage {
    use crate::domains::ui::{
        library_ui::LibraryUiMessage, views::browse_controls,
    };
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        state.window_size,
        crate::view::view(state, iced::window::Id::unique()),
    );
    let found = if label.contains('-') {
        ui.click(iced_test::selector::id(label.to_owned()))
            .map(|_| ())
    } else {
        ui.click(label).map(|_| ())
    };
    found.unwrap_or_else(|_| {
        panic!(
            "missing {label}, page state {:?}",
            state.catalog.surface.as_ref().map(|s| (
                &s.notice,
                s.busy,
                s.folders.len(),
                s.sources.len()
            ))
        )
    });
    ui.into_messages()
        .find_map(|message| match message {
            DomainMessage::Ui(UiMessage::Library(
                LibraryUiMessage::BrowseControls(
                    browse_controls::Message::Measured(_),
                ),
            )) => None,
            DomainMessage::Ui(
                input @ (UiMessage::Settings(_)
                | UiMessage::Catalog(_)
                | UiMessage::Library(_)
                | UiMessage::Interaction(
                    InteractionMessage::DetailMenu(_)
                    | InteractionMessage::DetailMenuSelected(_),
                )),
            ) => Some(input),
            _ => None,
        })
        .unwrap_or_else(|| panic!("disabled {label}"))
}

async fn click(state: &mut State, label: &str) {
    eprintln!("Library control {label}");
    let input = press(state, label);
    dispatch(state, input).await;
}

async fn settings(state: &mut State) {
    state.domains.settings.current_section = SettingsSection::PersonalVideos;
    dispatch(state, SettingsUiMessage::ShowSettings.into()).await;
    assert!(on_page(state));
    assert!(surface(state).page.is_none());
    assert!(surface(state).detail.is_none());
}

async fn browse(state: &mut State) {
    dispatch(
        state,
        UiShellMessage::SelectDestination(Destination::BrowseAll).into(),
    )
    .await;
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    let personal: Vec<_> = destinations::browse_libraries(state)
        .filter(|row| row.personal)
        .collect();
    assert_eq!(personal.len(), 1);
    assert_eq!(personal[0].name, "Personal Videos");
    if !visible(state) {
        assert!(destinations::awaiting_choice(state));
        assert!(surface(state).page.is_none());
    }
    click(state, "browse-library-open").await;
    click(state, "browse-library-option-0").await;
    assert!(visible(state));
    assert_eq!(surface(state).page.as_ref().unwrap().titles.len(), 1);
    assert!(
        state
            .domains
            .ui
            .state
            .library_surfaces
            .browse_library
            .is_none()
    );
}

/// A mixed account uses its ordinary tab on entry. A late private
/// Details action must not reopen that library after switching back.
async fn switch_libraries(state: &mut State) {
    let (ordinary, private) = {
        let mut options = destinations::browse_libraries(state);
        let ordinary = options.find(|row| !row.personal).unwrap().id;
        let private = options.find(|row| row.personal).unwrap().id;
        assert!(!options.any(|row| row.personal));
        (ordinary, private)
    };
    assert!(surface(state).page.is_none());
    let select =
        |id| UiShellMessage::SelectDestination(Destination::Browse(id)).into();
    dispatch(state, select(ordinary)).await;
    let regular = state.tab_manager.active_tab_id();
    assert_eq!(state.domains.ui.state.scope, Scope::Library(ordinary));
    dispatch(state, select(private)).await;
    assert!(visible(state));
    assert_eq!(state.tab_manager.active_tab_id(), regular);
    assert_eq!(
        state.domains.ui.state.library_surfaces.browse_library,
        Some(ordinary)
    );
    let open = press(state, "Lake");
    dispatch(state, select(ordinary)).await;
    dispatch(state, open).await;
    assert!(!visible(state));
    assert_eq!(state.domains.ui.state.scope, Scope::Library(ordinary));
    assert!(surface(state).page.is_none() && surface(state).covers.is_empty());
    assert!(surface(state).detail.is_none() && state.catalog.pending.is_none());
}

async fn television(state: &mut State) {
    use crate::{
        common::focus::SpatialAction,
        domains::ui::{
            shell_ui::tenfoot,
            views::tenfoot::{browse, components::navigation as nav},
        },
        state::InterfaceMode,
    };
    state.interface_mode = InterfaceMode::TenFoot;
    dispatch(
        state,
        UiShellMessage::SelectDestination(Destination::BrowseAll).into(),
    )
    .await;
    assert!(surface(state).page.is_none());
    state.domains.ui.state.tenfoot_shell.header_focus = None;
    let picker = nav::key("browse-controls", "library", "activate");
    drop(nav::prepare(state));
    let choices = browse::scene(state);
    assert!(choices.targets.iter().any(|row| row.node.id == picker));
    assert!(state.domains.ui.state.tenfoot_library.focus.focus(picker));
    let activate = || {
        UiShellMessage::TenFoot(tenfoot::Message::Input(
            SpatialAction::Activate,
        ))
        .into()
    };
    dispatch(state, activate()).await;
    assert!(state.domains.ui.state.tenfoot_shell.browse_library_picker);
    drop(nav::prepare(state));
    let options = browse::scene(state);
    assert_eq!(options.targets.len(), 1);
    assert!(
        state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focus(options.targets[0].node.id.clone())
    );
    dispatch(state, activate()).await;
    assert!(visible(state));
    drop(nav::prepare(state));
    let target = browse::scene(state)
        .targets
        .into_iter()
        .find(|row| row.node.id.region == "browse-video")
        .unwrap();
    assert!(
        state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focus(target.node.id)
    );
    dispatch(state, activate()).await;
    assert_eq!(
        surface(state).detail.as_ref().unwrap().summary.title,
        "Lake"
    );
    drop(nav::prepare(state));
    let play = browse::scene(state)
        .targets
        .into_iter()
        .find(|row| row.node.id.entity == "play")
        .unwrap();
    assert!(
        state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focus(play.node.id)
    );
    dispatch(state, activate()).await;
}

/// Drive the existing source and rendition adapters directly. Movies and
/// series already belong to the ordinary index. A second picker would
/// duplicate them. Audio uses the ordinary library picker.
async fn adapter(state: &mut State, name: &str) {
    let library = surface(state)
        .folders
        .iter()
        .find(|l| l.name == name)
        .unwrap()
        .id
        .clone();
    assert!(!libraries(state).any(|(_, f)| f.id == library));
    let id = LibraryId(Uuid::parse_str(&library).unwrap());
    state.domains.ui.state.view = ViewState::Library;
    state.domains.ui.state.scope = Scope::Library(id);
    state.domains.ui.state.current_library_id = Some(id);
    let s = state.catalog.surface.as_mut().unwrap();
    s.reset();
    let task = s.visit(CatalogRoute::Titles { library }).unwrap();
    drive(state, task).await;
}

async fn control(state: &mut State, input: PlayerMessage) {
    let task = update_player(state, input).task;
    drive(state, task).await;
}
async fn advance(state: &mut State, video: bool, until_ms: u64) {
    let timeout = Instant::now();
    loop {
        control(state, PlayerMessage::PlaybackEventsReady).await;
        if sequence::display(state).is_some() {
            send(state, Message::ListeningFrame).await;
        }
        send(state, Message::Tick).await;
        let snapshot = state
            .domains
            .player
            .state
            .playback_snapshot()
            .expect("decoder running");
        if snapshot.state == PlaybackState::Playing
            && snapshot.position.as_millis() >= u128::from(until_ms)
        {
            assert_eq!(snapshot.video.is_some(), video);
            if !video && surface(state).sequence.spectrum {
                let levels = state
                    .domains
                    .player
                    .state
                    .video_opt
                    .as_ref()
                    .unwrap()
                    .spectrum()
                    .expect("audio-only spectrum");
                assert_eq!(levels.len(), 24);
                assert!(levels.iter().all(|n| (0.0..=1.0).contains(n)));
                if surface(state).detail.as_ref().unwrap().summary.title
                    != "Quiet"
                {
                    let (peak, value) = levels
                        .iter()
                        .enumerate()
                        .max_by(|a, b| a.1.total_cmp(b.1))
                        .unwrap();
                    assert!(
                        (8..=10).contains(&peak) && *value > 0.5,
                        "missing 440 Hz tone: {levels:?}"
                    );
                    eprintln!("Calibration energy on band {peak}");
                }
            }
            assert!(!snapshot.tracks.audio.is_empty());
            assert!(snapshot.first_playing_position.is_some());
            assert!(state.domains.player.state.current_media_id.is_none());
            let diagnostic =
                format!("{:?}", state.domains.player.state.current_source);
            assert!(!diagnostic.contains(
                &surface(state).detail.as_ref().unwrap().summary.title
            ));
            let item = remote_item(state).unwrap();
            assert_ne!(
                item.id.to_string(),
                surface(state).detail.as_ref().unwrap().summary.target.item
            );
            assert_eq!(
                item.kind,
                if video {
                    ferrex_remote_core::wire::Kind::Video
                } else {
                    ferrex_remote_core::wire::Kind::Audio
                }
            );
            eprintln!(
                "Embedded mpv advanced {} to {} ms",
                if video { "video" } else { "audio only" },
                snapshot.position.as_millis()
            );
            break;
        }
        assert!(
            timeout.elapsed() < Duration::from_secs(20),
            "playback stalled in {:?}",
            snapshot.state
        );
        let interval = match sequence::display(state) {
            Some(sequence::Display::Lyrics) => 40,
            Some(sequence::Display::Spectrum) => 33,
            None => 80,
        };
        tokio::time::sleep(Duration::from_millis(interval)).await;
    }
}

async fn stop(state: &mut State) {
    control(state, PlayerMessage::Pause).await;
    control(state, PlayerMessage::NavigateBack).await;
    assert!(
        visible(state),
        "player did not return to the selected library"
    );
    assert!(
        surface(state).detail.is_some(),
        "lost detail on playback return"
    );
    assert!(
        state.catalog.pending.is_none(),
        "final position still pending"
    );
}

fn cover(state: &State) -> (CatalogTarget, String) {
    let s = surface(state);
    let title = &s.detail.as_ref().unwrap().summary;
    let path = title.cover_path.clone().unwrap();
    assert!(s.covers.contains_key(&path));
    (title.target.clone(), path)
}

fn displayed_cover(state: &State) -> (u32, u32) {
    let (_, path) = cover(state);
    let image::Handle::Bytes(_, bytes) = &surface(state).covers[&path] else {
        panic!("catalog cover must use the account's memory buffer")
    };
    let image =
        ::image::load_from_memory(bytes).expect("decodable catalog cover");
    (image.width(), image.height())
}

/// Opening the same installation without the service must leave only the
/// indexed library choices, even after an owner used it on an earlier run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "driven by the server's desktop_client_catalog_trial"]
async fn inactive_personal_libraries() {
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).unwrap();
    let values = input.split_whitespace().collect::<Vec<_>>();
    let &[endpoint, owner, token] = values.as_slice() else {
        panic!("test server required")
    };
    assert!(endpoint.starts_with("http://127.0.0.1:"));
    let mut state = signed_in(endpoint, owner, token).await;
    assert!(surface(&state).session.is_none());
    let rejected = surface(&state).id;
    load_ordinary(&mut state).await;
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::BrowseAll).into(),
    )
    .await;
    assert!(!visible(&state));
    let choices: Vec<_> = destinations::browse_libraries(&state).collect();
    assert!(choices.iter().any(|row| row.name == "Offline films"));
    assert!(choices.iter().any(|row| row.name == "Offline TV"));
    assert!(
        choices
            .iter()
            .all(|row| !row.personal && row.name != "Personal Videos")
    );
    assert!(!has_page(&state));
    settings(&mut state).await;
    // A stale event cannot ask for a new library either.
    let new = Message::Click(surface(&state).token(), Action::New);
    send(&mut state, new).await;
    assert!(!can_create(&state) && !surface(&state).creating());
    assert_eq!(surface(&state).id, rejected);
    assert!(surface(&state).session.is_none() && !surface(&state).busy);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "driven by the server's desktop_client_catalog_trial"]
async fn desktop_client_catalog_trial() {
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).unwrap();
    let values = input.split_whitespace().collect::<Vec<_>>();
    let &[endpoint, owner, token, other, viewer, independent] =
        values.as_slice()
    else {
        panic!("test server required")
    };
    assert!(endpoint.starts_with("http://127.0.0.1:"));
    let mut state = client(endpoint, owner, token).await;
    assert!(!visible(&state) && libraries(&state).next().is_none());
    settings(&mut state).await;
    click(&mut state, "Add videos").await;
    assert_eq!(surface(&state).sources[0].name, "Family");
    let name = Action::Name("Personal Videos".into());
    let name = Message::Click(surface(&state).token(), name);
    send(&mut state, name).await;
    click(&mut state, "personal-choose:Family").await;
    assert_eq!(surface(&state).roots, ["Family"]);
    assert!(can_submit(&state));
    click(&mut state, "personal-add-chosen").await;
    assert!(!surface(&state).creating());
    assert!(!visible(&state) && own(&state).count() == 1);
    assert!(surface(&state).page.is_none());
    // The first search began by itself.
    browse(&mut state).await;
    click(&mut state, "Lake").await;
    let (target, old) = cover(&state);
    assert_eq!(displayed_cover(&state), (48, 64));
    let stale = press(&state, "Play / resume");
    // Recovery in the ordinary player can claim this output after the
    // control was rendered. Do not reset it or mint a private session.
    state.domains.player.state.ordinary_recovery_pending = true;
    dispatch(&mut state, stale.clone()).await;
    assert!(state.domains.player.state.ordinary_recovery_pending);
    assert!(state.catalog.pending.is_none());
    state.domains.player.state.ordinary_recovery_pending = false;
    click(&mut state, "From start").await;
    advance(&mut state, true, 3300).await;
    stop(&mut state).await;
    let watch = Instant::now();
    loop {
        surface_mut_for_tick(&mut state);
        send(&mut state, Message::Tick).await;
        let (after, path) = cover(&state);
        assert_eq!(after, target);
        if path != old {
            break;
        }
        assert!(
            watch.elapsed() < Duration::from_secs(40),
            "watcher failed to publish replacement"
        );
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    let updated = cover(&state);
    assert_eq!(displayed_cover(&state), (72, 64));
    let observations = std::path::PathBuf::from(
        std::env::var_os("FERREX_CATALOG_OBSERVATIONS").unwrap(),
    );
    std::fs::File::create_new(observations.join("watcher")).unwrap();
    let ready = Instant::now();
    while !observations.join("rescan").exists() {
        assert!(ready.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    click(&mut state, "Back").await;
    settings(&mut state).await;
    click(&mut state, "Personal Videos").await;
    click(&mut state, "personal-scan").await;
    browse(&mut state).await;
    click(&mut state, "Lake").await;
    let rescanned = cover(&state);
    assert_eq!(rescanned.0, updated.0);
    assert_ne!(rescanned.1, updated.1);
    assert_eq!(displayed_cover(&state), (84, 64));
    dispatch(&mut state, stale).await;
    assert!(state.catalog.pending.is_none());
    let mut second = client(endpoint, owner, independent).await;
    television(&mut second).await;
    let resume = second
        .catalog
        .pending
        .as_ref()
        .unwrap()
        .active
        .as_ref()
        .unwrap()
        .playback
        .resume_ms
        .unwrap();
    assert!(resume >= 1500);
    advance(&mut second, true, resume + 500).await;
    stop(&mut second).await;
    let mut guest = client(endpoint, other, viewer).await;
    assert!(
        surface(&guest)
            .folders
            .iter()
            .all(|f| f.id != target.library)
    );
    click(&mut state, "Back").await;
    settings(&mut state).await;
    click(&mut state, "Personal Videos").await;
    let share = format!("personal-share:{}", Uuid::parse_str(other).unwrap());
    click(&mut state, &share).await;
    guest = client(endpoint, other, viewer).await;
    assert!(surface(&guest).controls.owned.is_empty());
    let private = libraries(&guest).next().unwrap().0;
    browse(&mut guest).await;
    assert!(!has_page(&guest));
    click(&mut guest, "Lake").await;
    click(&mut guest, "Play / resume").await;
    assert!(
        guest
            .catalog
            .pending
            .as_ref()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .playback
            .resume_ms
            .is_none()
    );
    advance(&mut guest, true, 600).await;
    paired_controls(&mut guest).await;
    click(&mut state, &share).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    send(&mut guest, Message::Tick).await;
    assert!(guest.domains.player.state.video_opt.is_none());
    assert!(
        crate::remote::test_renderer_report(&guest, Uuid::nil())
            .0
            .session
            .is_none()
    );
    assert!(!visible(&guest) && guest.catalog.pending.is_none());
    assert!(libraries(&guest).next().is_none());
    assert_ne!(guest.domains.ui.state.scope, Scope::Library(private));
    // A stale menu activation cannot turn a withdrawn ID into a film tab.
    dispatch(
        &mut guest,
        UiShellMessage::SelectDestination(Destination::Browse(private)).into(),
    )
    .await;
    assert_ne!(guest.domains.ui.state.scope, Scope::Library(private));
    assert_ne!(
        guest.domains.ui.state.library_surfaces.browse_library,
        Some(private)
    );
    click(&mut state, "Personal Videos").await;
    // Same-title movie and series share their raw UUID. Follow the
    // regular detail handoff for each kind, including the ordered TV path.
    let mut films = client(endpoint, owner, independent).await;
    adapter(&mut films, "Offline films").await;
    click(&mut films, "Alpha").await;
    let film = &surface(&films).detail.as_ref().unwrap().summary;
    assert_eq!(film.kind, "film.movie");
    let film_id = film.target.item.clone();
    assert!(!viewing::ready(&films));
    let early = Message::Click(surface(&films).token(), Action::Viewing);
    send(&mut films, early).await;
    assert!(!surface(&films).busy && films.catalog.pending.is_none());
    load_ordinary(&mut films).await;
    click(&mut films, "Full details").await;
    assert!(
        !visible(&films),
        "movie handoff failed: {:?}",
        surface(&films).notice
    );
    assert!(
        matches!(films.domains.ui.state.view, ViewState::MovieDetail { movie_id } if movie_id.0.to_string() == film_id)
    );
    let mut tv = client(endpoint, owner, independent).await;
    load_ordinary(&mut tv).await;
    switch_libraries(&mut tv).await;
    adapter(&mut tv, "Offline TV").await;
    click(&mut tv, "Alpha").await;
    let series = &surface(&tv).detail.as_ref().unwrap().summary;
    assert_eq!(series.kind, "tv.series");
    assert_eq!(series.target.item, film_id);
    click(&mut tv, "Browse seasons").await;
    click(&mut tv, "Season 1").await;
    click(&mut tv, "Browse episodes").await;
    click(&mut tv, "Opening").await;
    let episode = &surface(&tv).detail.as_ref().unwrap().summary;
    assert_eq!(episode.kind, "tv.episode");
    let episode_id = episode.target.item.clone();
    click(&mut tv, "Full details").await;
    assert!(
        !visible(&tv),
        "episode handoff failed: {:?}",
        surface(&tv).notice
    );
    assert!(
        matches!(tv.domains.ui.state.view, ViewState::EpisodeDetail { episode_id: id } if id.0.to_string() == episode_id)
    );

    let late = press(&state, "Play / resume");
    fixture::unbind(&mut state);
    dispatch(&mut state, late).await;
    assert!(state.catalog.surface.is_none() && state.catalog.pending.is_none());
}
fn surface_mut_for_tick(state: &mut State) {
    state.catalog.surface.as_mut().unwrap().last_check =
        Instant::now() - CHECK_EVERY;
}

/// Send paired controls over the same wire reducer as a connected phone.
/// Wait for a measured response after each command, including paused seeks.
async fn paired_controls(state: &mut State) {
    use crate::remote::{self, Message as Link};
    use ferrex_remote_core::wire::{
        Action as Control, Command, CommandBody, CommandResult, ServerFrame,
    };
    let account = surface(state).authority.account_id;
    let item = remote_item(state).unwrap();
    remote::test_renderer_link(state, account);
    let mut id = Uuid::nil();
    let mut refused = false;
    for next in [
        Some(Control::Next { from_item: item.id }),
        Some(Control::Pause),
        Some(Control::Seek {
            item: item.id,
            us: 2_000_000,
        }),
        Some(Control::Play),
        Some(Control::Pause),
        None,
    ] {
        let start = Instant::now();
        let session = loop {
            control(state, PlayerMessage::PlaybackEventsReady).await;
            send(state, Message::Tick).await;
            let update = remote::update(state, Link::Tick);
            drive(state, update).await;
            let (renderer, outcome) = remote::test_renderer_report(state, id);
            if let Some(session) = &renderer.session
                && (id.is_nil() || outcome.is_some())
            {
                assert!(session.control_only && !renderer.accepts_remote_start);
                assert_eq!(session.item, item);
                assert!(
                    session.queue.is_empty()
                        && session.channel.is_none()
                        && session.track_intent.is_none()
                );
                if !id.is_nil() {
                    if refused {
                        assert!(matches!(
                            outcome,
                            Some(CommandResult::Err { .. })
                        ));
                    } else {
                        assert!(matches!(outcome, Some(CommandResult::Ok)));
                    }
                }
                break session.id;
            }
            assert!(
                start.elapsed() < Duration::from_secs(8),
                "missing paired response"
            );
            tokio::time::sleep(Duration::from_millis(60)).await;
        };
        let Some(action) = next else { break };
        refused = matches!(&action, Control::Next { .. });
        id = Uuid::new_v4();
        let command = Command {
            id,
            intent: None,
            body: CommandBody::Control { session, action },
        };
        let update = remote::update(
            state,
            Link::Wire {
                frame: ServerFrame::Command(command),
                received: Instant::now(),
            },
        );
        drive(state, update).await;
    }
    assert_eq!(
        state
            .domains
            .player
            .state
            .playback_snapshot()
            .unwrap()
            .state,
        PlaybackState::Paused
    );
    eprintln!(
        "Paired pause, seek and play acknowledged by the decoder. Next refused."
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "driven by the matching library_console test with an isolated HTTP server"]
async fn catalog_regular_desktop() {
    everyday_desktop(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "driven by the server's catalog_spectrum_desktop"]
async fn catalog_spectrum_desktop() {
    everyday_desktop(true).await;
}

async fn everyday_desktop(spectrum: bool) {
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).unwrap();
    let args: Vec<_> = input.split_whitespace().collect();
    let &[endpoint, account, token] = args.as_slice() else {
        panic!("test server required")
    };
    assert!(endpoint.starts_with("http://127.0.0.1:"));
    let mut state = client(endpoint, account, token).await;
    assert!(!has_page(&state));
    let (audio, video) = {
        let rows = destinations::browse_libraries(&state).collect::<Vec<_>>();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| !row.personal && !row.indexed));
        (
            rows.iter().find(|r| r.name == "Records").unwrap().id,
            rows.iter().find(|r| r.name == "Animation").unwrap().id,
        )
    };
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::BrowseAll).into(),
    )
    .await;
    assert!(visible(&state) && !destinations::awaiting_choice(&state));
    for (id, shelf, title, is_video) in [
        (video, "Episodes", "Tide", true),
        (audio, "Songs", "Calibration", false),
    ] {
        dispatch(
            &mut state,
            UiShellMessage::SelectDestination(Destination::Browse(id)).into(),
        )
        .await;
        assert_eq!(
            state.domains.ui.state.library_surfaces.browse_library,
            Some(id)
        );
        assert!(visible(&state));
        click(&mut state, shelf).await;
        let rows = &surface(&state).page.as_ref().unwrap().titles;
        assert_eq!(rows.len(), if is_video { 1 } else { 2 });
        assert_eq!(rows[0].title, title);
        click(&mut state, title).await;
        let detail = surface(&state).detail.as_ref().unwrap();
        assert_eq!(detail.summary.title, title);
        if !is_video {
            assert!(detail.media.as_ref().unwrap().lyrics.is_some());
            if spectrum {
                click(&mut state, "detail-menu-more").await;
                click(&mut state, "Spectrum off").await;
                assert!(surface(&state).sequence.spectrum);
            }
        }
        click(&mut state, "detail-action-play").await;
        advance(&mut state, is_video, 3300).await;
        if is_video {
            let snapshot =
                state.domains.player.state.playback_snapshot().unwrap();
            assert!(
                snapshot
                    .tracks
                    .subtitles
                    .iter()
                    .any(|track| track.is_external
                        && matches!(
                            track.language.as_deref(),
                            Some("eng" | "en")
                        )),
                "the checked subtitle must appear in the active player"
            );
        } else {
            let generation = state.domains.player.state.playback_generation;
            let attempt = state.domains.player.state.playback_attempt;
            let original = state.catalog.pending.as_ref().unwrap().id;
            assert_eq!(
                sequence::display(&state),
                Some(if spectrum {
                    sequence::Display::Spectrum
                } else {
                    sequence::Display::Lyrics
                })
            );
            assert!(
                state
                    .domains
                    .player
                    .state
                    .playback_snapshot()
                    .unwrap()
                    .native_sample
                    .is_some()
            );
            assert!(sequence::cue_clock(&state).unwrap() >= 1_000);
            if spectrum {
                for visible in [false, true] {
                    let visit = surface(&state).token();
                    send(
                        &mut state,
                        Message::Transport(visit, Transport::ShowLyrics),
                    )
                    .await;
                    assert_eq!(
                        sequence::display(&state),
                        Some(if visible {
                            sequence::Display::Spectrum
                        } else {
                            sequence::Display::Lyrics
                        })
                    );
                    assert_eq!(
                        state.domains.player.state.playback_attempt,
                        attempt
                    );
                }
            }
            let next =
                surface(&state).sequence.lineup.upcoming().unwrap().number;
            for (edit, expected) in [
                (Transport::Sleep(Some(0)), None),
                (Transport::Sleep(None), Some(next)),
                (Transport::Remove(next), None),
                (Transport::Undo, Some(next)),
            ] {
                let visit = surface(&state).token();
                send(&mut state, Message::Transport(visit, edit)).await;
                let queue = &surface(&state).sequence.lineup;
                assert_eq!(queue.upcoming().map(|r| r.number), expected);
                assert_eq!(
                    state.catalog.pending.as_ref().unwrap().id,
                    original
                );
            }
            let until = Instant::now();
            while state
                .catalog
                .pending
                .as_ref()
                .is_some_and(|p| p.id == original)
            {
                control(&mut state, PlayerMessage::PlaybackEventsReady).await;
                send(&mut state, Message::Tick).await;
                assert!(
                    until.elapsed() < Duration::from_secs(16),
                    "transition timed out"
                );
                tokio::time::sleep(Duration::from_millis(75)).await;
            }
            assert_eq!(
                surface(&state).detail.as_ref().unwrap().summary.title,
                "Quiet"
            );
            assert_eq!(
                state.domains.player.state.playback_generation,
                generation
            );
            assert_eq!(state.domains.player.state.playback_attempt, attempt);
            assert_ne!(state.catalog.pending.as_ref().unwrap().id, original);
            assert_eq!(surface(&state).sequence.spectrum, spectrum);
            advance(&mut state, false, 1000).await;
            eprintln!(
                "Two authorized recordings reached one continuous player, spectrum={spectrum}"
            );
            let visit = surface(&state).token();
            send(
                &mut state,
                Message::Transport(
                    visit,
                    Transport::Lyrics(0, LyricAction::Language),
                ),
            )
            .await;
            send(
                &mut state,
                Message::Transport(visit, Transport::Offset(100)),
            )
            .await;
            for (picture, expected) in [(true, "Quiet video"), (false, "Quiet")]
            {
                let s = surface(&state);
                let visit = s.token();
                let media = s.detail.as_ref().unwrap().media.as_ref().unwrap();
                assert_eq!(media.related.len(), 1);
                assert!(media.related[0].same_timeline);
                let to = media.related[0].item.clone();
                let clock = sequence::clock(&state).unwrap();
                send(
                    &mut state,
                    Message::Transport(visit, Transport::Alternative(to)),
                )
                .await;
                let s = surface(&state);
                let detail = s.detail.as_ref().unwrap();
                assert_eq!(detail.summary.title, expected, "{:?}", s.notice);
                let slot = s.sequence.lineup.current().unwrap();
                assert_eq!(slot.number, next);
                assert_eq!(slot.title.target, detail.summary.target);
                assert_eq!(s.sequence.lyrics.sheet, 1);
                assert_eq!(s.sequence.adjustment, 100);
                assert_eq!(s.sequence.spectrum, spectrum);
                if picture {
                    assert_eq!(s.sequence.show_lyrics, !spectrum);
                }
                let media = detail.media.as_ref().unwrap();
                assert_eq!(media.lyric_label(1), "fr");
                assert_eq!(media.cue_for(clock, 100, 1).line, Some(1));
                advance(&mut state, picture, clock + 1400).await;
            }
            eprintln!(
                "Verified audio to video and back with the same occurrence and lyric sheet"
            );
        }
        stop(&mut state).await;
    }
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Home).into(),
    )
    .await;
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::BrowseAll).into(),
    )
    .await;
    assert_eq!(state.domains.ui.state.scope, Scope::Library(audio));
    assert!(visible(&state));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "driven by the server's desktop_client_catalog_trial"]
async fn standalone_recording() {
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).unwrap();
    let args: Vec<_> = input.split_whitespace().collect();
    let &[endpoint, account, token] = args.as_slice() else {
        panic!("test server required")
    };
    assert!(endpoint.starts_with("http://127.0.0.1:"));
    let mut state = client(endpoint, account, token).await;
    let sound = destinations::browse_libraries(&state)
        .find(|row| !row.personal && row.name == "Sound")
        .expect("shared music library")
        .id;
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(sound)).into(),
    )
    .await;
    click(&mut state, "Songs").await;
    click(&mut state, "Piano").await;
    click(&mut state, "Listen").await;
    advance(&mut state, false, 3300).await;
    stop(&mut state).await;
}

#[cfg(target_os = "linux")]
mod profiles;

#[cfg(target_os = "linux")]
mod group;

mod timing;
