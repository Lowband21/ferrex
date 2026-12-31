//! Opt-in actual-root chrome proof with a real, disposable video session.
//! The media and native output belong to the isolated test display; no account
//! playback source, viewing admission or progress submission is created.
use super::*;
use ferrex_player_playback::{
    contract::{
        BackendRequest, PlaybackSource, PlaybackState, SessionGeneration,
    },
    video::open_playback_session,
};
use std::time::{Duration, Instant};

/// Drain pointer messages through the actual player reducer as well as the
/// existing Frame's shell/remote routes. No real player subscription is run.
async fn player_event(frame: &mut Frame, event: Event, cursor: mouse::Cursor) {
    let (_, messages) = frame.raw_event(&event, cursor);
    for message in messages {
        let task = match message {
            DomainMessage::Player(message) => {
                crate::domains::player::update::update_player(
                    &mut frame.state,
                    message,
                )
                .task
            }
            message => frame.output(message),
        };
        frame.drain(task).await;
    }
}

fn activity_bounds(frame: &mut Frame) -> Vec<Rectangle> {
    let glyph = lucide_icons::Icon::Cast.unicode().to_string();
    frame
        .text_bounds()
        .0
        .into_iter()
        .filter_map(|(text, bounds)| (text == glyph).then_some(bounds))
        .collect()
}

async fn synthetic_session() -> ferrex_player_playback::session::PlaybackSession
{
    let media = std::env::var("FERREX_TRANSFER_SMOKE_MEDIA")
        .expect("explicit disposable silent-video fixture path");
    let source = PlaybackSource::new(url::Url::from_file_path(media).unwrap());
    let mut session = open_playback_session(
        &source,
        Duration::ZERO,
        SessionGeneration::INITIAL,
        BackendRequest::NativeWindowProbe,
    )
    .expect("real isolated libmpv session");
    session.set_muted(true);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        session.synchronize_snapshot();
        if session.has_video()
            && session.snapshot().state == PlaybackState::Playing
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "real synthetic video must become active before testing chrome: {:?}",
            session.snapshot()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Keep the synthetic item stable while the native widget tree is measured.
    session.set_paused(true);
    session
}

#[tokio::test]
#[ignore = "requires isolated XDG/display, qualified native renderer, linked libmpv and FERREX_TRANSFER_SMOKE_MEDIA containing disposable silent video"]
async fn desktop_player_activity_follows_actual_control_visibility_and_returns_from_controller()
 {
    let session = synthetic_session().await;
    let mut state =
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await;
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    state.domains.ui.state.view = crate::domains::ui::types::ViewState::Player;
    state.domains.player.state.playback_attempt = 1;
    state.domains.player.state.playback_generation = SessionGeneration::INITIAL;
    state.domains.player.state.video_opt = Some(session);
    state.domains.player.state.controls = true;
    iced_wgpu::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(lucide_icons::lucide_font_bytes().into());
    let output = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(std::path::PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output).unwrap();
    }
    let mut frame = Frame::new(Box::new(state)).await;
    frame.size = Size::new(1440.0, 900.0);
    frame.state.window_size = frame.size;
    let attempt = frame.state.domains.player.state.playback_attempt;
    let generation = frame.state.domains.player.state.playback_generation;
    let bounds = activity_bounds(&mut frame);
    assert_eq!(bounds.len(), 1, "one real bottom-row activity icon");
    let bounds = bounds[0];
    assert!(
        bounds.y > frame.size.height / 2.0
            && bounds.y + bounds.height <= frame.size.height,
        "activity belongs inside visible bottom controls: {bounds:?}"
    );
    if let Some(output) = &output {
        frame.capture_native_root(
            &output.join("desktop-player-activity-visible.png"),
        );
    }
    for event in iced_test::simulator::click() {
        player_event(
            &mut frame,
            event,
            mouse::Cursor::Available(bounds.center()),
        )
        .await;
    }
    assert!(crate::remote::controller::is_open(&frame.state));
    frame.layout_tick().await;
    frame.assert_native_action_visible(&Id::from("remote-close"));
    if let Some(output) = &output {
        frame.capture_native_root(
            &output.join("desktop-player-activity-controller.png"),
        );
    }
    for event in iced_test::simulator::tap_key(Key::Named(Named::Escape), None)
    {
        frame.raw_input(event, mouse::Cursor::Unavailable).await;
    }
    assert!(!crate::remote::controller::is_open(&frame.state));
    assert!(matches!(
        frame.state.domains.ui.state.view,
        crate::domains::ui::types::ViewState::Player
    ));
    assert_eq!(frame.state.domains.player.state.playback_attempt, attempt);
    assert_eq!(
        frame.state.domains.player.state.playback_generation,
        generation
    );
    assert_eq!(activity_bounds(&mut frame).len(), 1);

    frame.state.domains.player.state.controls_time =
        Instant::now() - Duration::from_secs(4);
    frame.state.domains.player.state.update_controls(false);
    assert!(
        !frame.state.domains.player.state.controls,
        "real has_video allows inactivity hiding"
    );
    assert!(
        activity_bounds(&mut frame).is_empty(),
        "hidden HUD removes its activity hit target"
    );
    assert!(
        !frame
            .text_bounds()
            .0
            .iter()
            .any(|(text, _)| text == "Devices" || text == "Now Playing"),
        "the root must not replace the hidden icon with a floating entry"
    );
    if let Some(output) = &output {
        frame.capture_native_root(
            &output.join("desktop-player-activity-hidden.png"),
        );
    }
    let center =
        iced::Point::new(frame.size.width / 2.0, frame.size.height / 2.0);
    player_event(
        &mut frame,
        Event::Mouse(mouse::Event::CursorMoved { position: center }),
        mouse::Cursor::Available(center),
    )
    .await;
    assert!(
        frame.state.domains.player.state.controls,
        "real pointer input reveals controls"
    );
    assert_eq!(activity_bounds(&mut frame).len(), 1);
    // Closing this isolated native handle does not enter account playback or
    // route Stop/Exit through a user's session.
    ferrex_player_playback::video::close_video(
        &mut frame.state.domains.player.state,
    );
}

