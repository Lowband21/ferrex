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
mod mixed;

async fn signed_in(endpoint: &str, id: &str, token: &str) -> State {
    let state = State::new(endpoint.to_owned());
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
    enter(state, id).await
}

async fn enter(mut state: State, id: Uuid) -> State {
    let api = state.companion_api.clone();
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
    use crate::domains::ui::playback_ui::orders;
    let mut queue =
        VecDeque::from([task, synchronize(state), orders::synchronize(state)]);
    while let Some(task) = queue.pop_front() {
        let Some(mut stream) = iced_runtime::task::into_stream(task) else {
            continue;
        };
        while let Some(response) = stream.next().await {
            let iced_runtime::Action::Output(message) = response else {
                continue;
            };
            // A command dispatched by the window carries its account scope
            // into the final decoder reset and queue receipt. A stale reply
            // must still be rejected by the root dispatcher.
            let task = match message {
                scoped @ DomainMessage::ContentScoped { .. } => {
                    crate::update::update(state, scoped)
                }
                DomainMessage::Ui(
                    input @ (UiMessage::Catalog(_)
                    | UiMessage::Shell(_)
                    | UiMessage::Settings(_)
                    | UiMessage::Collections(_)
                    | UiMessage::Channels(_)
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
            queue.push_back(orders::synchronize(state));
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
fn output(state: &State) -> &Surface {
    state.catalog.output().expect("active output")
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
        crate::view::view(
            state,
            state
                .windows
                .get(crate::domains::ui::windows::WindowKind::Main)
                .unwrap_or_else(iced::window::Id::unique),
        ),
    );
    let found = if label.starts_with("poster-details-catalog-") {
        // One keyboard stop includes both the artwork and its caption.
        // The centre of the artwork starts playback, the caption opens Details.
        use iced::mouse::{Button, Event as Mouse};
        ui.find(iced_test::selector::id(label.to_owned()))
            .map(|card| card.bounds())
            .map(|bounds| {
                let bottom = 12. * state.domains.ui.state.size_provider.scale;
                ui.point_at(iced::Point::new(
                    bounds.center_x(),
                    bounds.y + bounds.height - bottom,
                ));
                ui.simulate([
                    iced::Event::Mouse(Mouse::ButtonPressed(Button::Left)),
                    iced::Event::Mouse(Mouse::ButtonReleased(Button::Left)),
                ]);
            })
    } else if label.contains('-') {
        ui.click(iced_test::selector::id(label.to_owned()))
            .map(|_| ())
    } else {
        ui.click(label).map(|_| ())
    };
    found.unwrap_or_else(|_| {
        panic!(
            "missing {label}, visible={}, detail={}, playing={}, page state {:?}",
            visible(state), shows_a_page(state), plays(state),
            state.catalog.surface.as_ref().map(|s| (
                &s.notice,
                s.busy,
                s.folders.len(),
                s.sources.len()
            ))
        )
    });
    let saved_control = state.catalog.downloads.reader.is_some()
        && (label.starts_with("music-") || label == "saved-next");
    ui.into_messages()
        .find_map(|message| match message {
            DomainMessage::Ui(
                input @ UiMessage::Catalog(Message::Device(
                    _,
                    downloads::Event::Listen(..),
                )),
            ) => Some(input),
            DomainMessage::Ui(
                input @ UiMessage::Shell(UiShellMessage::NavigateBack),
            ) if saved_control && label == "music-minimize" => Some(input),
            _ if saved_control => None,
            DomainMessage::Ui(UiMessage::Library(
                LibraryUiMessage::BrowseControls(
                    browse_controls::Message::Measured(_),
                ),
            )) => None,
            DomainMessage::Ui(
                input @ (UiMessage::Settings(_)
                | UiMessage::Playback(_)
                | UiMessage::Collections(_)
                | UiMessage::Channels(_)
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

/// The hero puts frequently used actions beside Play when they fit.
/// Opening the overflow first could cover the intended button.
async fn detail_action(state: &mut State, id: &str, label: &str) {
    let control = format!("detail-action-{id}");
    let beside_play = iced_test::Simulator::with_size(
        iced::Settings::default(),
        state.window_size,
        crate::view::view(
            state,
            state
                .windows
                .get(crate::domains::ui::windows::WindowKind::Main)
                .unwrap_or_else(iced::window::Id::unique),
        ),
    )
    .find(iced_test::selector::id(control.clone()))
    .is_ok();
    if beside_play {
        click(state, &control).await;
    } else {
        click(state, "detail-menu-more").await;
        click(state, label).await;
    }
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
            if !video && output(state).sequence.visualizing && !minimized(state)
            {
                if let Some((_, left, right)) = audioviz::live::sample(state) {
                    assert!(
                        left.iter()
                            .chain(&right)
                            .all(|n| n.is_finite() && (0.0..=1.0).contains(n))
                    );
                }
            }
            assert!(!snapshot.tracks.audio.is_empty());
            assert!(snapshot.first_playing_position.is_some());
            assert!(state.domains.player.state.current_media_id.is_none());
            let diagnostic =
                format!("{:?}", state.domains.player.state.current_source);
            assert!(!diagnostic.contains(
                &output(state).detail.as_ref().unwrap().summary.title
            ));
            let item = remote_item(state).unwrap();
            assert_ne!(
                item.id.to_string(),
                output(state).detail.as_ref().unwrap().summary.target.item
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

    // Render a current action in this session before revoking it.
    browse(&mut state).await;
    click(&mut state, "Lake").await;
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

/// Use the desktop editor through the actual normalized upload and catalog
/// routes. Substitute a generated file at the system file dialog boundary.
async fn album_cover_trial(state: &mut State, library: LibraryId) {
    use cover_editor::{Event, Input};
    assert_eq!(surface(state).shelf, "albums");
    click(state, "browse-filter-open").await;
    click(state, "catalog-filter-artwork").await;
    click(state, "catalog-art-missing").await;
    click(state, "browse-filter-apply").await;
    let s = surface(state);
    let page = s.page.as_ref().unwrap();
    assert!(page.titles.iter().all(|row| row.cover_path.is_none()));
    assert!(page.grid.is_some());
    let album = page
        .titles
        .iter()
        .position(|entry| entry.title == "Examples")
        .expect("fixture album");
    let open = format!(
        "poster-details-catalog-{}-{}-{}-{album}",
        s.id,
        s.nav.visit().serial,
        library.0
    );
    click(state, &open).await;
    let s = surface(state);
    let details = s.detail.as_ref().unwrap();
    assert_eq!(details.summary.kind, "music.release");
    let guide = details.overview.as_ref().unwrap();
    assert_eq!(guide.tracks, 2);
    assert!(
        guide
            .duration_ms
            .is_some_and(|v| (37_000..=39_000).contains(&v))
    );
    assert!(details.summary.cover_path.is_none());
    assert!(cover_editor::allowed(s));
    click(state, "detail-menu-more").await;
    click(state, "Edit cover…").await;
    let s = state.catalog.surface.as_mut().unwrap();
    assert!(s.editor.visible && !s.busy);
    assert_eq!(s.editor.hint(), Some(MusicCoverHint::ArchiveOff));
    drop(cover_editor::act(s, Input::Pick));
    let token = s.token();
    let pic = ::image::DynamicImage::ImageRgb8(::image::RgbImage::from_pixel(
        121,
        121,
        ::image::Rgb([70, 103, 139]),
    ));
    let mut bytes = std::io::Cursor::new(Vec::new());
    pic.write_to(&mut bytes, ::image::ImageFormat::Png).unwrap();
    let file =
        crate::domains::ui::artwork::files::decode(bytes.into_inner()).unwrap();
    send(
        state,
        Message::EditCover(token, Arc::new(Event::Picked(Ok(Some(file))))),
    )
    .await;
    click(state, "catalog-cover-save").await;
    let s = surface(state);
    assert!(!s.editor.visible);
    let path = s
        .detail
        .as_ref()
        .unwrap()
        .summary
        .cover_path
        .as_ref()
        .unwrap();
    let Some(image::Handle::Rgba { width, height, .. }) = s.covers.get(path)
    else {
        panic!("normalized manual cover did not reach the player")
    };
    assert_eq!(width, height);
    let pinned = path.clone();
    // Reopening the saved view refreshes both counts and cover handles.
    // Changing the cover must also remove the item from Missing artwork.
    let task = back(state).task;
    drive(state, task).await;
    let page = surface(state).page.as_ref().unwrap();
    assert!(!page.titles.iter().any(|r| r.title == "Examples"));
    click(state, "browse-filter-open").await;
    click(state, "catalog-filter-artwork").await;
    click(state, "catalog-art-present").await;
    click(state, "browse-filter-apply").await;
    let s = surface(state);
    let rows = &s.page.as_ref().unwrap().titles;
    let index = rows.iter().position(|r| r.title == "Examples").unwrap();
    assert_eq!(rows[index].cover_path.as_ref(), Some(&pinned));
    assert!(s.covers.contains_key(&pinned));
    let open = format!(
        "poster-details-catalog-{}-{}-{}-{index}",
        s.id,
        s.nav.visit().serial,
        library.0
    );
    click(state, &open).await;
    click(state, "detail-menu-more").await;
    click(state, "Edit cover…").await;
    click(state, "catalog-cover-restore").await;
    assert!(surface(state).editor.visible);
    click(state, "catalog-cover-save").await;
    let s = surface(state);
    assert!(!s.editor.visible);
    assert!(s.detail.as_ref().unwrap().summary.cover_path.is_none());
    cancel_album_shuffle(state).await;
    let s = surface(state);
    assert_eq!(s.shelf, "albums");
    assert!(
        !s.page
            .as_ref()
            .unwrap()
            .titles
            .iter()
            .any(|r| r.title == "Examples")
    );
    click(state, "catalog-clear-artwork").await;
    let s = surface(state);
    let album = s
        .page
        .as_ref()
        .unwrap()
        .titles
        .iter()
        .find(|r| r.title == "Examples")
        .unwrap();
    assert!(album.cover_path.is_none());
    album_playlist_trial(state, library).await;
}

// Go back before a shuffled order arrives. Verify that every recording
// was eligible and that a late completion cannot take over the player.
async fn cancel_album_shuffle(state: &mut State) {
    let visit = surface(state).token();
    let request =
        update(state, Message::Click(visit, Action::ShuffleOrder("album")));
    let mut stream =
        iced_runtime::task::into_stream(request.task).expect("album shuffle");
    assert!(surface(state).busy);
    let task = back(state).task;
    drive(state, task).await;
    while let Some(reply) = stream.next().await {
        if let iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Catalog(Message::Ordered(token, Some(lineup))),
        )) = reply
        {
            let queue = lineup.window(0, 10);
            assert!(queue.shuffled && queue.index == 0);
            let mut titles = queue
                .rows
                .iter()
                .map(|r| r.title.title.as_str())
                .collect::<Vec<_>>();
            titles.sort_unstable();
            assert_eq!(titles, ["Calibration", "Quiet"]);
            assert!(surface(state).token() != token);
            send(state, Message::Ordered(token, Some(lineup))).await;
            assert!(state.catalog.pending.is_none());
            assert!(surface(state).page.is_some());
            return;
        }
    }
    panic!("the complete album order did not arrive")
}

async fn album_playlist_trial(state: &mut State, library: LibraryId) {
    use crate::domains::ui::collections::{
        CollectionsMessage, ordered::Action as List,
    };
    let access = state.content_access.as_ref().unwrap();
    let session = state
        .api_service
        .collection_authoring_session(access.account_id, access.server_id)
        .await
        .unwrap();
    let name = "Example record";
    let mut id = None;
    for repeats in 1..=2 {
        // Reopen the same album through Music after editing its saved order.
        if surface(state).detail.is_none() {
            if surface(state).shelf != "albums" {
                click(state, "catalog-music-albums").await;
            }
            let s = surface(state);
            let number = s
                .page
                .as_ref()
                .unwrap()
                .titles
                .iter()
                .position(|a| a.title == "Examples")
                .unwrap();
            let open = format!(
                "poster-details-catalog-{}-{}-{}-{number}",
                s.id,
                s.nav.visit().serial,
                library.0
            );
            click(state, &open).await;
        }
        assert_eq!(
            surface(state).detail.as_ref().unwrap().summary.title,
            "Examples"
        );
        click(state, "detail-menu-more").await;
        click(state, "Add album to playlist…").await;
        // Do not touch the Album / Tracks selector. The Playlist action
        // defaults to the two recordings, in disc order, on both visits.
        let list = if let Some(list) = id {
            click(state, &format!("ordered-destination-{list}")).await;
            list
        } else {
            dispatch(
                state,
                CollectionsMessage::Ordered(List::Name(name.into())).into(),
            )
            .await;
            click(state, "ordered-new").await;
            let item = session
                .ordered_directory()
                .await
                .unwrap()
                .into_iter()
                .find(|s| s.title == name)
                .expect("created playlist");
            assert!(item.playlist && item.editable);
            id = Some(item.collection_id);
            item.collection_id
        };
        assert_eq!(
            session.ordered(list).await.unwrap().total,
            2 * (repeats - 1)
        );
        click(state, "ordered-save").await;
        let page = session.ordered(list).await.unwrap();
        assert_eq!(page.title, name);
        let entries = &page.entries;
        assert_eq!(entries.len(), 2 * repeats);
        assert_eq!(entries[0].title, "Calibration");
        assert_eq!(entries[1].title, "Quiet");
        assert!(entries.iter().all(|r| r.music.is_some()));
        if repeats == 2 {
            assert_eq!(entries[0].target, entries[2].target);
            assert_eq!(entries[1].target, entries[3].target);
            let repeated = entries[2].id;
            assert_ne!(entries[0].id, repeated);
            let keys=|p:&ferrex_core::api::types::collections::OrderedCollectionPage|p.entries.iter().map(|e|e.id).collect::<Vec<_>>();
            let mut expected = keys(&page);
            let up = format!("ordered-Move up-{repeated}");
            click(state, "Edit").await;
            click(state, &up).await;
            click(state, "Cancel").await;
            assert_eq!(keys(&session.ordered(list).await.unwrap()), expected);
            click(state, "Edit").await;
            for _ in 0..2 {
                click(state, &up).await;
            }
            click(state, "ordered-save").await;
            expected[..3].rotate_right(1);
            assert_eq!(keys(&session.ordered(list).await.unwrap()), expected);
            click(state, "Edit").await;
            for _ in 0..3 {
                click(state, &format!("ordered-Move down-{repeated}")).await;
            }
            click(state, "ordered-save").await;
            expected.rotate_left(1);
            assert_eq!(keys(&session.ordered(list).await.unwrap()), expected);
        }
        assert!(state.catalog.pending.is_none());
        dispatch(
            state,
            UiShellMessage::SelectDestination(Destination::Browse(library))
                .into(),
        )
        .await;
        assert!(visible(state));
        if surface(state).detail.is_some() {
            let task = back(state).task;
            drive(state, task).await;
        }
        assert!(!surface(state).lists.visible);
        assert!(surface(state).sequence.lineup.current().is_none());
    }
}

/// Exercise Music in the selected library. Its sections should not
/// depend on the last geometry chosen for video or on a Home placement.
async fn music_card(
    state: &mut State,
    library: LibraryId,
    shelf: &str,
    kind: &str,
) -> (CatalogTarget, bool) {
    for _ in 0..5 {
        if matches!(
            surface(state).nav.visit().route,
            CatalogRoute::Titles { .. }
        ) {
            break;
        }
        let task = back(state).task;
        drive(state, task).await;
    }
    assert!(matches!(
        surface(state).nav.visit().route,
        CatalogRoute::Titles { .. }
    ));
    if surface(state).shelf != shelf {
        click(state, &format!("catalog-music-{shelf}")).await;
    }
    let s = surface(state);
    let page = s.page.as_ref().expect("music page");
    let slot = page
        .titles
        .iter()
        .position(|t| t.kind == kind)
        .expect("music card");
    let target = page.titles[slot].target.clone();
    assert_eq!(target.library, library.0.to_string());
    let favorite = page.grid.as_ref().unwrap().cards[slot].favorite;
    let control = format!(
        "poster-details-catalog-{}-{}-{}-{slot}",
        s.id,
        s.nav.visit().serial,
        library.0
    );
    click(state, &control).await;
    assert_eq!(
        surface(state).detail.as_ref().unwrap().summary.target,
        target
    );
    (target, favorite)
}

async fn music_library_return(state: &mut State, library: LibraryId) {
    for (shelf, kind) in
        [("videos", "music.recording"), ("albums", "music.release")]
    {
        let (target, favorite) = music_card(state, library, shelf, kind).await;
        detail_action(
            state,
            "favorite",
            if favorite { "Unfavorite" } else { "Favorite" },
        )
        .await;
        let task = back(state).task;
        drive(state, task).await;
        assert_eq!(state.domains.ui.state.scope, Scope::Library(library));
        let s = surface(state);
        assert_eq!(s.shelf, shelf);
        let page = s.page.as_ref().unwrap();
        let slot = page.titles.iter().position(|t| t.target == target).unwrap();
        assert_ne!(page.grid.as_ref().unwrap().cards[slot].favorite, favorite);
    }
    music_card(state, library, "albums", "music.release").await;
    let s = surface(state);
    let detail = s.detail.as_ref().unwrap();
    let track = detail
        .overview
        .as_ref()
        .unwrap()
        .listening
        .as_ref()
        .expect("album bookmark");
    assert_eq!(track.title.as_deref(), Some("Quiet"));
    assert!(track.position_ms.is_some_and(|ms| ms > 1000));
    let request = s.session().unwrap().album_window(detail).unwrap();
    let resumed = s.connection.exchange(&request).await.unwrap();
    let CatalogData::Children(children) = resumed.data else {
        panic!("album order required")
    };
    assert_eq!(children.revision, track.revision);
    assert_eq!(children.entries[0].position, track.position);
    assert_eq!(children.entries[0].child.item, track.item.0.to_string());
}

/// Capture the exact decoded signal in the native shell with a stationary
/// playback clock, including the compact controls. The generated stereo
/// levels are kept in the renderer only until this panel closes.
async fn capture_visualizer(state: &mut State) {
    use crate::domains::ui::windows::WindowKind;
    use iced::advanced::renderer::Headless;
    let Some(dir) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let attempt = state.domains.player.state.playback_attempt;
    let generation = state.domains.player.state.playback_generation;
    let size = state.window_size;
    control(state, PlayerMessage::Pause).await;
    let start = Instant::now();
    loop {
        control(state, PlayerMessage::PlaybackEventsReady).await;
        if state
            .domains
            .player
            .state
            .playback_snapshot()
            .is_some_and(|s| s.state == PlaybackState::Paused)
        {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(4));
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(sequence::display(state).is_none());
    assert!(audioviz::live::sample(state).is_some());
    crate::infra::theme::typeface::bring();
    {
        let mut fonts = iced::advanced::graphics::text::font_system()
            .write()
            .unwrap();
        fonts.load_font(lucide_icons::lucide_font_bytes().into());
        fonts.load_font(iced_aw::ICED_AW_FONT_BYTES.into());
    }
    if state.windows.get(WindowKind::Main).is_none() {
        state
            .windows
            .set(WindowKind::Main, iced::window::Id::unique());
    }
    state.windows.focused = state.windows.get(WindowKind::Main);
    let mut renderer = <iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.),
        None,
    )
    .await
    .unwrap();
    for (file, width, height, effect) in [
        (
            "listening-circle.jpg",
            1440.,
            900.,
            audioviz::Effect::CircleSplit,
        ),
        ("listening-bar.jpg", 810., 670., audioviz::Effect::Bar),
        ("listening-compact.jpg", 580., 720., audioviz::Effect::Wave),
    ] {
        click(state, &format!("visualizer-style-{}", effect as u32)).await;
        state.window_size = iced::Size::new(width, height);
        desktop_tests::draw(&mut renderer, state, &dir.join(file));
        state.window_size = size;
    }
    click(state, "visualizer-expand").await;
    assert!(audioviz::live::immersive(state));
    state.window_size = iced::Size::new(1440., 900.);
    desktop_tests::draw(
        &mut renderer,
        state,
        &dir.join("listening-immersive.jpg"),
    );
    click(state, "visualizer-next-style").await;
    assert_eq!(
        audioviz::live::options(state).effect,
        audioviz::Effect::Polygon
    );
    click(state, "visualizer-shrink").await;
    assert!(!audioviz::live::immersive(state));
    assert!(audioviz::live::sample(state).is_some());
    state.window_size = size;
    // A device rejecting an effect retires only the visible analysis.
    // The audio driver, song, transport and paused frame remain valid.
    audioviz::live::reject_frame(state);
    send(state, Message::ListeningFrame).await;
    let panel = &output(state).sequence;
    assert!(!panel.visualizing && !panel.show_lyrics && !panel.expanded);
    assert!(audioviz::live::sample(state).is_none());
    assert!(
        state
            .domains
            .player
            .state
            .playback_snapshot()
            .is_some_and(|p| p.state == PlaybackState::Paused)
    );
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    desktop_tests::draw(
        &mut renderer,
        state,
        &dir.join("listening-fallback.jpg"),
    );
    click(state, "music-visualizer").await;
    assert!(output(state).sequence.visualizing);
    drop(renderer);
    control(state, PlayerMessage::PlayPause).await;
    let start = Instant::now();
    while !state
        .domains
        .player
        .state
        .playback_snapshot()
        .is_some_and(|s| s.state == PlaybackState::Playing)
    {
        assert!(start.elapsed() < Duration::from_secs(4));
        tokio::time::sleep(Duration::from_millis(25)).await;
        control(state, PlayerMessage::PlaybackEventsReady).await;
    }
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    assert_eq!(state.domains.player.state.playback_generation, generation);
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
        // Run the cover and playlist edits independently of the other
        // client's episode status edits and Home round trips.
        if !is_video && spectrum {
            album_cover_trial(&mut state, id).await;
        }
        if is_video {
            click(&mut state, "browse-catalog-section").await;
            click(&mut state, shelf).await;
        } else {
            assert_eq!(surface(&state).shelf, "albums");
            click(&mut state, "catalog-music-songs").await;
        }
        if !is_video && !spectrum && surface(&state).mode == ViewMode::Posters {
            click(&mut state, "catalog-sort-column-title").await;
            assert_eq!(
                surface(&state).page.as_ref().unwrap().titles[0].title,
                "Quiet"
            );
            click(&mut state, "catalog-sort-column-title").await;
        }
        let data = surface(&state).page.as_ref().unwrap();
        let rows = &data.titles;
        assert_eq!(data.grid.as_ref().unwrap().cards.len(), rows.len());
        assert_eq!(rows.len(), if is_video { 1 } else { 2 });
        assert_eq!(rows[0].title, title);
        let s = surface(&state);
        let button_id = if s.mode == ViewMode::Wide || !is_video {
            "catalog-details-0".to_string()
        } else {
            format!(
                "poster-details-catalog-{}-{}-{}-0",
                s.id,
                s.nav.visit().serial,
                id.0
            )
        };
        click(&mut state, &button_id).await;
        assert!(
            shows_a_page(&state) && state.catalog.pending.is_none(),
            "Details should not start playback"
        );
        if !spectrum {
            let parent_kind = if is_video {
                "tv.series"
            } else {
                "music.release"
            };
            let detail = surface(&state).detail.as_ref().unwrap();
            let parent = detail
                .overview
                .as_ref()
                .unwrap()
                .parents
                .iter()
                .find(|p| p.kind == parent_kind)
                .unwrap()
                .target
                .item
                .0
                .to_string();
            click(&mut state, "catalog-owner-0").await;
            let shown = &surface(&state).detail.as_ref().unwrap().summary;
            assert_eq!(shown.target.item, parent);
            assert_eq!(shown.kind, parent_kind);
            let task = back(&mut state).task;
            drive(&mut state, task).await;
            if !is_video {
                assert_eq!(
                    surface(&state)
                        .sequence
                        .lineup
                        .upcoming()
                        .as_ref()
                        .map(|slot| slot.title.title.as_str()),
                    Some("Quiet"),
                    "Back should restore the Songs order"
                );
            }
        }
        let detail = surface(&state).detail.as_ref().unwrap();
        assert_eq!(detail.summary.title, title);
        if !is_video {
            assert!(detail.media.as_ref().unwrap().lyrics.is_some());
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
            let (control_id, track) = remote_playback(&state).unwrap();
            assert_eq!(track.id, original);
            let session = &state.domains.player.state;
            assert!(
                session.playback_snapshot().unwrap().target.is_audio_only(),
                "a song must use the audio target"
            );
            if spectrum {
                assert_eq!(
                    session
                        .video_opt
                        .as_ref()
                        .unwrap()
                        .stereo_analysis_supported(),
                    Some(true),
                    "the linked libmpv must expose the stereo tap"
                );
            }
            assert!(
                minimized(&state),
                "a song should stay on the current page"
            );
            assert_eq!(
                surface(&state).detail.as_ref().unwrap().summary.title,
                title
            );
            assert_eq!(sequence::display(&state), None);
            click(&mut state, "music-expand").await;
            assert!(!minimized(&state));
            assert!(output(&state).sequence.expanded);
            click(&mut state, "music-settings").await;
            assert!(output(&state).sequence.settings);
            click(&mut state, "music-close-settings").await;
            assert!(!output(&state).sequence.settings);
            click(
                &mut state,
                if spectrum {
                    "music-visualizer"
                } else {
                    "music-lyrics"
                },
            )
            .await;
            assert_eq!(state.domains.player.state.playback_attempt, attempt);
            assert_eq!(state.catalog.pending.as_ref().unwrap().id, original);
            assert_eq!(
                sequence::display(&state),
                Some(if spectrum {
                    sequence::Display::Spectrum
                } else {
                    sequence::Display::Lyrics
                })
            );
            // Opening the selected panel starts its frame subscription.
            // Background audio deliberately did not request any samples.
            let opened = std::time::Instant::now();
            loop {
                send(&mut state, Message::ListeningFrame).await;
                tokio::time::sleep(Duration::from_millis(40)).await;
                control(&mut state, PlayerMessage::PlaybackEventsReady).await;
                let player = &state.domains.player.state;
                assert_eq!(player.playback_attempt, attempt);
                assert_eq!(player.playback_generation, generation);
                if let Some(sample) =
                    player.playback_snapshot().unwrap().native_sample.as_ref()
                    && sample.requested_at >= opened
                {
                    assert!(sample.position >= Duration::from_millis(1_000));
                    break;
                }
                assert!(
                    opened.elapsed() < Duration::from_secs(3),
                    "No clock sample from the active listening panel"
                );
            }
            assert!(sequence::cue_clock(&state).unwrap() >= 1_000);
            if !spectrum {
                for showing in [false, true] {
                    let visit = output(&state).token();
                    send(
                        &mut state,
                        Message::Transport(visit, Transport::ShowLyrics),
                    )
                    .await;
                    assert_eq!(
                        sequence::display(&state),
                        showing.then_some(sequence::Display::Lyrics)
                    );
                    assert_eq!(
                        state.domains.player.state.playback_attempt,
                        attempt
                    );
                }
            } else {
                use crate::domains::ui::views::library_surface::ListeningPanel;
                // Switch at the current clock without a renderer, restart
                // or an analysis filter installed at open time.
                let wait = Instant::now();
                loop {
                    control(&mut state, PlayerMessage::PlaybackEventsReady)
                        .await;
                    send(&mut state, Message::ListeningFrame).await;
                    if let Some((at, left, right)) =
                        audioviz::live::sample(&state)
                    {
                        let peak = |bands: &[f32; 64]| {
                            bands.iter().copied().fold(0f32, f32::max)
                        };
                        assert!(
                            left.iter()
                                .chain(&right)
                                .all(|n| n.is_finite()
                                    && (0.0..=1.0).contains(n))
                        );
                        if peak(&left) > 0.02 && peak(&right) > 0.02 {
                            let strongest = |bands: &[f32; 64]| {
                                bands
                                    .iter()
                                    .enumerate()
                                    .max_by(|a, b| a.1.total_cmp(b.1))
                                    .unwrap()
                                    .0
                            };
                            assert!(
                                strongest(&left) < strongest(&right),
                                "the 260 Hz and 1400 Hz signals must stay on their own channels"
                            );
                            let clock = state
                                .domains
                                .player
                                .state
                                .playback_snapshot()
                                .unwrap()
                                .position;
                            assert!(
                                at.abs_diff(clock) < Duration::from_secs(1)
                            );
                            eprintln!(
                                "The current audio supplied both 64-band spectra at {at:?}"
                            );
                            break;
                        }
                    }
                    assert!(
                        wait.elapsed() < Duration::from_secs(4),
                        "no calibrated stereo frame"
                    );
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
                capture_visualizer(&mut state).await;
                for effect in audioviz::Effect::ALL {
                    click(
                        &mut state,
                        &format!("visualizer-style-{}", effect as u32),
                    )
                    .await;
                    assert_eq!(audioviz::live::options(&state).effect, effect);
                    assert_eq!(
                        state.domains.player.state.playback_attempt,
                        attempt
                    );
                    assert_eq!(
                        state.domains.player.state.playback_generation,
                        generation
                    );
                }
                for visible in [false, true] {
                    let visit = output(&state).token();
                    let panel = if visible {
                        ListeningPanel::Visualizer
                    } else {
                        ListeningPanel::Lyrics
                    };
                    send(
                        &mut state,
                        Message::Transport(visit, Transport::Listening(panel)),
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
            let next = output(&state)
                .sequence
                .lineup
                .upcoming()
                .expect("next song from Browse")
                .number;
            for (edit, expected) in [
                (Transport::Sleep(Some(0)), None),
                (Transport::Sleep(None), Some(next)),
                (Transport::Remove(next), None),
                (Transport::Undo, Some(next)),
            ] {
                let visit = output(&state).token();
                send(&mut state, Message::Transport(visit, edit)).await;
                let queue = &output(&state).sequence.lineup;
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
                output(&state)
                    .detail
                    .as_ref()
                    .map(|d| d.summary.title.as_str()),
                Some("Quiet"),
                "Next recording: pending {} · output {:?} · playback {:?} · queue {:?}",
                state.catalog.pending.is_some(),
                output(&state).notice,
                state
                    .domains
                    .player
                    .state
                    .playback_snapshot()
                    .map(|s| (s.state, s.position)),
                state.orders
            );
            assert_eq!(
                state.domains.player.state.playback_generation,
                generation
            );
            assert_eq!(state.domains.player.state.playback_attempt, attempt);
            assert_ne!(state.catalog.pending.as_ref().unwrap().id, original);
            let (continued, recording) = remote_playback(&state)
                .expect("continuous playback retains the remote session");
            assert_eq!(continued, control_id);
            assert_ne!(recording.id, track.id);
            assert_eq!(output(&state).sequence.visualizing, spectrum);
            advance(&mut state, false, 1000).await;
            eprintln!(
                "Two authorized recordings reached one continuous player, spectrum={spectrum}"
            );
            let visit = output(&state).token();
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
                let s = output(&state);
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
                let s = output(&state);
                let detail = s.detail.as_ref().unwrap();
                assert_eq!(detail.summary.title, expected, "{:?}", s.notice);
                let slot = s.sequence.lineup.current().unwrap();
                assert_eq!(slot.number, next);
                assert_eq!(slot.title.target, detail.summary.target);
                assert_eq!(s.sequence.lyrics.sheet, 1);
                assert_eq!(s.sequence.adjustment, 100);
                assert_eq!(s.sequence.visualizing, spectrum);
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
            if !spectrum {
                let attempt = state.domains.player.state.playback_attempt;
                let original = state.catalog.pending.as_ref().unwrap().id;
                let current =
                    output(&state).sequence.lineup.current().unwrap().number;
                for (control, kind) in [
                    ("music-open-album", "music.release"),
                    ("music-open-artist", "music.artist"),
                ] {
                    click(&mut state, control).await;
                    assert!(minimized(&state));
                    let page = surface(&state).detail.as_ref().unwrap();
                    assert_eq!(page.summary.kind, kind);
                    let output = state.catalog.output().unwrap();
                    assert_eq!(
                        output.sequence.lineup.current().unwrap().number,
                        current
                    );
                    let visit = output.token();
                    send(
                        &mut state,
                        Message::Transport(visit, Transport::Expand),
                    )
                    .await;
                    assert!(!minimized(&state));
                    assert_eq!(
                        state.domains.player.state.playback_attempt,
                        attempt
                    );
                    assert_eq!(
                        state.catalog.pending.as_ref().unwrap().id,
                        original
                    );
                }
            }
        }
        stop(&mut state).await;
        if is_video && !spectrum {
            watched_trial(&mut state, id).await;
        }
    }
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Home).into(),
    )
    .await;
    if !spectrum {
        // This comes through actual discovery, including account-specific
        // card facts. Keep both the Home caller and the last Browse library.
        {
            let (key, kind, library) = ("anime", "tv.series", video);
            assert!(
                home_rows(&state)
                    .iter()
                    .flat_map(|row| &row.titles)
                    .all(|title| !title.kind.starts_with("music."))
            );
            let (owner, rows) = feed::current(&state).expect("Home loaded");
            let row = rows
                .iter()
                .position(|s| s.key == key)
                .expect("recent shelf");
            let slot = rows[row]
                .titles
                .iter()
                .position(|t| t.kind == kind)
                .expect("recent title");
            assert_eq!(rows[row].cards.len(), rows[row].titles.len());
            let target = rows[row].titles[slot].target.clone();
            assert_eq!(target.library, library.0.to_string());
            let favorite = rows[row].cards[slot].favorite;
            send(
                &mut state,
                Message::Feed(owner, feed::Event::Open(row, slot)),
            )
            .await;
            assert_eq!(
                surface(&state).detail.as_ref().unwrap().summary.target,
                target
            );
            let label = if favorite { "Unfavorite" } else { "Favorite" };
            detail_action(&mut state, "favorite", label).await;
            assert_eq!(
                desktop::back_label(&state).as_deref(),
                Some("Back to Home")
            );
            let task = back(&mut state).task;
            drive(&mut state, task).await;
            assert_eq!(state.domains.ui.state.scope, Scope::Home);
            assert_eq!(
                state.domains.ui.state.library_surfaces.browse_library,
                Some(audio)
            );
            let updated =
                home_rows(&state).iter().find(|r| r.key == key).unwrap();
            let slot = updated
                .titles
                .iter()
                .position(|t| t.target == target)
                .unwrap();
            assert_ne!(updated.cards[slot].favorite, favorite);
        }
        let (owner, rows) = feed::current(&state).unwrap();
        let row = rows
            .iter()
            .position(|r| r.key == "watching")
            .expect("Continue anime");
        let target = rows[row].titles[0].target.clone();
        let at = rows[row].cards[0].position_ms;
        assert!(at.is_some_and(|ms| ms > 0));
        send(
            &mut state,
            Message::Feed(owner, feed::Event::Finish(row, 0)),
        )
        .await;
        assert!(!visible(&state));
        assert_eq!(state.domains.ui.state.scope, Scope::Home);
        assert!(!home_rows(&state).iter().any(|r| r.key == "watching"));
        let detail = feed::open_title(&mut state, target);
        drive(&mut state, detail.task).await;
        let viewer = surface(&state)
            .detail
            .as_ref()
            .unwrap()
            .media
            .as_ref()
            .unwrap()
            .viewer
            .as_ref()
            .unwrap();
        assert!(viewer.finished);
        assert_eq!(viewer.position_ms, at);
        detail_action(&mut state, "mark", "Mark unwatched").await;
        let task = back(&mut state).task;
        drive(&mut state, task).await;
        assert!(home_rows(&state).iter().any(|r| r.key == "watching"));
    }
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::BrowseAll).into(),
    )
    .await;
    assert_eq!(state.domains.ui.state.scope, Scope::Library(audio));
    assert!(visible(&state));
    if !spectrum {
        music_library_return(&mut state, audio).await;
        let hint = surface(&state)
            .detail
            .as_ref()
            .unwrap()
            .overview
            .as_ref()
            .unwrap()
            .listening
            .as_ref()
            .expect("album bookmark");
        let at = hint.position_ms.unwrap();
        let item = hint.item.0.to_string();
        click(&mut state, "detail-action-order-play").await;
        assert!(minimized(&state));
        assert_eq!(
            surface(&state).detail.as_ref().unwrap().summary.kind,
            "music.release"
        );
        let opened = output(&state).detail.as_ref().unwrap();
        assert_eq!(opened.summary.title, "Quiet");
        assert_eq!(opened.summary.target.item, item);
        let active = state
            .catalog
            .pending
            .as_ref()
            .unwrap()
            .active
            .as_ref()
            .unwrap();
        assert_eq!(active.playback.resume_ms, Some(at));
        advance(&mut state, false, at + 500).await;
        stop(&mut state).await;
    } else {
        drop(state);
        profiles::saved_album(endpoint, audio).await;
    }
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
        UiShellMessage::SelectDestination(Destination::Home).into(),
    )
    .await;
    assert!(!home_rows(&state).iter().any(|r| r.key == "songs"));
    assert!(!home_rows(&state).iter().any(|r| r.key == "listening"));
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(sound)).into(),
    )
    .await;
    click(&mut state, "catalog-music-songs").await;
    assert_eq!(
        surface(&state).page.as_ref().unwrap().titles[0].title,
        "Piano"
    );
    click(&mut state, "catalog-details-0").await;
    click(&mut state, "detail-action-play").await;
    advance(&mut state, false, 3300).await;
    stop(&mut state).await;
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Home).into(),
    )
    .await;
    assert!(!home_rows(&state).iter().any(|r| r.key == "listening"));
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(sound)).into(),
    )
    .await;
    if surface(&state).shelf != "songs" {
        click(&mut state, "catalog-music-songs").await;
    }
    click(&mut state, "browse-filter-open").await;
    click(&mut state, "catalog-filter-activity").await;
    click(&mut state, "catalog-activity-resume").await;
    click(&mut state, "browse-filter-apply").await;
    let page = surface(&state).page.as_ref().unwrap();
    assert_eq!(page.titles[0].title, "Piano");
    let at = page.grid.as_ref().unwrap().cards[0]
        .position_ms
        .expect("published bookmark");
    assert!(at >= 1500);
    click(&mut state, "catalog-play-0").await;
    assert!(plays(&state));
    assert!(!output(&state).replay);
    let player = state
        .catalog
        .pending
        .as_ref()
        .unwrap()
        .active
        .as_ref()
        .unwrap();
    assert_eq!(player.playback.resume_ms, Some(at));
    advance(&mut state, false, at + 500).await;
    // Play from a Songs row keeps the filtered list as the return point.
    // No song detail was visited on this pass.
    assert!(minimized(&state));
    control(&mut state, PlayerMessage::Pause).await;
    control(&mut state, PlayerMessage::NavigateBack).await;
    assert!(visible(&state));
    assert!(state.catalog.pending.is_none());
    let returned = surface(&state);
    assert!(returned.detail.is_none());
    assert_eq!(returned.shelf, "songs");
    assert_eq!(returned.browser.activity, Some("resume"));
    assert_eq!(returned.page.as_ref().unwrap().titles[0].title, "Piano");
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Home).into(),
    )
    .await;
    assert!(!home_rows(&state).iter().any(|r| r.key == "songs"));
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(sound)).into(),
    )
    .await;
    if surface(&state).shelf != "songs" {
        click(&mut state, "catalog-music-songs").await;
    }
    if surface(&state).browser.activity.is_some() {
        click(&mut state, "catalog-clear-activity").await;
    }
    let s = surface(&state);
    assert_eq!(s.shelf, "songs");
    assert_eq!(s.page.as_ref().unwrap().titles[0].title, "Piano");
}

