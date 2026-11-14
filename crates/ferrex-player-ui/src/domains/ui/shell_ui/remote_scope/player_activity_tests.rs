//! Opt-in actual-root chrome proof with a real, disposable video session.
//! The media and native output belong to the isolated test display; no account
//! playback source, viewing admission or progress submission is created.
use super::*;
use ferrex_player_playback::{
    contract::{
        BackendRequest, PlaybackSource, PlaybackState, PlaybackTarget,
        SessionGeneration,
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
    let glyph = lucide_icons::Icon::Radio.unicode().to_string();
    frame
        .text_bounds()
        .0
        .into_iter()
        .filter_map(|(text, bounds)| (text == glyph).then_some(bounds))
        .collect()
}

#[tokio::test]
#[ignore = "requires isolated XDG/display, qualified native renderer, linked libmpv and FERREX_TRANSFER_SMOKE_MEDIA containing disposable silent video"]
async fn desktop_player_activity_follows_actual_control_visibility_and_returns_from_controller()
 {
    let media = std::env::var("FERREX_TRANSFER_SMOKE_MEDIA")
        .expect("explicit disposable silent-video fixture path");
    let source = PlaybackSource::new(url::Url::from_file_path(media).unwrap());
    let mut session = open_playback_session(
        &source,
        Duration::ZERO,
        SessionGeneration::INITIAL,
        BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW),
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
            .any(|(text, _)| text == "Now Playing"),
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