fn root_window_text(frame: &mut Frame, window: iced::window::Id) -> TextBounds {
    let mut content = crate::view::view(&frame.state, window);
    let mut tree = Tree::new(&content);
    let node = content.as_widget_mut().layout(
        &mut tree,
        &frame.renderer,
        &layout::Limits::new(Size::ZERO, frame.size),
    );
    let mut measured = TextBounds::default();
    content.as_widget_mut().operate(
        &mut tree,
        Layout::new(&node),
        &frame.renderer,
        &mut measured,
    );
    measured
}

fn assert_no_channel_summary(texts: &TextBounds) {
    assert!(
        !texts
            .0
            .iter()
            .any(|(text, _)| text.starts_with("Channel · Item ")
                || text.starts_with("Up next · ")),
        "healthy playback must not grow a persistent channel summary: {:?}",
        texts.0
    );
}

#[tokio::test]
#[ignore = "requires isolated XDG/display, qualified native renderer, linked libmpv and FERREX_TRANSFER_SMOKE_MEDIA containing disposable silent video"]
async fn channel_lineup_is_requested_from_hiding_controls_on_desktop_and_tenfoot_roots()
 {
    use crate::domains::ui::channels::desktop_rework_tests as channel_fixture;
    use crate::domains::ui::windows::WindowKind;
    use crate::state::InterfaceMode;
    let output = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(std::path::PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output).unwrap();
    }
    iced_wgpu::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(lucide_icons::lucide_font_bytes().into());
    for mode in [InterfaceMode::Desktop, InterfaceMode::TenFoot] {
        let mut state =
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await;
        state.interface_mode = mode;
        state.domains.ui.state.view =
            crate::domains::ui::types::ViewState::Player;
        let ticket = channel_fixture::ticket(uuid::Uuid::new_v4(), 2);
        let mut channel = channel_fixture::session(ticket.clone(), 5);
        let mut future = channel.lineup.entries[0].clone();
        future.occurrence_id = uuid::Uuid::new_v4();
        future.title = "Future fixture programme".into();
        channel.lineup.entries.push(future);
        state.domains.ui.state.channels.mode.sessions = vec![channel];
        state.domains.player.state.playback_context =
            ferrex_player_playback::channel_mode::PlaybackContext::Channel(
                ticket.clone().into(),
            );
        state.domains.player.state.current_media_id = Some(ticket.media_id);
        state.domains.player.state.playback_attempt = 1;
        state.domains.player.state.playback_generation =
            SessionGeneration::INITIAL;
        state.domains.player.state.video_opt = Some(synthetic_session().await);
        state.domains.player.state.controls = true;
        let mut frame = Frame::new(Box::new(state)).await;
        frame.size = Size::new(1920.0, 1080.0);
        frame.state.window_size = frame.size;
        crate::domains::player::queue::refresh(&mut frame.state);
        let attempt = frame.state.domains.player.state.playback_attempt;
        let glyph = lucide_icons::Icon::ListVideo.unicode().to_string();
        let label = if mode.is_tenfoot() {
            "tenfoot"
        } else {
            "desktop"
        };
        let texts = frame.text_bounds();
        assert_no_channel_summary(&texts);
        let icons = texts
            .0
            .iter()
            .filter(|(text, _)| text == &glyph)
            .collect::<Vec<_>>();
        assert_eq!(
            icons.len(),
            1,
            "one requested-lineup control in the actual HUD"
        );
        let bounds = icons[0].1;
        assert!(
            bounds.y > frame.size.height / 2.0
                && bounds.y + bounds.height <= frame.size.height,
            "lineup control belongs to the visible bottom HUD: {bounds:?}"
        );
        if let Some(output) = &output {
            frame.capture_native_root(
                &output.join(format!("{label}-channel-controls.png")),
            );
        }
        for event in iced_test::simulator::click() {
            player_event(
                &mut frame,
                event,
                mouse::Cursor::Available(bounds.center()),
            )
            .await;
        }
        assert!(frame.state.domains.player.state.queue_open);
        assert!(
            frame
                .text_bounds()
                .0
                .iter()
                .any(|(text, _)| text.contains("Future fixture programme")),
            "the requested lineup reveals channel details"
        );
        if let Some(output) = &output {
            frame.capture_native_root(
                &output.join(format!("{label}-channel-lineup.png")),
            );
        }
        if mode.is_tenfoot() {
            frame.controller(SpatialAction::Back).await;
            assert!(!frame.state.domains.player.state.queue_open);
            // Back restores the semantic opener. The next controller OK must
            // reopen this lineup instead of starting or leaving playback.
            frame.controller(SpatialAction::Activate).await;
            assert!(frame.state.domains.player.state.queue_open);
            frame.controller(SpatialAction::Back).await;
        } else {
            for event in
                iced_test::simulator::tap_key(Key::Named(Named::Escape), None)
            {
                player_event(&mut frame, event, mouse::Cursor::Unavailable)
                    .await;
            }
        }
        assert!(!frame.state.domains.player.state.queue_open);
        assert_eq!(frame.state.domains.player.state.playback_attempt, attempt);
        assert_eq!(
            frame.state.domains.player.state.playback_generation,
            SessionGeneration::INITIAL
        );
        assert!(matches!(
            frame.state.domains.ui.state.view,
            crate::domains::ui::types::ViewState::Player
        ));
        frame.state.domains.player.state.controls_time =
            Instant::now() - Duration::from_secs(4);
        frame.state.domains.player.state.update_controls(false);
        assert!(!frame.state.domains.player.state.controls);
        let hidden = frame.text_bounds();
        assert_no_channel_summary(&hidden);
        assert!(!hidden.0.iter().any(|(text, _)| text == &glyph
            || text.contains("Future fixture programme")));
        if let Some(output) = &output {
            frame.capture_native_root(
                &output.join(format!("{label}-channel-hidden.png")),
            );
        }
        // Exercise the other real root as well: dedicated native-player
        // windows use a separate root branch and must also stay clear.
        let overlay = iced::window::Id::unique();
        frame.state.windows.set(WindowKind::PlayerOverlay, overlay);
        let hidden = root_window_text(&mut frame, overlay);
        assert_no_channel_summary(&hidden);
        assert!(!hidden.0.iter().any(|(text, _)| text == &glyph));
        frame.state.domains.player.state.controls = true;
        let visible = root_window_text(&mut frame, overlay);
        assert_no_channel_summary(&visible);
        assert_eq!(
            visible.0.iter().filter(|(text, _)| text == &glyph).count(),
            1
        );
        ferrex_player_playback::video::close_video(
            &mut frame.state.domains.player.state,
        );
    }
}

