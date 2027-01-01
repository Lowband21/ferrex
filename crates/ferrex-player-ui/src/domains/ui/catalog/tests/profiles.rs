//! Approved local film and series in normal libraries, followed by a
//! connection outage. The encrypted files go to the fixture's temporary
//! user directory, never to the media roots.
use super::*;
use ferrex_presentation::connection_lifecycle::{
    ConnectionFailure, ConnectionState,
};

pub(super) async fn remembered(endpoint: &str, ordinary: bool) -> State {
    use crate::domains::auth::types::{AuthenticationFlow, AuthenticationMode};
    let mut state = State::new(endpoint.to_owned());
    let auth = state.domains.auth.state.auth_service.clone();
    let login = auth
        .authenticate_device("anna".to_owned(), "Password#123".to_owned(), true)
        .await
        .expect("local fixture device login");
    let verified = state
        .companion_api
        .verify_content_access(Uuid::new_v4().simple().to_string())
        .await
        .unwrap();
    assert_eq!(verified.snapshot.account_id, login.user.id);
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.user_permissions = Some(login.permissions.clone());
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user: login.user.clone(),
        mode: AuthenticationMode::Online,
    };
    drop(fixture::install_session(
        &mut state,
        login.user,
        login.permissions,
        verified.snapshot,
    ));
    state.domains.ui.state.view = ViewState::Library;
    state.window_size = iced::Size::new(1360., 950.);
    drive(&mut state, Task::none()).await;
    if ordinary {
        load_ordinary(&mut state).await;
    }
    state
}

async fn first(state: &mut State, kind: &str) {
    let s = surface(state);
    let row = s
        .page
        .as_ref()
        .and_then(|p| p.titles.first())
        .unwrap_or_else(|| panic!("expected {kind} · {:?}", s.notice));
    assert_eq!(row.kind, kind);
    let click =
        Message::Click(s.token(), Action::Detail(row.target.item.clone()));
    send(state, click).await;
    assert_eq!(surface(state).detail.as_ref().unwrap().summary.kind, kind);
}

async fn pin(state: &mut State, name: &str) -> CatalogTarget {
    let library = surface(state)
        .folders
        .iter()
        .find(|f| f.name == name)
        .unwrap()
        .id
        .clone();
    let id = LibraryId(Uuid::parse_str(&library).unwrap());
    dispatch(
        state,
        UiShellMessage::SelectDestination(Destination::Browse(id)).into(),
    )
    .await;
    let (label, input) =
        profile_toggle(state).expect("profile control on ordinary library");
    assert_eq!(
        label,
        if name == "Films" {
            "Anime films"
        } else {
            "Anime orders"
        }
    );
    dispatch(state, input).await;
    assert!(visible(state) && surface(state).video_profile());
    if name == "Films" {
        first(state, "film.movie").await;
    } else {
        first(state, "tv.series").await;
        // The profile shares the inline season selector. Follow the actual
        // returned episode target through the same action as its rail.
        let s = surface(state);
        assert!(view::detail::shows(state, s));
        let episode = s.inline.track(0).expect("first visible episode");
        let click = Message::Click(
            s.token(),
            Action::Inline(view::detail::Input::Open(
                episode.target.item.clone(),
            )),
        );
        send(state, click).await;
        assert_eq!(
            surface(state).detail.as_ref().unwrap().summary.kind,
            "tv.episode"
        );
    }
    let target = surface(state)
        .detail
        .as_ref()
        .unwrap()
        .summary
        .target
        .clone();
    assert_eq!(target.library, library);
    click(state, "Download").await;
    let _ = state.catalog.downloads.checked_row(&target);
    let visit = surface(state).token();
    send(state, Message::Click(visit, Action::Downloads)).await;
    eprintln!("Approved {name} title saved on this device.");
    target
}

