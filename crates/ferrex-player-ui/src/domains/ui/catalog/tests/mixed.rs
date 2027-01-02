use super::*;
use crate::domains::ui::playback_ui::orders as private_queue;

// A header search grows to fill its cell. In a page column the same
// widget can silently take half the viewport and push the list below it.
fn check_playlist_field(state: &State, id: &'static str) {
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
    let field = ui
        .find(iced_test::selector::id(id.to_owned()))
        .unwrap()
        .bounds();
    let kit = state.domains.ui.state.size_provider.kit();
    assert!(
        field.height > 0.
            && field.height <= kit.px(ferrex_player_kit::height::CONTROL) + 1.,
        "{id} {field:?}"
    );
    assert!(
        field.y + field.height < state.window_size.height * 0.5,
        "{id} {field:?}"
    );
}

/// A controlled, silent playback loop with both catalog and queue reducers.
/// Wait through a history flush and a decoder reset between items.
async fn mixed_settle(state: &mut State) {
    // Also drive the original viewing, including its final observation,
    // across a handoff from an ordinary movie or episode back to music.
    let task = crate::domains::ui::playback_ui::ordinary::synchronize(state);
    drive(state, task).await;
    let task = private_queue::synchronize(state);
    drive(state, task).await;
}

async fn mixed_ready(state: &mut State, name: &str, video: bool) {
    let waiting = Instant::now();
    loop {
        if waiting.elapsed() >= Duration::from_secs(12) {
            let p = &state.domains.player.state;
            let s = state.catalog.output();
            panic!(
                "No playing {name}. Queue {:?}, owned {}, switch {}, attempt {}, idle {}, \
                source {}, snapshot {:?}, catalog current {}, pending {}, available {}, \
                title {:?}, notice {:?}, viewing pending {}, retry {}, recovery {}",
                state.orders,
                private_queue::owns(state),
                private_queue::can_offer_switch(state),
                p.playback_attempt,
                p.idle(),
                p.current_source.is_some(),
                p.playback_snapshot().map(|s| (
                    s.state,
                    s.position,
                    s.last_error.is_some()
                )),
                active(state).is_some(),
                state.catalog.pending.is_some(),
                playback::available(state),
                s.and_then(|s| s.detail.as_ref())
                    .map(|d| d.summary.title.as_str()),
                s.and_then(|s| s.notice.as_deref()),
                state.ordinary_playback.starting(),
                state.ordinary_playback.retry_available(),
                p.ordinary_recovery_pending
            );
        }
        control(state, PlayerMessage::PlaybackEventsReady).await;
        send(state, Message::Tick).await;
        mixed_settle(state).await;
        if let Some(player) = state.domains.player.state.playback_snapshot()
            && player.state == PlaybackState::Playing
            && player.position >= Duration::from_millis(650)
            && let Some(s) = state.catalog.output()
            && s.detail.as_ref().is_some_and(|d| d.summary.title == name)
            && private_queue::can_offer_switch(state)
        {
            assert_eq!(player.video.is_some(), video);
            eprintln!("Queue decoder opened {name} with picture={video}");
            break;
        }
        tokio::time::sleep(Duration::from_millis(45)).await;
    }
}

async fn queue_event(state: &mut State, action: private_queue::Action) {
    let task = private_queue::apply(state, action).task;
    drive(state, task).await;
    mixed_settle(state).await;
}

async fn recent_mix(
    state: &State,
) -> ferrex_core::api::types::catalog::RecentOrder {
    use ferrex_core::api::types::catalog::{OrderAction, OrderReply};
    let account = state.content_access.as_ref().unwrap().account_id;
    let connection = state.companion_api.catalog_connection(account).unwrap();
    let grant = connection.grant().unwrap();
    let OrderReply::Recent(mut recent) = connection
        .working_order(&grant, OrderAction::Recent)
        .await
        .unwrap()
    else {
        panic!("recent queues")
    };
    assert_eq!(recent.len(), 1);
    recent.pop().unwrap()
}

pub(super) async fn order_gallery(
    state: &mut State,
) -> impl FnMut(&mut State, &str) + use<> {
    use crate::domains::ui::windows::WindowKind;
    use iced::advanced::renderer::Headless;
    let mut capture = None;
    if let Some(dir) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") {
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
        let renderer = <iced::Renderer as Headless>::new(
            iced::Font::with_name("Inter"),
            iced::Pixels(16.),
            None,
        )
        .await
        .unwrap();
        capture = Some((renderer, std::path::PathBuf::from(dir)));
    }
    move |s: &mut State, name: &str| {
        if let Some((renderer, directory)) = &mut capture {
            let file = directory.join(name);
            match name {
                "playlist-hint.jpg" => {
                    desktop_tests::draw_hint(renderer, s, &file, "ordered-edit")
                }
                "up-next-hint.jpg" => desktop_tests::draw_hint(
                    renderer,
                    s,
                    &file,
                    "music-edit-queue",
                ),
                _ => desktop_tests::draw(renderer, s, &file),
            }
        }
    }
}