#[tokio::test]
#[ignore = "requires linked libmpv and isolated silent video via FERREX_TRANSFER_SMOKE_MEDIA"]
async fn desktop_background_navigation_keeps_the_decoder_and_rejects_stale_controls()
 {
    use crate::domains::player::messages::PlayerMessage;
    use crate::domains::ui::{
        playback_ui::{
            PlaybackMessage,
            background::{self, Action},
            origin, update_playback_ui,
        },
        types::ViewState,
    };
    crate::infra::theme::typeface::bring();
    {
        let mut fonts = iced::advanced::graphics::text::font_system()
            .write()
            .unwrap();
        fonts.load_font(lucide_icons::lucide_font_bytes().into());
        fonts.load_font(iced_aw::ICED_AW_FONT_BYTES.into());
    }
    let (mut state, server) = crate::domains::ui::home_rows::runtime::layout::tests::fixture_transport(
        |home| {
            home.rows.truncate(1);
            let row = &mut home.rows[0];
            row.title = "Recently added movies".into();
            row.items.truncate(2);
            row.items[0].title = "The North Wind".into();
            row.items[1].title = "The Lighthouse Keeper".into();
        },
        vec![],
    ).await;
    server.join().unwrap();
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    state.domains.player.state.current_source = Some(
        PlaybackSource::new(
            url::Url::from_file_path(
                std::env::var("FERREX_TRANSFER_SMOKE_MEDIA").unwrap(),
            )
            .unwrap(),
        )
        .with_title("The North Wind"),
    );
    state.domains.player.state.last_valid_duration = 30.;
    state.domains.player.state.last_valid_position = 8.;
    origin::capture(&mut state);
    state.domains.ui.state.view = ViewState::Player;
    state.domains.player.state.playback_attempt = 4;
    state.domains.player.state.playback_generation = SessionGeneration::INITIAL;
    state.domains.player.state.video_opt = Some(synthetic_session().await);
    let back = DomainMessage::Player(PlayerMessage::NavigateBack);
    assert!(!crate::playback_runtime::defer_input(&mut state, &back));
    drop(crate::update::update(&mut state, back));
    assert!(background::active(&state));
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    assert!(state.domains.player.state.has_internal_session());
    assert_eq!(state.domains.player.state.playback_attempt, 4);
    let apply = |state: &mut State, attempt, action| {
        drop(update_playback_ui(
            state,
            PlaybackMessage::Background(attempt, action),
        ));
    };
    apply(&mut state, 4, Action::TogglePicture);
    apply(&mut state, 4, Action::Move);
    apply(&mut state, 3, Action::Exit);
    apply(&mut state, 3, Action::Restore);
    assert!(background::active(&state));
    if let Some(output) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") {
        let mut frame = Frame::new(state).await;
        let output = std::path::PathBuf::from(output);
        std::fs::create_dir_all(&output).unwrap();
        for (width, height) in [(1440., 900.), (720., 480.)] {
            frame.size = Size::new(width, height);
            frame.state.window_size = frame.size;
            crate::domains::settings::update::refresh_scaled_runtime(
                &mut frame.state,
            );
            frame.capture_native_root(
                &output.join(format!("desktop-video-bar-{width}.png")),
            );
        }
        state = frame.state;
    }
    apply(&mut state, 4, Action::Restore);
    assert!(!background::active(&state));
    assert!(matches!(state.domains.ui.state.view, ViewState::Player));
    assert_eq!(state.domains.player.state.playback_attempt, 4);
    assert_eq!(
        state.domains.player.state.playback_generation,
        SessionGeneration::INITIAL
    );
    assert!(state.domains.player.state.has_internal_session());
    drop(crate::update::update(
        &mut state,
        DomainMessage::Player(PlayerMessage::NavigateBack),
    ));
    assert!(background::active(&state));
    apply(&mut state, 4, Action::Exit);
    assert!(!background::active(&state));
    assert!(!state.domains.player.state.has_internal_session());
}