#[cfg(target_os = "linux")]
mod profiles;

#[cfg(target_os = "linux")]
mod group;

mod timing;

/// Reuse the stopped episode, the server that scanned it and the real navigation
/// controls. Manual marks must preserve this exact file's playback position.
async fn watched_trial(state: &mut State, library: LibraryId) {
    fn watched(state: &State) -> (bool, Option<u64>) {
        let v = surface(state)
            .detail
            .as_ref()
            .unwrap()
            .media
            .as_ref()
            .unwrap()
            .viewer
            .as_ref()
            .unwrap();
        (v.finished, v.position_ms)
    }
    fn first(state: &State, library: LibraryId) -> String {
        let s = surface(state);
        if s.mode == ViewMode::Wide {
            "catalog-details-0".to_owned()
        } else {
            format!(
                "poster-details-catalog-{}-{}-{}-0",
                s.id,
                s.nav.visit().serial,
                library.0
            )
        }
    }
    let (before, pos) = watched(state);
    assert!(!before && pos.is_some_and(|ms| ms > 0));
    detail_action(state, "mark", "Mark watched").await;
    assert_eq!(watched(state), (true, pos), "{:?}", surface(state).notice);
    let task = back(state).task;
    drive(state, task).await;
    let s = surface(state);
    assert!(s.page.as_ref().unwrap().grid.as_ref().unwrap().cards[0].finished);
    click(state, "browse-catalog-section").await;
    click(state, "Series").await;
    let show = first(state, library);
    click(state, &show).await;
    let count = |s: &State| {
        surface(s)
            .detail
            .as_ref()
            .unwrap()
            .overview
            .as_ref()
            .unwrap()
            .watched
    };
    let badge = |s: &State| {
        surface(s).inline.titles().find_map(|(t, facts)| {
            (t.kind == "tv.episode").then_some(facts?.finished)
        })
    };
    assert_eq!(count(state), 1);
    assert_eq!(badge(state), Some(true));
    let next = |s: &State| {
        surface(s)
            .detail
            .as_ref()
            .unwrap()
            .overview
            .as_ref()
            .unwrap()
            .following
            .clone()
    };
    assert!(
        next(state).is_none(),
        "a manual mark should advance past a saved position"
    );
    for accept in [false, true] {
        detail_action(state, "mark", "Mark episodes…").await;
        assert!(
            matches!(surface(state).watch, watch::Panel::Choice),
            "series status should offer both actions before editing"
        );
        click(state, "mark-off").await;
        let watch::Panel::Confirm(plan) = &surface(state).watch else {
            panic!("missing preview {:?}", surface(state).notice)
        };
        assert_eq!((plan.changed, plan.resolved, plan.watched), (1, 1, false));
        assert_eq!(count(state), 1);
        click(
            state,
            if accept {
                "mark-confirm"
            } else {
                "mark-cancel"
            },
        )
        .await;
        assert!(!surface(state).watch.visible());
        assert_eq!(count(state), if accept { 0 } else { 1 });
        assert_eq!(badge(state), Some(!accept));
        if accept {
            assert_eq!(next(state).unwrap().position_ms, pos);
        } else {
            assert!(next(state).is_none());
        }
    }
    let task = back(state).task;
    drive(state, task).await;
    click(state, "browse-catalog-section").await;
    click(state, "Episodes").await;
    let episode = first(state, library);
    click(state, &episode).await;
    assert_eq!(watched(state), (false, pos));
}