async fn saved(state: &mut State, target: &CatalogTarget) {
    let press = state.catalog.downloads.checked_row(target);
    send(state, press).await;
    assert!(
        state.catalog.downloads.reader.is_some(),
        "the saved player did not open"
    );
    let start = std::time::Instant::now();
    loop {
        control(state, PlayerMessage::PlaybackEventsReady).await;
        if let Some(snapshot) = state.domains.player.state.playback_snapshot()
            && snapshot.state == PlaybackState::Playing
            && snapshot.video.is_some()
            && snapshot.position.as_millis() >= 850
            && snapshot.tracks.subtitles.iter().any(|t| t.is_external)
        {
            eprintln!(
                "Saved profile video and local subtitle reached {} ms during the outage.",
                snapshot.position.as_millis()
            );
            break;
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "missing video or caption"
        );
        tokio::time::sleep(std::time::Duration::from_millis(35)).await;
    }
    control(state, PlayerMessage::Pause).await;
    control(state, PlayerMessage::NavigateBack).await;
    assert!(state.catalog.downloads.reader.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "started by the profile approval and download test"]
async fn catalog_profile_downloads_on_desktop() {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    let endpoint = line.trim();
    assert!(endpoint.starts_with("http://127.0.0.1:"));
    let mut state = remembered(endpoint, true).await;
    let film = pin(&mut state, "Films").await;
    let episode = pin(&mut state, "Shows").await;
    let lost = fixture::reverify(&mut state, Err(ConnectionFailure::Network));
    drive(&mut state, lost).await;
    if !matches!(
        state.connection.state(),
        Some(ConnectionState::Unavailable { .. })
    ) {
        let elapsed = fixture::lapse(&mut state, 1_000);
        drive(&mut state, elapsed).await;
    }
    assert!(matches!(
        state.connection.state(),
        Some(ConnectionState::Unavailable { .. })
    ));
    if !state.catalog.downloads.shown {
        let task = downloads::toggle(&mut state);
        drive(&mut state, task).await;
    }
    saved(&mut state, &film).await;
    saved(&mut state, &episode).await;
    fixture::unbind(&mut state);
    drive(&mut state, Task::none()).await;
    assert!(!state.catalog.downloads.present());
}

/// Exercise the issued permits, real remembered login, index and player
/// together. No token or URL is retained after the temporary client exits.
pub(super) async fn saved_album(endpoint: &str, library: LibraryId) {
    let mut state = remembered(endpoint, false).await;
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(library)).into(),
    )
    .await;
    assert_eq!(surface(&state).controls.offline_days, 7);
    music_card(&mut state, library, "albums", "music.release").await;
    detail_action(&mut state, "download", "Download album").await;
    assert!(state.catalog.downloads.shown && state.catalog.downloads.present());
    state.catalog.downloads.checked_group();
    state.windows.set(
        crate::domains::ui::windows::WindowKind::Main,
        iced::window::Id::unique(),
    );
    let before = state.catalog.downloads.ready_copy();
    click(&mut state, "saved-tab-Files").await;
    click(&mut state, "saved-renew-0").await;
    let after = state.catalog.downloads.ready_copy();
    assert_eq!(before.0, after.0);
    assert!(after.1 >= before.1);
    click(&mut state, "saved-tab-Albums").await;
    state.catalog.downloads.checked_group();
    let lost = fixture::reverify(&mut state, Err(ConnectionFailure::Network));
    drive(&mut state, lost).await;
    if !matches!(
        state.connection.state(),
        Some(ConnectionState::Unavailable { .. })
    ) {
        let elapsed = fixture::lapse(&mut state, 1_000);
        drive(&mut state, elapsed).await;
    }
    assert!(matches!(
        state.connection.state(),
        Some(ConnectionState::Unavailable { .. })
    ));
    if !state.catalog.downloads.shown {
        let task = downloads::toggle(&mut state);
        drive(&mut state, task).await;
    }
    // A download may still be authorized when even cached library
    // browsing has expired. Exercise the real grant-lapse transition.
    if state.content_access.is_some() {
        let elapsed = fixture::lapse(&mut state, 1000);
        drive(&mut state, elapsed).await;
    }
    assert!(state.content_access.is_none());
    assert!(!crate::domains::ui::playback_ui::orders::offered(&state));
    // Offline surfaces are private to the registered main window.
    state.windows.set(
        crate::domains::ui::windows::WindowKind::Main,
        iced::window::Id::unique(),
    );
    let mut capture =
        if let Some(dir) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") {
            use iced::advanced::renderer::Headless;
            state.windows.focused = state
                .windows
                .get(crate::domains::ui::windows::WindowKind::Main);
            let renderer = <iced::Renderer as Headless>::new(
                iced::Font::with_name("Inter"),
                iced::Pixels(16.),
                None,
            )
            .await
            .unwrap();
            Some((renderer, std::path::PathBuf::from(dir)))
        } else {
            None
        };

    state.catalog.downloads.checked_group();
    click(&mut state, "saved-tab-Files").await;
    click(&mut state, "saved-tab-Albums").await;
    if let Some((renderer, dir)) = &mut capture {
        desktop_tests::draw(
            renderer,
            &mut state,
            &dir.join("saved-albums.jpg"),
        );
    }
    click(&mut state, "saved-order-0").await;
    let _ = state.catalog.downloads.checked_album();
    let wide = state.window_size;
    state.window_size = iced::Size::new(610., 720.);
    if let Some((renderer, dir)) = &mut capture {
        desktop_tests::draw(renderer, &mut state, &dir.join("saved-files.jpg"));
    }
    click(&mut state, "saved-remove-0").await;
    click(&mut state, "saved-cancel-remove").await;
    click(&mut state, "saved-remove-group").await;
    click(&mut state, "saved-cancel-remove").await;
    let _ = state.catalog.downloads.checked_album();
    state.window_size = wide;
    click(&mut state, "saved-play-0").await;
    let start = std::time::Instant::now();
    loop {
        control(&mut state, PlayerMessage::PlaybackEventsReady).await;
        if let Some(s) = state.domains.player.state.playback_snapshot()
            && s.state == PlaybackState::Playing
            && s.position >= std::time::Duration::from_millis(850)
        {
            assert!(s.target.is_audio_only() && s.video.is_none());
            break;
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "saved song did not play"
        );
        tokio::time::sleep(std::time::Duration::from_millis(35)).await;
    }
    let attempt = state.domains.player.state.playback_attempt;
    let generation = state.domains.player.state.playback_generation;
    control(&mut state, PlayerMessage::Pause).await;
    let paused = std::time::Instant::now();
    loop {
        control(&mut state, PlayerMessage::PlaybackEventsReady).await;
        if state
            .domains
            .player
            .state
            .playback_snapshot()
            .is_some_and(|p| p.state == PlaybackState::Paused)
        {
            break;
        }
        assert!(
            paused.elapsed() < std::time::Duration::from_secs(5),
            "saved playback didn't pause"
        );
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    let mut capture =
        if let Some(dir) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") {
            use iced::advanced::renderer::Headless;
            state.windows.focused = state
                .windows
                .get(crate::domains::ui::windows::WindowKind::Main);
            let renderer = <iced::Renderer as Headless>::new(
                iced::Font::with_name("Inter"),
                iced::Pixels(16.),
                None,
            )
            .await
            .unwrap();
            Some((renderer, std::path::PathBuf::from(dir)))
        } else {
            None
        };
    for key in [
        "music-artwork",
        "music-settings",
        "music-close-settings",
        "music-queue",
        "music-lyrics",
    ] {
        click(&mut state, key).await;
        state.catalog.downloads.checked_panel(key);
        if let Some((renderer, dir)) = &mut capture
            && matches!(key, "music-settings" | "music-queue" | "music-lyrics")
        {
            desktop_tests::draw(
                renderer,
                &mut state,
                &dir.join(format!("saved-{key}.jpg")),
            );
        }
        assert_eq!(state.domains.player.state.playback_attempt, attempt);
        assert_eq!(state.domains.player.state.playback_generation, generation);
    }
    assert!(state.catalog.downloads.timed_lyrics());
    let (saved_id, _) =
        crate::media_keys::check_transport(&state, (false, true), None);
    click(&mut state, "saved-next").await;
    let change = std::time::Instant::now();
    loop {
        control(&mut state, PlayerMessage::PlaybackEventsReady).await;
        if state.catalog.downloads.checked_song() == Some("Quiet")
            && state
                .domains
                .player
                .state
                .playback_snapshot()
                .is_some_and(|p| {
                    p.target.is_audio_only()
                        && p.first_playing_position.is_some()
                        && p.is_playing()
                        && p.position >= std::time::Duration::from_millis(250)
                })
        {
            break;
        }
        assert!(
            change.elapsed() < std::time::Duration::from_secs(10),
            "saved order did not advance"
        );
        tokio::time::sleep(std::time::Duration::from_millis(35)).await;
    }
    assert!(matches!(
        state.connection.state(),
        Some(ConnectionState::Unavailable { .. })
    ));
    drop(crate::media_keys::check_transport(
        &state,
        (true, false),
        Some(saved_id),
    ));
    eprintln!(
        "Offline order advanced with local sound, controls and timed lyrics"
    );
    // Switch from a minimized saved recording to a different saved copy
    // while disconnected. The first prompt is cancelled on the old output.
    control(&mut state, PlayerMessage::Pause).await;
    let original = state.domains.player.state.playback_attempt;
    click(&mut state, "music-minimize").await;
    if !state.catalog.downloads.shown {
        let task = downloads::toggle(&mut state);
        drive(&mut state, task).await;
    }
    click(&mut state, "saved-play-0").await;
    assert_eq!(state.domains.player.state.playback_attempt, original);
    if let Some((renderer, dir)) = &mut capture {
        desktop_tests::draw(
            renderer,
            &mut state,
            &dir.join("saved-switch.jpg"),
        );
    }
    click(&mut state, "queue-cancel").await;
    assert_eq!(state.catalog.downloads.checked_song(), Some("Quiet"));
    assert_eq!(state.domains.player.state.playback_attempt, original);
    click(&mut state, "saved-play-0").await;
    click(&mut state, "queue-confirm").await;
    let started = std::time::Instant::now();
    loop {
        control(&mut state, PlayerMessage::PlaybackEventsReady).await;
        if state.domains.player.state.playback_attempt != original
            && state.catalog.downloads.checked_song() == Some("Calibration")
            && state
                .domains
                .player
                .state
                .playback_snapshot()
                .is_some_and(|s| s.is_playing())
        {
            break;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(12),
            "saved replacement did not start"
        );
        tokio::time::sleep(std::time::Duration::from_millis(35)).await;
    }
    assert!(matches!(
        state.connection.state(),
        Some(ConnectionState::Unavailable { .. })
    ));
    assert!(state.content_access.is_none());
    assert!(state.orders.queue_id().is_none());
    eprintln!(
        "A cancelled switch kept the saved track. A confirmed switch played the selected copy offline."
    );
    fixture::unbind(&mut state);
    drive(&mut state, Task::none()).await;
    assert!(state.catalog.downloads.reader.is_none());
    assert!(!state.catalog.downloads.present());
}