/// Exercise the Collections surface with a real account and the same
/// generated Music and Anime objects the decoders just acknowledged.
async fn save_and_edit(state: &mut State, queue: Uuid, play: Uuid) {
    use crate::domains::ui::collections::{
        CollectionsMessage, ordered::Action as List,
    };

    let scope = state.content_access.as_ref().unwrap();
    let session = state
        .api_service
        .collection_authoring_session(scope.account_id, scope.server_id)
        .await
        .unwrap();
    let mut shot = order_gallery(state).await;

    queue_event(state, private_queue::Action::Open).await;
    let (_, _, rows) = state.orders.visible_cards(state).expect("queue window");
    assert_eq!(rows.len(), 3);
    assert!(
        rows[0].music.is_some()
            && rows[1].music.is_none()
            && rows[2].music.is_some()
    );
    assert_ne!(rows[0].id, rows[2].id);
    shot(state, "working-order.jpg");
    click(state, "queue-save-copy").await;
    shot(state, "save-order.jpg");
    click(state, "queue-save-choose").await;
    check_playlist_field(state, "ordered-find-existing");
    shot(state, "choose-destination.jpg");
    let name = "By the sea";
    dispatch(
        state,
        CollectionsMessage::Ordered(List::Name(name.into())).into(),
    )
    .await;
    click(state, "ordered-new").await;
    let list = session
        .ordered_directory()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.title == name)
        .unwrap();
    assert!(list.playlist && list.editable);
    let id = list.collection_id;
    assert!(session.ordered(id).await.unwrap().entries.is_empty());
    click(state, "ordered-save").await;
    let before = session.ordered(id).await.unwrap();
    let names =
        |p: &ferrex_core::api::types::collections::OrderedCollectionPage| {
            p.entries
                .iter()
                .map(|e| e.title.clone())
                .collect::<Vec<_>>()
        };
    assert_eq!(names(&before), ["Calibration", "Tide", "Quiet"]);
    assert!(
        before.entries[0]
            .music
            .as_ref()
            .unwrap()
            .cover_revision
            .is_some()
    );
    check_playlist_field(state, "ordered-filter");
    shot(state, "mixed-playlist.jpg");
    let wide = state.window_size;
    state.window_size = iced::Size::new(630., 740.);
    check_playlist_field(state, "ordered-filter");
    shot(state, "playlist-compact.jpg");
    shot(state, "playlist-hint.jpg");
    state.window_size = wide;
    click(state, "ordered-edit").await;
    let film = before.entries[1].id;
    click(state, &format!("ordered-Move to…-{film}")).await;
    shot(state, "playlist-move.jpg");
    click(state, "Cancel move").await;
    click(state, &format!("ordered-Move to…-{film}")).await;
    let first = before.entries[0].id;
    click(state, &format!("ordered-Place before-{first}")).await;
    // Placement changes only the local preview until Save.
    assert_eq!(session.ordered(id).await.unwrap(), before);
    click(state, "ordered-save").await;
    let edited = session.ordered(id).await.unwrap();
    assert!(edited.revision > before.revision);
    assert_eq!(edited.entries[0].id, film);
    assert_eq!(names(&edited), ["Tide", "Calibration", "Quiet"]);
    // Editing listening policy must affect the next start without
    // rewriting any ordered member or replacing the active personal queue.
    assert!(edited.record_listens);
    let active = state.domains.player.state.playback_attempt;
    click(state, "ordered-tools").await;
    click(state, "Listening options").await;
    click(state, "Independent").await;
    shot(state, "playlist-listening.jpg");
    click(state, "Save changes").await;
    let quiet = session.ordered(id).await.unwrap();
    assert!(!quiet.record_listens);
    assert_eq!(quiet.entries, edited.entries);
    assert_eq!(active, state.domains.player.state.playback_attempt);
    assert_eq!(recent_mix(state).await.cursor.unwrap().play, play);
    click(state, "ordered-tools").await;
    click(state, "Independent").await;
    click(state, "Record history").await;
    click(state, "Save changes").await;
    let edited = session.ordered(id).await.unwrap();
    assert!(edited.record_listens);
    assert_eq!(quiet.entries, edited.entries);
    assert_eq!(active, state.domains.player.state.playback_attempt);
    let card = session
        .playlist_directory()
        .await
        .unwrap()
        .into_iter()
        .find(|p| p.collection_id == id)
        .expect("playlist directory item")
        .card
        .expect("authorized first page");
    assert_eq!(card.total, 3);
    assert_eq!(
        card.duration_ms, None,
        "a mixed playlist must not claim a music-only runtime"
    );
    let lead = card.lead.expect("music fallback");
    assert!(edited.entries.contains(&lead) && lead.music.is_some());
    dispatch(state, private_queue::playlists()).await;
    let (_, rows) =
        crate::domains::ui::collections::ordered::directory_covers(state)
            .expect("visible directory");
    assert!(rows.into_iter().any(|item| item == &lead));
    check_playlist_field(state, "playlists-search");
    shot(state, "playlist-browser.jpg");
    click(state, "playlist-recent").await;
    shot(state, "playlist-recents.jpg");
    click(state, "queue-close").await;
    click(state, "Editable").await;
    click(state, &format!("ordered-destination-{id}")).await;
    let recent = recent_mix(state).await;
    assert_eq!(recent.id, queue);
    assert_eq!(recent.cursor.unwrap().play, play);
    assert_eq!(recent.index, 2);
    eprintln!(
        "Saved a mixed queue, moved one episode, reopened the playlist and kept personal playback."
    );
    // A second editor changes the order after the listener saw the
    // switch prompt. The old player must survive that confirmation.
    use ferrex_core::api::types::collections::{
        EditOrderedCollection, OrderedCollectionEdit,
    };
    let attempt = state.domains.player.state.playback_attempt;
    // Loading the order for an invitation may open the existing switch
    // confirmation. Neither a code nor a device handoff predates consent.
    click(state, "ordered-open-group").await;
    shot(state, "playlist-together.jpg");
    click(state, "ordered-invite").await;
    click(state, "queue-cancel").await;
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    assert!(!crate::remote::party::sharing_order(state));
    assert_eq!(recent_mix(state).await.cursor.unwrap().play, play);
    queue_event(state, private_queue::Action::Close).await;
    click(state, "ordered-play").await;
    let stale = EditOrderedCollection {
        operation_id: Uuid::now_v7(),
        expected_revision: edited.revision,
        observation: edited.observation,
        keep_all: true,
        edits: vec![OrderedCollectionEdit::Move {
            entry: film,
            before: None,
        }],
    };
    session.edit_ordered(id, &stale).await.unwrap();
    click(state, "queue-confirm").await;
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    assert!(private_queue::can_offer_switch(state));
    assert_eq!(recent_mix(state).await.cursor.unwrap().play, play);
    click(state, "queue-close").await;
    eprintln!(
        "A concurrent edit invalidated the new order and preserved the live output."
    );
    // The new edition starts with adjacent audio. The current order and
    // the edited collection must have separate identities and clocks.
    let fresh = session.ordered(id).await.unwrap();
    assert_eq!(names(&fresh), ["Calibration", "Quiet", "Tide"]);
    let playback = private_queue::play_collection(state, id, fresh.revision);
    drive(state, playback.task).await;
    click(state, "queue-confirm").await;
    mixed_ready(state, "Calibration", false).await;
    let first = state.catalog.pending.as_ref().unwrap().id;
    let attempt = state.domains.player.state.playback_attempt;
    let generation = state.domains.player.state.playback_generation;
    #[cfg(all(feature = "desktop-integration", target_os = "linux"))]
    let (playing_id, _) =
        crate::media_keys::check_transport(state, (false, true), None);
    let token = state.catalog.output().unwrap().token();
    send(state, Message::Transport(token, Transport::Sleep(Some(15)))).await;
    mixed_ready(state, "Quiet", false).await;
    assert_eq!(attempt, state.domains.player.state.playback_attempt);
    assert_eq!(generation, state.domains.player.state.playback_generation);
    assert_ne!(first, state.catalog.pending.as_ref().unwrap().id);
    #[cfg(all(feature = "desktop-integration", target_os = "linux"))]
    drop(crate::media_keys::check_transport(
        state,
        (true, true),
        Some(playing_id),
    ));
    assert!(private_queue::owns(state));
    let mut view = state.catalog.output().unwrap().sequence.lineup.window(0, 0);
    private_queue::project(state, &mut view);
    assert_eq!(
        (view.index, view.total, view.sleep_minutes),
        (1, 3, Some(15))
    );
    control(state, PlayerMessage::Pause).await;
    let pause = Instant::now();
    loop {
        control(state, PlayerMessage::PlaybackEventsReady).await;
        mixed_settle(state).await;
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
            pause.elapsed() < Duration::from_secs(4),
            "decoder did not acknowledge Pause"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    if minimized(state) {
        click(state, "music-expand").await;
    }
    if !state.catalog.output().unwrap().sequence.expanded {
        click(state, "music-queue").await;
    }
    let (_, _, rows) = state.orders.visible_cards(state).expect("Up Next");
    assert_eq!(
        rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
        ["Calibration", "Quiet", "Tide"]
    );
    assert!(
        rows[0].music.is_some()
            && rows[1].music.is_some()
            && rows[2].music.is_none()
    );
    shot(state, "mixed-up-next.jpg");
    shot(state, "up-next-hint.jpg");
    state.window_size = iced::Size::new(630., 740.);
    shot(state, "up-next-compact.jpg");
    // A compact player on an enlarged desktop must retain its transport.
    let scale = state.domains.ui.state.scaling_context;
    state.window_size = iced::Size::new(800., 720.);
    state.domains.ui.state.scaling_context.set_user_scale(1.5);
    crate::domains::settings::update::refresh_scaled_runtime(state);
    shot(state, "up-next-large-type.jpg");
    state.domains.ui.state.scaling_context = scale;
    crate::domains::settings::update::refresh_scaled_runtime(state);
    state.window_size = wide;
    click(state, "music-edit-queue").await;
    // Saving the remaining two items needs a second review. Going back
    // must not change the saved source, live order or playback.
    queue_event(state, private_queue::Action::SaveCollection).await;
    click(state, "queue-remaining").await;
    click(state, "queue-review-source").await;
    shot(state, "replace-preview.jpg");
    click(state, "queue-replace-back").await;
    click(state, "queue-save-cancel").await;
    click(state, "queue-close").await;
    assert_eq!(
        names(&session.ordered(id).await.unwrap()),
        ["Calibration", "Quiet", "Tide"]
    );
    assert_eq!(attempt, state.domains.player.state.playback_attempt);
    use ferrex_core::api::types::catalog::{OrderAction, OrderReply};
    let account = state.content_access.as_ref().unwrap().account_id;
    let connection = state.companion_api.catalog_connection(account).unwrap();
    let grant = connection.grant().unwrap();
    let OrderReply::Recent(recents) = connection
        .working_order(&grant, OrderAction::Recent)
        .await
        .unwrap()
    else {
        panic!("recent queues")
    };
    assert_eq!(recents.len(), 2);
    let resumed = recents.iter().find(|r| r.id == queue).unwrap();
    assert!(!resumed.active);
    assert_eq!(resumed.cursor.unwrap().play, play);
    let next = recents.iter().find(|r| r.collection == Some(id.0)).unwrap();
    assert_ne!(next.id, queue);
    assert_eq!((next.index, next.total), (1, 3));
    assert!(
        next.cursor.unwrap().position_ms >= 500,
        "gapless checkpoint {} ms, paused clock {:?}",
        next.cursor.unwrap().position_ms,
        state
            .domains
            .player
            .state
            .playback_snapshot()
            .map(|p| p.position)
    );
    eprintln!(
        "Saved the prior queue and crossed an authorized audio boundary without restarting the decoder."
    );
    let saved = next.cursor.unwrap();
    for (name, video) in [("Quiet video", true), ("Quiet", false)] {
        let s = output(state);
        let token = s.token();
        let link =
            &s.detail.as_ref().unwrap().media.as_ref().unwrap().related[0];
        assert!(link.same_timeline);
        let target = link.item.clone();
        send(
            state,
            Message::Transport(token, Transport::Alternative(target.clone())),
        )
        .await;
        mixed_ready(state, name, video).await;
        assert!(private_queue::owns(state));
        control(state, PlayerMessage::Pause).await;
        mixed_settle(state).await;
        let OrderReply::Recent(after) = connection
            .working_order(&grant, OrderAction::Recent)
            .await
            .unwrap()
        else {
            panic!("recent queues")
        };
        assert_eq!(after.len(), 2);
        let kept = after
            .iter()
            .find(|q| q.id == next.id)
            .expect("mixed order remains current");
        state.orders.check_presentation(next.id, &target, kept);
        assert_eq!((kept.title.as_str(), kept.index, kept.total), (name, 1, 3));
        assert!(kept.target.version.is_some());
        assert_eq!(kept.cursor.unwrap().play, saved.play);
        assert_eq!(kept.cursor.unwrap().occurrence, saved.occurrence);
        assert_eq!(kept.collection, Some(id.0));
    }
    assert_eq!(
        names(&session.ordered(id).await.unwrap()),
        ["Calibration", "Quiet", "Tide"]
    );
    eprintln!(
        "A video switch and return kept the mixed queue, saved order and listening occurrence intact."
    );
}

