//! Opt-in loopback exercise. The server fixture owns both users and generated
//! media. Drive rendered controls, the live API and the same in-process mpv
//! session as desktop, substituting only the output devices.
use super::*;
use crate::{
    domains::player::{messages::PlayerMessage, update::update_player},
    testing::connection as fixture,
};
use ferrex_core::player_prelude::{AuthToken, User, UserPermissions};
use ferrex_player_playback::contract::PlaybackState;
use futures::StreamExt;
use std::collections::VecDeque;

async fn client(endpoint: &str, id: &str, token: &str) -> State {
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
    let permissions = UserPermissions {
        user_id: id,
        roles: vec![],
        permissions: HashMap::new(),
        permission_details: None,
    };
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
    let open = {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            state.window_size,
            crate::view::view(&state, iced::window::Id::unique()),
        );
        ui.click(iced_test::selector::id("catalog-open"))
            .expect("the authenticated desktop header must open the catalog");
        ui.into_messages()
            .find_map(|message| match message {
                DomainMessage::Ui(UiMessage::Catalog(input)) => Some(input),
                _ => None,
            })
            .expect("enabled header action")
    };
    send(&mut state, open).await;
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
                DomainMessage::Ui(UiMessage::Catalog(input)) => {
                    crate::domains::ui::update::update_ui(
                        state,
                        UiMessage::Catalog(input),
                    )
                    .task
                }
                DomainMessage::Player(input) => {
                    update_player(state, input).task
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
fn press(state: &State, label: &'static str) -> Message {
    let mut simulator = iced_test::Simulator::with_size(
        iced::Settings::default(),
        state.window_size,
        crate::view::view(state, iced::window::Id::unique()),
    );
    simulator.click(label).unwrap_or_else(|_| {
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
    simulator
        .into_messages()
        .find_map(|m| {
            if let DomainMessage::Ui(UiMessage::Catalog(input)) = m {
                Some(input)
            } else {
                None
            }
        })
        .unwrap_or_else(|| panic!("disabled {label}"))
}
async fn click(state: &mut State, label: &'static str) {
    eprintln!("Catalog control {label}");
    let input = press(state, label);
    send(state, input).await
}
async fn control(state: &mut State, input: PlayerMessage) {
    let task = update_player(state, input).task;
    drive(state, task).await;
}
async fn advance(state: &mut State, video: bool, until_ms: u64) {
    let timeout = Instant::now();
    loop {
        control(state, PlayerMessage::PlaybackEventsReady).await;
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
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
}

async fn stop(state: &mut State) {
    control(state, PlayerMessage::Pause).await;
    control(state, PlayerMessage::NavigateBack).await;
    assert!(visible(state), "player did not return to the catalog");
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
    click(&mut state, "New Personal Videos").await;
    assert_eq!(surface(&state).sources[0].name, "Family");
    click(&mut state, "Add folder").await;
    click(&mut state, "Create private library").await;
    click(&mut state, "Scan folders").await;
    click(&mut state, "Lake").await;
    let (target, old) = cover(&state);
    assert_eq!(displayed_cover(&state), (48, 64));
    let stale = press(&state, "Play / resume");
    // Recovery in the ordinary player can claim this output after the
    // control was rendered. Do not reset it or mint a private session.
    state.domains.player.state.ordinary_recovery_pending = true;
    send(&mut state, stale.clone()).await;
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
    click(&mut state, "Scan folders").await;
    click(&mut state, "Lake").await;
    let rescanned = cover(&state);
    assert_eq!(rescanned.0, updated.0);
    assert_ne!(rescanned.1, updated.1);
    assert_eq!(displayed_cover(&state), (84, 64));
    send(&mut state, stale).await;
    assert!(state.catalog.pending.is_none());
    let mut second = client(endpoint, owner, independent).await;
    click(&mut second, "Personal Videos").await;
    click(&mut second, "Lake").await;
    click(&mut second, "Play / resume").await;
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
    click(&mut state, "Manage access").await;
    click(&mut state, "Grant access").await;
    guest = client(endpoint, other, viewer).await;
    click(&mut guest, "Personal Videos").await;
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
    click(&mut state, "Revoke access").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    send(&mut guest, Message::Tick).await;
    assert!(guest.domains.player.state.video_opt.is_none());
    assert!(
        crate::remote::test_renderer_report(&guest, Uuid::nil())
            .0
            .session
            .is_none()
    );
    assert!(guest.catalog.surface.is_none() && guest.catalog.pending.is_none());
    click(&mut state, "Back").await;
    click(&mut state, "Back").await;
    click(&mut state, "Sound").await;
    click(&mut state, "Piano").await;
    click(&mut state, "Play / resume").await;
    advance(&mut state, false, 3300).await;
    stop(&mut state).await;
    // Same-title movie and series share their raw UUID. Follow the
    // regular detail handoff for each kind, including the ordered TV path.
    let mut films = client(endpoint, owner, independent).await;
    click(&mut films, "Offline films").await;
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
        films.catalog.surface.is_none(),
        "movie handoff failed: {:?}",
        surface(&films).notice
    );
    assert!(
        matches!(films.domains.ui.state.view, ViewState::MovieDetail { movie_id } if movie_id.0.to_string() == film_id)
    );
    let mut tv = client(endpoint, owner, independent).await;
    load_ordinary(&mut tv).await;
    click(&mut tv, "Offline TV").await;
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
        tv.catalog.surface.is_none(),
        "episode handoff failed: {:?}",
        surface(&tv).notice
    );
    assert!(
        matches!(tv.domains.ui.state.view, ViewState::EpisodeDetail { episode_id: id } if id.0.to_string() == episode_id)
    );

    let late = press(&state, "Play / resume");
    fixture::unbind(&mut state);
    send(&mut state, late).await;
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