/// Exercise the installed journey's messages against the real server and mpv
/// without a display. Picture composition requires catalog_installed_desktop.
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "driven by library_console using generated audio and animation"]
async fn catalog_listening_desktop() {
    use service_trial::{Advance, Journey};
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).unwrap();
    let args = input.split_whitespace().collect::<Vec<_>>();
    let &[url, account, token] = args.as_slice() else {
        panic!("test server required")
    };
    assert!(url.starts_with("http://127.0.0.1:"));
    let mut state = client(url, account, token).await;
    let mut visit = Journey::default();
    let mut waiting = Instant::now();
    let mut pages = vec![];
    loop {
        control(&mut state, PlayerMessage::PlaybackEventsReady).await;
        send(&mut state, Message::Tick).await;
        mixed_settle(&mut state).await;
        if let Some(action) = visit.advance_without_display(&state) {
            eprintln!("listening next={:?}", visit.stage());
            waiting = Instant::now();
            match action {
                Advance::Send(message) => {
                    // The root handles Back before it can become an exit in
                    // the decoder. Exercise the same dispatch as the window.
                    let task = match *message {
                        input @ DomainMessage::Player(_) => {
                            crate::update::update(&mut state, input)
                        }
                        input => Task::done(input),
                    };
                    drive(&mut state, task).await;
                }
                Advance::Capture(page) => pages.push(page),
                Advance::Complete => break,
            }
        }
        assert!(
            waiting.elapsed() < Duration::from_secs(15),
            "waiting at {:?}, queue {:?}, title {:?}, view {:?}, player {:?}, in background {}, idle {}, released {}",
            visit.stage(),
            state.orders,
            state
                .catalog
                .output()
                .and_then(|s| s.detail.as_ref())
                .map(|d| &d.summary.title),
            state.domains.ui.state.view,
            state
                .domains
                .player
                .state
                .playback_snapshot()
                .map(|p| (p.state, p.position, p.target)),
            crate::domains::ui::playback_ui::background::active(&state),
            state.domains.player.state.idle(),
            state.orders.trial_released()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        pages,
        ["01-album.png", "02-listening.png", "03-collection.png"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "driven by library_console using generated audio and animation"]
async fn catalog_mixed_desktop() {
    use private_queue::Action as Order;
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).unwrap();
    let args = input.split_whitespace().collect::<Vec<_>>();
    let &[url, account, token] = args.as_slice() else {
        panic!("test server required")
    };
    assert!(url.starts_with("http://127.0.0.1:"));
    let mut state = client(url, account, token).await;
    let browse = |state: &State, name: &str| {
        destinations::browse_libraries(state)
            .find(|l| l.name == name)
            .unwrap()
            .id
    };
    let animation = browse(&state, "Animation");
    let choose =
        |id| UiShellMessage::SelectDestination(Destination::Browse(id)).into();
    start_album(&mut state).await;
    let first = recent_mix(&state).await;
    assert_eq!(first.total, 2);
    let attempt = state.domains.player.state.playback_attempt;
    dispatch(&mut state, choose(animation)).await;
    click(&mut state, "browse-catalog-section").await;
    click(&mut state, "Episodes").await;
    let episode = surface(&state).page.as_ref().unwrap().titles[0]
        .target
        .clone();
    let episode = order_bridge::reference(&episode).unwrap();
    let s = surface(&state);
    let button = if s.mode == ViewMode::Wide {
        "catalog-details-0".to_owned()
    } else {
        format!(
            "poster-details-catalog-{}-{}-{}-0",
            s.id,
            s.nav.visit().serial,
            animation.0
        )
    };
    click(&mut state, &button).await;
    assert_eq!(
        surface(&state).detail.as_ref().unwrap().summary.title,
        "Tide"
    );
    click(&mut state, "detail-action-play").await;
    click(&mut state, "queue-cancel").await;
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    detail_action(&mut state, "play-next", "Play next").await;
    let inserted = recent_mix(&state).await;
    assert_eq!(
        (inserted.id, inserted.total, inserted.index),
        (first.id, 3, 0)
    );
    assert_eq!(first.cursor.unwrap().play, inserted.cursor.unwrap().play);
    click(&mut state, "queue-close").await;
    click(&mut state, "music-open-queue").await;
    control(&mut state, PlayerMessage::Pause).await;
    mixed_settle(&mut state).await;
    let (_, _, rows) = state
        .orders
        .visible_cards(&state)
        .expect("queue opened on the insertion");
    let (song, inserted_key) = (rows[2].id, rows[1].id);
    click(&mut state, &format!("queue-move-{song}")).await;
    {
        let mut shot = order_gallery(&mut state).await;
        shot(&mut state, "queue-move.jpg");
    }
    click(&mut state, &format!("queue-before-{inserted_key}")).await;
    let (_, _, rows) = state.orders.visible_cards(&state).expect("moved order");
    assert_eq!(rows[1].id, song);
    assert_eq!(rows[2].id, inserted_key);
    click(&mut state, "queue-undo").await;
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    control(&mut state, PlayerMessage::Play).await;
    click(&mut state, "queue-close").await;
    queue_event(&mut state, Order::Step(true)).await;
    mixed_ready(&mut state, "Tide", true).await;
    let playing = recent_mix(&state).await;
    assert_eq!((playing.index, playing.target.reference), (1, episode));
    #[cfg(all(feature = "desktop-integration", target_os = "linux"))]
    let video_id = {
        let (token, step) =
            crate::media_keys::check_transport(&state, (true, true), None);
        drive(&mut state, Task::done(step.unwrap())).await;
        token
    };
    #[cfg(not(all(feature = "desktop-integration", target_os = "linux")))]
    queue_event(&mut state, Order::Step(true)).await;
    mixed_ready(&mut state, "Quiet", false).await;
    #[cfg(all(feature = "desktop-integration", target_os = "linux"))]
    drop(crate::media_keys::check_transport(
        &state,
        (true, false),
        Some(video_id),
    ));
    let tail = recent_mix(&state).await;
    assert_eq!((tail.id, tail.total, tail.index), (first.id, 3, 2));
    control(&mut state, PlayerMessage::Pause).await;
    mixed_settle(&mut state).await;
    control(&mut state, PlayerMessage::Stop).await;
    for _ in 0..10 {
        mixed_settle(&mut state).await;
        if !recent_mix(&state).await.active {
            break;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    let saved = recent_mix(&state).await;
    assert!(!saved.active);
    let checkpoint = saved.cursor.unwrap();
    assert!(checkpoint.position_ms > 0);
    let mut again = client(url, account, token).await;
    queue_event(&mut again, Order::Recent).await;
    queue_event(&mut again, Order::Restore(saved.id, saved.revision, false))
        .await;
    mixed_ready(&mut again, "Quiet", false).await;
    let resumed = recent_mix(&again).await;
    assert_eq!(resumed.id, first.id);
    assert_eq!(resumed.cursor.unwrap().occurrence, checkpoint.occurrence);
    assert!(
        again
            .domains
            .player
            .state
            .playback_snapshot()
            .unwrap()
            .position
            >= Duration::from_millis(checkpoint.position_ms)
    );
    control(&mut again, PlayerMessage::Pause).await;
    mixed_settle(&mut again).await;
    save_and_edit(&mut again, first.id, resumed.cursor.unwrap().play).await;
    use ferrex_core::api::types::catalog::{OrderAction, OrderReply};
    let identity = again.content_access.as_ref().unwrap().account_id;
    let connection = again.companion_api.catalog_connection(identity).unwrap();
    let permission = connection.grant().unwrap();
    let OrderReply::Recent(before) = connection
        .working_order(&permission, OrderAction::Recent)
        .await
        .unwrap()
    else {
        panic!()
    };
    let personal = before.iter().find(|q| q.active).expect("paused owner");
    let point = personal.cursor.expect("private play");
    super::group::mixed_invitation(&mut again, personal.collection.unwrap())
        .await;
    mixed_settle(&mut again).await;
    let OrderReply::Recent(after) = connection
        .working_order(&permission, OrderAction::Recent)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        after.len(),
        2,
        "group playback did not create a third personal order"
    );
    assert!(after.iter().all(|q| !q.active));
    let kept = after
        .iter()
        .find(|q| q.id == personal.id)
        .expect("personal queue kept");
    assert_eq!(kept.collection, personal.collection);
    let at = kept.cursor.unwrap();
    assert_eq!((at.play, at.occurrence), (point.play, point.occurrence));
    assert!(at.position_ms.abs_diff(point.position_ms) <= 350);
    assert!(after.iter().any(|q| q.id == first.id));
    eprintln!(
        "Joining and leaving a group released only the output lease and kept both personal queues."
    );
    drop(again);
    channel_trip(url, episode).await;
}

async fn start_album(state: &mut State) {
    let library = destinations::browse_libraries(state)
        .find(|l| l.name == "Records")
        .unwrap()
        .id;
    dispatch(
        state,
        UiShellMessage::SelectDestination(Destination::Browse(library)).into(),
    )
    .await;
    let s = surface(state);
    let album = s
        .page
        .as_ref()
        .unwrap()
        .titles
        .iter()
        .position(|r| r.title == "Examples")
        .expect("album landing");
    let detail = format!(
        "poster-details-catalog-{}-{}-{}-{album}",
        s.id,
        s.nav.visit().serial,
        library.0
    );
    click(state, &detail).await;
    click(state, "detail-action-order-play").await;
    mixed_ready(state, "Calibration", false).await;
    assert!(minimized(state));
}

async fn movie_ready(
    state: &mut State,
    id: ferrex_core::player_prelude::MediaID,
    minimum_ms: u64,
) {
    let wait = Instant::now();
    loop {
        assert!(
            wait.elapsed() < Duration::from_secs(15),
            "Movie playback did not reach the saved position"
        );
        control(state, PlayerMessage::PlaybackEventsReady).await;
        send(state, Message::Tick).await;
        mixed_settle(state).await;
        let p = &state.domains.player.state;
        if let Some(ref error) = state.ordinary_playback.error {
            panic!(
                "Ordinary viewing failed {:?} {:?} {:?}",
                error.status, error.code, error.delivery
            );
        }
        if p.current_media_id == Some(id)
            && private_queue::owns(state)
            && private_queue::can_offer_switch(state)
            && let Some(snapshot) = p.playback_snapshot()
            && snapshot.state == PlaybackState::Playing
            && snapshot.position >= Duration::from_millis(minimum_ms)
        {
            assert!(snapshot.video.is_some());
            assert!(p.identified_playback.is_some());
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A recent queue from another output can retain a movie file that has
/// since been replaced. Confirmation must not release the current song.
async fn unavailable_cut(
    state: &mut State,
    library: LibraryId,
    id: ferrex_core::player_prelude::MediaID,
    live: Uuid,
) {
    use ferrex_client_core::play_order::{self, Placement, PlayOrder};
    use ferrex_core::api::types::catalog::{
        EntryStart, OrderAction, OrderReply, PlayTarget,
    };
    use private_queue::Action as Order;
    let mut film = PlayTarget::video(library, id).unwrap();
    film.version = Some(Uuid::new_v4());
    let mut order = PlayOrder::default();
    assert!(order.insert(
        vec![play_order::entry(film, EntryStart::Beginning)],
        vec![],
        Placement::Append
    ));
    let start = order.resume().unwrap();
    assert!(order.acknowledge(start));
    assert!(order.checkpoint(start.cursor.play, 40500));
    let stale = order.state().id;
    let output = Uuid::new_v4();
    let account = state.content_access.as_ref().unwrap().account_id;
    let connection = state.companion_api.catalog_connection(account).unwrap();
    let grant = connection.grant().unwrap();
    let store = OrderAction::Store {
        change: Uuid::new_v4(),
        expected: 0,
        active: false,
        output,
        order: order.state().clone(),
    };
    assert_eq!(
        connection.working_order(&grant, store).await.unwrap(),
        OrderReply::Stored { revision: 1 }
    );
    let attempt = state.domains.player.state.playback_attempt;
    queue_event(state, Order::Recent).await;
    queue_event(state, Order::Restore(stale, 1, false)).await;
    click(state, "queue-confirm").await;
    click(state, "queue-close").await;
    mixed_ready(state, "Calibration", false).await;
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    assert_eq!(state.orders.queue_id(), Some(live));
    assert!(state.domains.ui.state.repo_accessor.get(&id).is_err());
    let discard = OrderAction::Discard {
        id: stale,
        expected: 1,
        output,
    };
    assert_eq!(
        connection.working_order(&grant, discard).await.unwrap(),
        OrderReply::Discarded
    );
    eprintln!(
        "An unavailable movie cut left the current recording and queue untouched."
    );
}

/// Resolve an ordinary series through the collection with no local rows.
/// A later song follows the complete season until a deliberate move.
async fn cold_series(state: &mut State) {
    use ferrex_core::api::types::catalog::{PlayBlockKind, QueueMedia};
    use ferrex_core::api::types::collections::CollectionId;
    use ferrex_core::player_prelude::{MediaID, SeriesID};
    use private_queue::{Action as Order, Place};
    let show = MediaID::Series(SeriesID(Uuid::from_u128(52401)));
    assert!(state.domains.ui.state.repo_accessor.get(&show).is_err());
    let scope = state.content_access.as_ref().unwrap();
    let lists = state
        .api_service
        .collection_authoring_session(scope.account_id, scope.server_id)
        .await
        .unwrap();
    let connection = state
        .companion_api
        .catalog_connection(scope.account_id)
        .unwrap();
    let grant = connection.grant().unwrap();
    let list = CollectionId(Uuid::from_u128(52420));
    let page = lists.ordered(list).await.unwrap();
    let before = recent_mix(state).await;
    let attempt = state.domains.player.state.playback_attempt;
    queue_event(
        state,
        Order::SelectCollection(
            list,
            page.revision,
            page.entries[0].id,
            Place::Append,
        ),
    )
    .await;
    let saved = recent_mix(state).await;
    assert_eq!((saved.total, saved.index), (5, 2));
    let order = connection
        .recover_order(&grant, saved.id, saved.revision)
        .await
        .unwrap()
        .order;
    let e = &order.entries;
    assert_eq!(e[3].target.kind, QueueMedia::Episode);
    assert_eq!(
        (e[3].target.reference.item.0, e[4].target.reference.item.0),
        (Uuid::from_u128(52511), Uuid::from_u128(52512))
    );
    assert!(e[3].target.version.is_some() && e[4].target.version.is_some());
    let block = order
        .blocks
        .iter()
        .find(|b| Some(b.id) == e[3].block)
        .unwrap();
    assert_eq!(block.kind, PlayBlockKind::Season);
    assert_eq!(block.following.unwrap().item.0, Uuid::from_u128(52412));
    queue_event(
        state,
        Order::AddCatalog(before.target.reference, Place::Append),
    )
    .await;
    let saved = recent_mix(state).await;
    let after = connection
        .recover_order(&grant, saved.id, saved.revision)
        .await
        .unwrap()
        .order;
    assert_eq!(after.entries.len(), 6);
    assert_eq!(after.entries[4], e[4]);
    let last = after.entries[5];
    assert_eq!(last.target.reference, before.target.reference);
    queue_event(state, Order::Move(last.occurrence, Some(e[4].occurrence)))
        .await;
    let moved = recent_mix(state).await;
    let middle = connection
        .recover_order(&grant, moved.id, moved.revision)
        .await
        .unwrap()
        .order;
    assert_eq!(middle.entries[4].occurrence, last.occurrence);
    assert_eq!(middle.entries[5].occurrence, e[4].occurrence);
    queue_event(state, Order::Clear).await;
    let final_state = recent_mix(state).await;
    assert_eq!((final_state.total, final_state.index), (3, 2));
    assert_eq!(
        final_state.cursor.unwrap().play,
        before.cursor.unwrap().play
    );
    assert_eq!(attempt, state.domains.player.state.playback_attempt);
    assert_eq!(lists.ordered(list).await.unwrap().revision, page.revision);
    eprintln!(
        "An unvisited series held its season together through append and deliberate insertion."
    );
}

async fn reported_control(
    state: &mut State,
    movie: Option<ferrex_core::player_prelude::MediaID>,
) -> ferrex_remote_core::wire::SessionId {
    use crate::remote;
    let wanted = movie
        .map(|id| *id.as_uuid())
        .unwrap_or_else(|| remote_item(state).unwrap().id);
    let started = Instant::now();
    loop {
        control(state, PlayerMessage::PlaybackEventsReady).await;
        let update = remote::update(state, remote::Message::Tick);
        drive(state, update).await;
        let (renderer, _) = remote::test_renderer_report(state, Uuid::nil());
        if let Some(active) =
            renderer.session.as_ref().filter(|s| s.item.id == wanted)
        {
            assert_eq!(active.control_only, movie.is_none());
            assert_eq!(
                state.orders.control_session(
                    state.domains.player.state.playback_attempt
                ),
                Some(active.id)
            );
            return active.id;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "No current rendering for the selected session"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

/// Insert a movie directly after the current song. Restore it on a
/// client that has never browsed the movie library and finish the album.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "driven by library_console using a generated movie and album"]
async fn catalog_movie_desktop() {
    use crate::domains::ui::playback_ui::{
        PlaybackMessage, background, ordinary,
    };
    use ferrex_core::player_prelude::{MediaID, MovieID};
    use ferrex_player_api::media_references::ReferenceHydrationRequest;
    use private_queue::Action as Order;
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).unwrap();
    let args = input.split_whitespace().collect::<Vec<_>>();
    let &[url, account, username, password] = args.as_slice() else {
        panic!("test server required")
    };
    assert!(url.starts_with("http://127.0.0.1:"));
    // An ordinary viewing is bound to the device that authenticated.
    // Each cold start must use the real client identity and sign-in.
    let sign_in = || async {
        let state = State::new(url.to_owned());
        let login = state
            .domains
            .auth
            .state
            .auth_service
            .authenticate_device(
                username.to_owned(),
                password.to_owned(),
                false,
            )
            .await
            .expect("fixture device sign-in");
        assert_eq!(login.user.id, Uuid::parse_str(account).unwrap());
        enter(state, login.user.id).await
    };
    let mut state = sign_in().await;
    let id = MediaID::Movie(MovieID(Uuid::from_u128(52381)));
    let request = ReferenceHydrationRequest {
        request_id: Uuid::new_v4(),
        authority: state.content_access.clone().unwrap(),
        media_ids: vec![id],
    };
    let response = state
        .api_service
        .hydrate_media_references(request.clone())
        .await
        .unwrap();
    request.validate_response(&response).unwrap();
    let row = response
        .items
        .into_iter()
        .find(|i| i.media_id == id)
        .unwrap();
    let library = row.library_id.unwrap();
    start_album(&mut state).await;
    let account_id = state.content_access.as_ref().unwrap().account_id;
    crate::remote::test_renderer_link(&mut state, account_id);
    let album_session = reported_control(&mut state, None).await;
    let first = recent_mix(&state).await;
    assert_ne!(album_session.0, first.id);
    assert_eq!((first.total, first.index), (2, 0));
    assert!(first.target.version.is_some());
    unavailable_cut(&mut state, library, id, first.id).await;
    // The first play comes from a loaded movie library. The recovery
    // below starts before the ordinary libraries arrive.
    load_ordinary(&mut state).await;
    state
        .domains
        .library
        .state
        .repo_accessor
        .upsert(row.media.unwrap(), &library)
        .unwrap();
    state.domains.media.state.user_watch_state =
        Some(state.api_service.get_watch_state().await.unwrap());
    queue_event(&mut state, Order::AddVideo(id, private_queue::Place::Next))
        .await;
    click(&mut state, "queue-use-position").await;
    assert_eq!(recent_mix(&state).await.total, 3);
    click(&mut state, "queue-close").await;
    queue_event(&mut state, Order::Step(true)).await;
    movie_ready(&mut state, id, 40750).await;
    assert_eq!(reported_control(&mut state, Some(id)).await, album_session);
    let middle = recent_mix(&state).await;
    assert_eq!((middle.id, middle.total, middle.index), (first.id, 3, 1));
    assert!(middle.target.version.is_some());
    if !background::active(&state) {
        let task = background::back(&mut state, false)
            .expect("can minimize the movie");
        drive(&mut state, task).await;
    }
    let attempt = state.domains.player.state.playback_attempt;
    // An occupied renderer is a property of this output. Starting a
    // different play still requires consent even for the same file.
    assert!(playback::can_select(&state));
    assert!(playback::source_ready(&state, false));
    dispatch(
        &mut state,
        PlaybackMessage::PlayMediaWithIdFromStart(id).into(),
    )
    .await;
    click(&mut state, "queue-cancel").await;
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    assert_eq!(state.orders.queue_id(), Some(first.id));
    assert_eq!(
        recent_mix(&state).await.cursor.unwrap().play,
        middle.cursor.unwrap().play
    );
    for action in [
        background::Action::TogglePicture,
        background::Action::TogglePicture,
        background::Action::Restore,
    ] {
        assert!(background::active(&state));
        dispatch(
            &mut state,
            PlaybackMessage::Background(attempt, action).into(),
        )
        .await;
        assert_eq!(state.domains.player.state.playback_attempt, attempt);
        assert!(private_queue::owns(&state));
    }
    assert!(!background::active(&state));
    control(&mut state, PlayerMessage::Pause).await;
    mixed_settle(&mut state).await;
    control(&mut state, PlayerMessage::Stop).await;
    for _ in 0..12 {
        let task = ordinary::synchronize(&mut state);
        drive(&mut state, task).await;
        if !recent_mix(&state).await.active {
            break;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    let saved = recent_mix(&state).await;
    assert!(!saved.active);
    let checkpoint = saved.cursor.unwrap();
    assert!(checkpoint.position_ms >= 40000);
    let mut again = sign_in().await;
    assert!(again.domains.ui.state.repo_accessor.get(&id).is_err());
    queue_event(&mut again, Order::Recent).await;
    queue_event(&mut again, Order::Restore(saved.id, saved.revision, false))
        .await;
    movie_ready(&mut again, id, checkpoint.position_ms).await;
    crate::remote::test_renderer_link(&mut again, account_id);
    let resumed_session = reported_control(&mut again, Some(id)).await;
    assert_ne!(resumed_session, album_session);
    let resumed = recent_mix(&again).await;
    assert_eq!(resumed.cursor.unwrap().occurrence, checkpoint.occurrence);
    assert_eq!(resumed.target, middle.target);
    queue_event(&mut again, Order::Step(true)).await;
    mixed_ready(&mut again, "Quiet", false).await;
    assert_eq!(reported_control(&mut again, None).await, resumed_session);
    let task = ordinary::synchronize(&mut again);
    drive(&mut again, task).await;
    control(&mut again, PlayerMessage::Pause).await;
    mixed_settle(&mut again).await;
    let tail = recent_mix(&again).await;
    assert_eq!((tail.id, tail.total, tail.index), (first.id, 3, 2));
    eprintln!(
        "Resumed the movie on a cold client and continued the original album."
    );
    cold_series(&mut again).await;
}

/// Start an episode from the library, away from the series page. Cross a
/// real EOF and wait at the season boundary. The next season has a gap.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "driven by library_console using generated episode files"]
async fn catalog_episode_desktop() {
    use ferrex_core::api::types::catalog::EpisodeBoundary;
    use private_queue::Action as Order;
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).unwrap();
    let args = input.split_whitespace().collect::<Vec<_>>();
    let &[url, account, token] = args.as_slice() else {
        panic!("test server required")
    };
    assert!(url.starts_with("http://127.0.0.1:"));
    let mut state = client(url, account, token).await;
    state.domains.settings.playback.auto_play_next = true;
    let library = destinations::browse_libraries(&state)
        .find(|l| l.name == "Animation")
        .unwrap()
        .id;
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(library)).into(),
    )
    .await;
    click(&mut state, "browse-catalog-section").await;
    click(&mut state, "Episodes").await;
    let s = surface(&state);
    let at = s
        .page
        .as_ref()
        .unwrap()
        .titles
        .iter()
        .position(|r| r.title == "Inlet")
        .expect("second episode");
    let button = if s.mode == ViewMode::Wide {
        format!("catalog-details-{at}")
    } else {
        format!(
            "poster-details-catalog-{}-{}-{}-{at}",
            s.id,
            s.nav.visit().serial,
            library.0
        )
    };
    click(&mut state, &button).await;
    let detail = surface(&state).detail.as_ref().unwrap();
    let anchor = detail
        .overview
        .as_ref()
        .unwrap()
        .episode_order
        .as_ref()
        .expect("unique series placement");
    assert_eq!(detail.summary.title, "Inlet");
    let parent = anchor.parent;
    click(&mut state, "detail-action-play").await;
    mixed_ready(&mut state, "Inlet", true).await;
    assert!(private_queue::owns(&state));
    let first = recent_mix(&state).await;
    assert_eq!((first.index, first.total), (0, 2));
    let account = state.content_access.as_ref().unwrap().account_id;
    let connection = state.companion_api.catalog_connection(account).unwrap();
    let grant = connection.grant().unwrap();
    let original = connection
        .recover_order(&grant, first.id, first.revision)
        .await
        .unwrap();
    assert_eq!(original.order.blocks.len(), 1);
    let block = original.order.blocks[0];
    assert_eq!(block.parent.item, parent);
    assert!(block.following.is_some() && block.stop.is_none());
    // No Next command. The active end event owns the only handoff.
    mixed_ready(&mut state, "Promenade", true).await;
    let second = recent_mix(&state).await;
    assert_eq!((second.id, second.index, second.total), (first.id, 1, 2));
    let started = Instant::now();
    loop {
        assert!(
            started.elapsed() < Duration::from_secs(14),
            "waiting for the finale"
        );
        control(&mut state, PlayerMessage::PlaybackEventsReady).await;
        send(&mut state, Message::Tick).await;
        mixed_settle(&mut state).await;
        if state.domains.player.state.idle() {
            // A completed finale leaves Recent. The live season offer is
            // local and remains usable while the queue is out of the list.
            use ferrex_core::api::types::catalog::{OrderAction, OrderReply};
            let OrderReply::Recent(rows) = connection
                .working_order(&grant, OrderAction::Recent)
                .await
                .unwrap()
            else {
                panic!("expected recent queues")
            };
            if rows.is_empty() {
                break;
            }
            assert_eq!(rows[0].id, first.id);
        }
        tokio::time::sleep(Duration::from_millis(45)).await;
    }
    let mut shot = order_gallery(&mut state).await;
    queue_event(&mut state, Order::Open).await;
    shot(&mut state, "queue-season.jpg");
    click(&mut state, "queue-season").await;
    mixed_settle(&mut state).await;
    let extended = recent_mix(&state).await;
    assert_eq!(
        (extended.id, extended.index, extended.total),
        (first.id, 1, 3)
    );
    assert!(!extended.active && state.domains.player.state.idle());
    let end = extended
        .cursor
        .expect("last episode retained after extending");
    assert!(end.finished);
    assert_eq!(end.play, second.cursor.unwrap().play);
    let next = connection
        .recover_order(&grant, extended.id, extended.revision)
        .await
        .unwrap();
    let last = next.order.entries.last().unwrap();
    assert_eq!(next.titles[&last.occurrence], "Marina");
    let section = next
        .order
        .blocks
        .iter()
        .find(|b| Some(b.id) == last.block)
        .unwrap();
    assert_eq!(section.stop, Some(EpisodeBoundary::NumberingGap));
    assert!(section.following.is_none());
    eprintln!(
        "Direct episode start, automatic advance, explicit next season and a numbering gap passed."
    );
}

/// A separate remembered client has a real channel device ID. Programming,
/// one-time insertion and exit must leave both personal orders untouched.
async fn channel_trip(
    endpoint: &str,
    episode: ferrex_core::api::types::catalog::ItemRef,
) {
    use ferrex_core::api::types::channels::programme::{
        ProgrammeAction, ProgrammeMember, ProgrammeReply,
    };
    let mut s = super::profiles::remembered(endpoint, false).await;
    s.windows.set(
        crate::domains::ui::windows::WindowKind::Main,
        iced::window::Id::unique(),
    );
    let scope = s.content_access.as_ref().unwrap();
    let session = s
        .api_service
        .collection_authoring_session(scope.account_id, scope.server_id)
        .await
        .unwrap();
    let connection = s
        .companion_api
        .catalog_connection(scope.account_id)
        .unwrap();
    let grant = connection.grant().unwrap();
    let list = session
        .ordered_directory()
        .await
        .unwrap()
        .into_iter()
        .find(|it| it.title == "By the sea")
        .unwrap();
    let id = list.collection_id;
    let saved = session.ordered(id).await.unwrap();
    let mut shot = order_gallery(&mut s).await;
    let wide = iced::Size::new(1280., 820.);
    s.window_size = wide;
    dispatch(&mut s, private_queue::playlists()).await;
    click(&mut s, "Editable").await;
    click(&mut s, &format!("ordered-destination-{id}")).await;
    click(&mut s, "ordered-tools").await;
    click(&mut s, "ordered-program-channel").await;
    click(&mut s, "programme-independent").await;
    click(&mut s, "programme-preview").await;
    let display = s.orders.cover_cards(&s).expect("channel preview").2;
    assert_eq!(display.len(), 3);
    assert!(
        display[0].music.as_ref().is_some_and(
            |m| m.cover_revision.is_some() && m.duration_ms.is_some()
        )
    );
    shot(&mut s, "channel-preview.jpg");
    s.window_size = iced::Size::new(568., 708.);
    shot(&mut s, "channel-preview-small.jpg");
    s.window_size = wide;
    click(&mut s, "programme-save").await;
    let channel = private_queue::guide_rows(&s)
        .iter()
        .find(|r| r.title == "By the sea")
        .unwrap()
        .id;
    assert!(private_queue::guide_card(&s, channel).unwrap().independent);
    let read = || async {
        let reply = connection
            .channel_programme(&grant, ProgrammeAction::Read { channel })
            .await
            .unwrap();
        let ProgrammeReply::Programme(p) = reply else {
            panic!("channel")
        };
        p
    };
    assert_eq!(read().await.session.lineup.entries.len(), 3);
    click(&mut s, "programme-start").await;
    mixed_ready(&mut s, "Calibration", false).await;
    assert!(s.orders.independent());
    assert!(s.catalog.pending.as_ref().unwrap().independent);
    let attempt = s.domains.player.state.playback_attempt;
    queue_event(
        &mut s,
        private_queue::Action::AddCatalog(episode, private_queue::Place::Next),
    )
    .await;
    let original = read().await;
    assert_eq!(original.session.lineup.entries.len(), 3);
    shot(&mut s, "channel-insertion.jpg");
    click(&mut s, "channel-play-once").await;
    assert_eq!(s.domains.player.state.playback_attempt, attempt);
    let inserted = read().await;
    let rows = &inserted.session.lineup.entries;
    assert_eq!(rows.len(), 4);
    let display = s.orders.cover_cards(&s).expect("channel insertion").2;
    assert_eq!(display.len(), 4);
    assert_eq!(display[1].id, rows[1].occurrence_id);
    assert_eq!(private_queue::guide_card(&s, channel).unwrap().count, 4);
    assert_eq!(rows[1].source_media_id, ProgrammeMember::Once);
    assert_eq!(rows[1].media_id.reference, episode);
    let later = &original.session.lineup.entries[1];
    queue_event(&mut s, private_queue::Action::Step(true)).await;
    mixed_ready(&mut s, "Tide", true).await;
    assert!(s.catalog.pending.as_ref().unwrap().independent);
    queue_event(&mut s, private_queue::Action::Step(true)).await;
    mixed_ready(&mut s, "Quiet", false).await;
    let after = read().await;
    assert_eq!(after.session.lineup.entries.len(), 3);
    let card = private_queue::guide_card(&s, channel).unwrap();
    assert!(private_queue::guide_playing(&s, channel));
    assert_eq!(s.orders.cover_cards(&s).unwrap().2.len(), 3);
    assert_eq!((card.position, card.count), (1, 3));
    let scheduled = &after.session.lineup.entries[1];
    assert_eq!(scheduled.source_media_id, later.source_media_id);
    assert_eq!(scheduled.media_id, later.media_id);
    assert_ne!(scheduled.occurrence_id, later.occurrence_id);
    assert_eq!(
        after.session.ticket.as_ref().unwrap().occurrence_id,
        scheduled.occurrence_id
    );
    if minimized(&s) {
        click(&mut s, "music-expand").await;
    }
    if !s.catalog.output().unwrap().sequence.expanded {
        click(&mut s, "music-queue").await;
    }
    shot(&mut s, "channel-lineup.jpg");
    click(&mut s, "music-channel-lineup").await;
    shot(&mut s, "channel-playing.jpg");
    click(&mut s, "programme-leave").await;
    mixed_settle(&mut s).await;
    let released = read().await;
    assert!(
        released.session.ticket.is_none()
            && released.mode.active_channel_id.is_none()
    );
    assert_eq!(released.session.cursor, 1);

    // Reopen from the guide. Keep the paused song through Add, use a
    // group-only insertion, and leave on the scheduled episode.
    dispatch(
        &mut s,
        crate::domains::ui::channels::ChannelsMessage::Open.into(),
    )
    .await;
    shot(&mut s, "channel-guide.jpg");
    click(&mut s, &format!("personal-channel:{channel}")).await;
    shot(&mut s, "channel-return.jpg");
    click(&mut s, "programme-start").await;
    mixed_ready(&mut s, "Quiet", false).await;
    control(&mut s, PlayerMessage::Pause).await;
    let waiting = Instant::now();
    loop {
        assert!(
            waiting.elapsed() < Duration::from_secs(8),
            "channel never paused"
        );
        control(&mut s, PlayerMessage::PlaybackEventsReady).await;
        mixed_settle(&mut s).await;
        if matches!(
            read().await.session.status,
            ferrex_core::api::types::channels::ChannelSessionStatus::Paused
        ) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    queue_event(&mut s, private_queue::Action::Open).await;
    super::group::channel_invitation(&mut s, id.0, channel, |state, file| {
        state.window_size = iced::Size::new(620., 720.);
        shot(state, file);
        state.window_size = wide;
    })
    .await;
    drop(shot);
    let waiting = Instant::now();
    let released = loop {
        let snapshot = read().await;
        if snapshot.mode.active_channel_id.is_none()
            && snapshot.session.ticket.is_none()
        {
            break snapshot;
        }
        assert!(
            waiting.elapsed() < Duration::from_secs(8),
            "room retained the channel"
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    };
    assert_eq!(released.session.cursor, 2);
    assert_eq!(released.session.lineup.entries.len(), 3);
    assert_eq!(
        released.session.lineup.entries[2].media_id,
        original.session.lineup.entries[2].media_id
    );
    use ferrex_core::api::types::catalog::{OrderAction, OrderReply};
    let OrderReply::Recent(after) = connection
        .working_order(&grant, OrderAction::Recent)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(after.len(), 2);
    assert!(after.iter().all(|q| !q.active));
    let current = session.ordered(id).await.unwrap();
    assert_eq!(current.revision, saved.revision);
    assert_eq!(
        current.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
        saved.entries.iter().map(|e| e.id).collect::<Vec<_>>()
    );
    eprintln!(
        "Created and left an Independent channel. Its one-time episode returned to the next song without editing the saved collection."
    );
}
