//! Run in a headless WGPU slot. Build and measure the actual player
//! overlays, including the video widget, without a desktop window.
use super::*;
mod details;
use crate::domains::ui::{
    theme::MediaServerTheme, views::tenfoot::player_overlay,
};
use ferrex_player_playback::{
    contract::BackendRequest, video::open_playback_session,
};
use iced::advanced::{renderer::Headless, widget::Operation};
use iced_test::{
    Selector,
    core::{clipboard, mouse},
    runtime::{UserInterface, user_interface},
};

fn screen(
    state: &State,
    renderer: &mut iced::Renderer,
    name: &str,
    couch: bool,
    scale: f32,
    labels: &[&'static str],
) {
    let size = state.window_size;
    let view = if couch {
        player_overlay::view_player(state, None)
    } else {
        state.domains.player.state.view_with_scale(None, scale)
    };
    let mut ui = UserInterface::build(
        view,
        size,
        user_interface::Cache::default(),
        renderer,
    );
    if labels.is_empty() {
        for label in ["Pause", "Return to video", "Next scene", "Story"] {
            let mut find = Selector::find(label);
            ui.operate(
                renderer,
                &mut iced::advanced::widget::operation::black_box(&mut find),
            );
            assert!(
                !matches!(
                    find.finish(),
                    iced::advanced::widget::operation::Outcome::Some(Some(_))
                ),
                "{name} left {label} mounted over the picture"
            );
        }
        return;
    }
    let mut frame = Vec::new();
    let mut cursor = mouse::Cursor::Unavailable;
    for pass in 0..3 {
        if pass == 1 && name.starts_with("cue-menu-") {
            // Scroll the real settings panel to the viewer's choices.
            let position =
                iced::Point::new(size.width - 145. * scale, size.height / 2.);
            ui.update(
                &[iced::Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Pixels {
                        x: 0.,
                        y: -240. * scale,
                    },
                })],
                mouse::Cursor::Available(position),
                renderer,
                &mut clipboard::Null,
                &mut vec![],
            );
        }
        if pass == 1
            && matches!(
                name,
                "no-track-hover" | "exchange-hover" | "exchange-hover-couch"
            )
        {
            let label = if name.starts_with("exchange-hover") {
                "Replay · CC"
            } else {
                "Show me why"
            };
            let mut find = Selector::find(label);
            ui.operate(
                renderer,
                &mut iced::advanced::widget::operation::black_box(&mut find),
            );
            let iced::advanced::widget::operation::Outcome::Some(Some(row)) =
                find.finish()
            else {
                panic!("missing disabled story action");
            };
            let position = row.bounds().center();
            cursor = mouse::Cursor::Available(position);
            ui.update(
                &[iced::Event::Mouse(mouse::Event::CursorMoved { position })],
                cursor,
                renderer,
                &mut clipboard::Null,
                &mut vec![],
            );
        }
        ui.update(
            &[iced::Event::Window(iced::window::Event::RedrawRequested(
                Instant::now(),
            ))],
            cursor,
            renderer,
            &mut clipboard::Null,
            &mut vec![],
        );
        ui.draw(
            renderer,
            &MediaServerTheme::theme(),
            &iced::advanced::renderer::Style {
                text_color: iced::Color::WHITE,
            },
            cursor,
        );
        frame = <iced::Renderer as Headless>::screenshot(
            renderer,
            iced::Size::new(size.width as u32, size.height as u32),
            1.0,
            iced::Color::from_rgb8(10, 17, 23),
        );
    }
    if let Some(folder) = std::env::var_os("FERREX_STORY_SHOTS") {
        let path = std::path::PathBuf::from(folder).join(format!("{name}.png"));
        ::image::save_buffer_with_format(
            path,
            &frame,
            size.width as u32,
            size.height as u32,
            ::image::ColorType::Rgba8,
            ::image::ImageFormat::Png,
        )
        .unwrap();
    }
    if matches!(name, "pause" | "pause-couch" | "small-pause") {
        let pause = &state.domains.player.state.story.pause;
        let line = pause.context.as_ref().unwrap().earlier.as_ref().unwrap();
        for hidden in [
            format!("“{}”", line.text),
            String::from("Follow “brass key”"),
        ] {
            let mut find = Selector::find(hidden.as_str());
            ui.operate(
                renderer,
                &mut iced::advanced::widget::operation::black_box(&mut find),
            );
            assert!(
                !matches!(
                    find.finish(),
                    iced::advanced::widget::operation::Outcome::Some(Some(_))
                ),
                "unrequested disclosure on {name}"
            );
        }
    }
    for &label in labels {
        let mut find = Selector::find(label);
        ui.operate(
            renderer,
            &mut iced::advanced::widget::operation::black_box(&mut find),
        );
        let iced::advanced::widget::operation::Outcome::Some(Some(target)) =
            find.finish()
        else {
            panic!("{name} missing {label}");
        };
        let full = target.bounds();
        let shown = target
            .visible_bounds()
            .unwrap_or_else(|| panic!("{name} hid {label}"));
        assert!(
            shown.width > 0.
                && shown.height > 0.
                && (shown.width - full.width).abs() < 0.1
                && (shown.height - full.height).abs() < 0.1
                && shown.x >= 0.
                && shown.y >= 0.
                && shown.x + shown.width <= size.width + 0.1
                && shown.y + shown.height <= size.height + 0.1,
            "{name} clipped {label} to {shown:?} from {full:?}"
        );
        if name == "small-pause" {
            // 640x360 at 125% has a 3-row transport. The top of the
            // seek hit zone is at y = 115. Include the button padding.
            assert!(
                shown.y - 7. * scale >= 55. * scale
                    && shown.y + shown.height + 7. * scale < 115.,
                "compact reminder overlaps playback controls: {shown:?}"
            );
        }
        if name.starts_with("cue-") {
            use ferrex_player_playback::cues::Action as Cue;
            let controls = &state.domains.player.state.cues;
            let action = match label {
                "Stay" | "Dismiss" => Cue::Dismiss(controls.prompt.unwrap().id),
                "Replay start" => Cue::Replay(controls.replay.unwrap()),
                "Landed late · Undo   J" => {
                    Cue::Undo(controls.undo.unwrap().0)
                }
                "Extra scenes" => Cue::Scenes,
                "Wrong timing" => {
                    let Some(ferrex_player_playback::cues::Timing::Ready(id)) =
                        controls.timing
                    else {
                        panic!("no reportable skip")
                    };
                    Cue::WrongTiming(id)
                }
                "Finish & exit" => Cue::Finish,
                "Too early" | "Too late" | "Missed scene" | "Cancel" => {
                    use ferrex_client_core::playback::cues::TimingIssue;
                    let Some(ferrex_player_playback::cues::Timing::Choosing(
                        id,
                        _,
                    )) = controls.timing
                    else {
                        panic!("missing issue choice")
                    };
                    match label {
                        "Too early" => Cue::Report(id, TimingIssue::TooEarly),
                        "Too late" => Cue::Report(id, TimingIssue::TooLate),
                        "Missed scene" => {
                            Cue::Report(id, TimingIssue::MissedScene)
                        }
                        _ => Cue::WrongTiming(id),
                    }
                }
                label if label.starts_with("Preview scene") => {
                    let (id, preview, _) = controls
                        .scenes
                        .iter()
                        .find(|(_, _, s)| s == label)
                        .unwrap();
                    Cue::Scene(*id, *preview)
                }
                "Return to video" => Cue::Back,
                _ => Cue::Activate(controls.prompt.unwrap().id),
            };
            if !name.starts_with("cue-menu-") {
                assert!(
                    shown.y + shown.height < size.height * 0.4,
                    "{name} covers subtitles"
                );
                if size.width == 640. && !controls.replaying {
                    assert!(
                        shown.y - 5. * scale >= 55. * scale
                            && shown.y + shown.height + 5. * scale < 115.,
                        "{name} overlaps compact transport: {shown:?}"
                    );
                }
            }
            let position = shown.center();
            let mut messages = Vec::new();
            for event in [
                mouse::Event::CursorMoved { position },
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                ui.update(
                    &[iced::Event::Mouse(event)],
                    mouse::Cursor::Available(position),
                    renderer,
                    &mut clipboard::Null,
                    &mut messages,
                );
            }
            let hits = messages
                .into_iter()
                .filter_map(|m| match m {
                    PlayerMessage::Cue(input) => Some(input),
                    PlayerMessage::VideoClicked | PlayerMessage::PlayPause => {
                        panic!("click passed through {label}")
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                hits,
                vec![controls.input(action).unwrap()],
                "{name} {label}"
            );
            continue;
        }
        // Exercise the actual iced hit targets, including propagation to the
        // background on disabled rows and on a click inside the pause card.
        let press = match (name, label) {
            (
                "exchange"
                | "exchange-couch"
                | "exchange-compact"
                | "recovery-couch"
                | "recovery-couch-wide",
                "Replay · CC" | "CC",
            ) => Some(Some(Action::Exchange)),
            ("exchange-missing", "Rewind 10 seconds") => {
                Some(Some(Action::RewindTen))
            }
            (
                "transport-recovery" | "recovery-couch" | "recovery-couch-wide",
                "Restore S1 E3  ·  19:20",
            ) => Some(Some(Action::Restore)),
            (
                "restore-compact" | "restore-long",
                "Restore S12 E145  ·  1:02:48",
            ) => Some(Some(Action::Restore)),
            ("restore-small", "Restore") => Some(Some(Action::Restore)),
            ("pause" | "pause-couch", "Earlier in S1 E1  ·  03:21") => {
                Some(None)
            }
            ("no-track-hover" | "preparing", "Show me why") => Some(None),
            ("exchange-hover" | "exchange-hover-couch", "Replay · CC") => {
                Some(None)
            }
            ("no-track", "Replay last 12 seconds") => {
                Some(Some(Action::Recent))
            }
            ("pause", "Read line") => Some(Some(Action::OnPause(
                state.domains.player.state.story.pause.token.unwrap(),
                ferrex_player_playback::story::OnPause::ReadLine,
            ))),
            ("pause" | "small-pause", "Replay earlier line") => {
                Some(Some(Action::OnPause(
                    state.domains.player.state.story.pause.token.unwrap(),
                    ferrex_player_playback::story::OnPause::Callback,
                )))
            }
            _ => None,
        };
        if let Some(expected) = press {
            let mut messages = Vec::new();
            let position = shown.center();
            for event in [
                mouse::Event::CursorMoved { position },
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                ui.update(
                    &[iced::Event::Mouse(event)],
                    mouse::Cursor::Available(position),
                    renderer,
                    &mut clipboard::Null,
                    &mut messages,
                );
            }
            let mut received = Vec::new();
            for message in messages {
                match message {
                    PlayerMessage::Story(action) => received.push(action),
                    PlayerMessage::VideoClicked | PlayerMessage::PlayPause => {
                        panic!("click on {label} passed through to playback")
                    }
                    _ => {}
                }
            }
            assert_eq!(
                received,
                expected.into_iter().collect::<Vec<_>>(),
                "{name} {label}"
            );
        }
        if state.domains.player.state.story.replay.is_some() {
            assert!(
                shown.y + shown.height < size.height * 0.4,
                "{name} obscures the subtitles"
            );
        }
    }
}

async fn desktop_player() -> (State, iced::Renderer) {
    assert_eq!(std::env::var("FERREX_TEST_NULL_OUTPUT").as_deref(), Ok("1"));
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        fonts.load_font(
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../design/assets/fonts/Inter.ttf"
            ))
            .as_slice()
            .into(),
        );
        fonts.load_font(lucide_icons::lucide_font_bytes().into());
    }
    let renderer = <iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    )
    .await
    .expect("headless player renderer");
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ferrex-transcode/src/hardware/films/hd.mkv")
        .canonicalize()
        .unwrap();
    let file = PlaybackSource::new(url::Url::from_file_path(path).unwrap())
        .with_start_paused(true);
    let (mut state, _, _) = super::super::tests::fixture().await;
    let player = &mut state.domains.player.state;
    player.test_snapshot = None;
    player.backend_request = BackendRequest::NativeWindowProbe;
    player.video_opt = Some(
        open_playback_session(
            &file,
            Duration::from_millis(2_400),
            player.playback_generation,
            player.backend_request,
        )
        .unwrap(),
    );
    player.set_playback_source(file);
    player.story.available = true;
    player.story.can_manage = true;
    player.story.open = true;
    state.window_size = iced::Size::new(1280., 720.);
    // libmpv may be in the act of opening. Wait for its acknowledged
    // pause instead of rendering a fake playing snapshot.
    let deadline = Instant::now() + Duration::from_secs(7);
    loop {
        let player = &mut state.domains.player.state;
        player.video_opt.as_mut().unwrap().synchronize_snapshot();
        if player.playback_snapshot().is_some_and(|s| s.is_paused()) {
            break;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    state.domains.player.state.controls = true;
    (state, renderer)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a headless WGPU renderer and linked libmpv with FERREX_TEST_NULL_OUTPUT=1"]
async fn cue_layout_in_desktop_player() {
    use ferrex_client_core::playback::cues::Prompt;
    let (mut state, mut renderer) = desktop_player().await;
    state.domains.player.state.story.open = false;
    let cues = &mut state.domains.player.state.cues;
    let id = Uuid::new_v4();
    cues.visit = Some(Uuid::new_v4());
    cues.prompt = Some(Prompt {
        id,
        label: "Jump to scene",
        countdown: None,
    });
    screen(
        &state,
        &mut renderer,
        "cue-scene",
        false,
        1.,
        &["Jump to scene   J", "Dismiss"],
    );
    state.window_size = iced::Size::new(640., 360.);
    state.domains.player.state.cues.prompt = Some(Prompt {
        id,
        label: "Skip opening",
        countdown: Some(5),
    });
    screen(
        &state,
        &mut renderer,
        "cue-compact",
        false,
        1.25,
        &["Skip opening in 5 s", "Stay"],
    );
    state.domains.player.state.cues.undo = Some((id, "Landed late · Undo"));
    state.domains.player.state.cues.replay = Some(id);
    screen(
        &state,
        &mut renderer,
        "cue-undo",
        false,
        1.25,
        &["Replay start", "Landed late · Undo   J"],
    );
    state.domains.player.state.cues.replaying = true;
    screen(
        &state,
        &mut renderer,
        "cue-return",
        false,
        1.25,
        &["Return to video"],
    );
    use ferrex_client_core::playback::cues::CueKind;
    use ferrex_player_playback::cues::{Controls, Timing};
    state.window_size = iced::Size::new(880., 720.);
    let p = &mut state.domains.player.state;
    p.show_settings = true;
    let report = Uuid::new_v4();
    let first = "Preview scene 1  ·  01:55:00";
    let second = "Preview scene 2  ·  01:59:25";
    p.cues = Controls {
        visit: Some(Uuid::new_v4()),
        timing: Some(Timing::Ready(report)),
        can_finish: true,
        scene_status: Some("Preview returns here and keeps your place."),
        scenes: vec![
            (Uuid::new_v4(), true, first.to_owned()),
            (Uuid::new_v4(), true, second.to_owned()),
        ],
        ..Default::default()
    };
    screen(
        &state,
        &mut renderer,
        "cue-menu-scenes",
        false,
        1.,
        &[
            "Extra scenes",
            first,
            second,
            "Wrong timing",
            "Finish & exit",
        ],
    );
    let p = &mut state.domains.player.state;
    p.cues.scenes.clear();
    p.cues.scene_status = None;
    p.cues.timing = Some(Timing::Choosing(report, CueKind::Opening));
    screen(
        &state,
        &mut renderer,
        "cue-menu-timing",
        false,
        1.,
        &[
            "Too early",
            "Too late",
            "Missed scene",
            "Cancel",
            "Finish & exit",
        ],
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a headless WGPU renderer and linked libmpv with FERREX_TEST_NULL_OUTPUT=1"]
async fn story_layout_in_desktop_and_couch_players() {
    let (mut state, mut renderer) = desktop_player().await;
    {
        let story = &mut state.domains.player.state.story;
        story.tools = true;
        story.open = false;
    }
    screen(
        &state,
        &mut renderer,
        "exchange",
        false,
        1.,
        &["Replay · CC", "Story"],
    );
    state.domains.player.state.story.exchange_blocked =
        Some("This video needs text subtitles to replay dialogue.");
    screen(
        &state,
        &mut renderer,
        "exchange-hover",
        false,
        1.,
        &["Replay · CC", "Story"],
    );
    screen(
        &state,
        &mut renderer,
        "exchange-hover-couch",
        true,
        1.,
        &["Replay · CC", "Story"],
    );
    state.domains.player.state.story.exchange_blocked = None;
    screen(
        &state,
        &mut renderer,
        "exchange-couch",
        true,
        1.,
        &["Replay · CC", "Story"],
    );
    state.window_size = iced::Size::new(640., 360.);
    screen(
        &state,
        &mut renderer,
        "exchange-compact",
        false,
        1.25,
        &["Replay · CC", "Story"],
    );
    state.window_size = iced::Size::new(1280., 720.);
    state.domains.player.state.story.restore =
        Some("Restore S1 E3  ·  19:20".into());
    screen(
        &state,
        &mut renderer,
        "transport-recovery",
        false,
        1.,
        &["Restore S1 E3  ·  19:20"],
    );
    screen(
        &state,
        &mut renderer,
        "recovery-couch",
        true,
        1.,
        &["Replay · CC", "Restore S1 E3  ·  19:20", "Story"],
    );
    state.window_size = iced::Size::new(1920., 1080.);
    screen(
        &state,
        &mut renderer,
        "recovery-couch-wide",
        true,
        1.,
        &["Replay · CC", "Restore S1 E3  ·  19:20", "Story"],
    );
    state.domains.player.state.story.restore =
        Some("Restore S12 E145  ·  1:02:48".into());
    let player = &mut state.domains.player.state;
    let old_clock = (player.last_valid_position, player.last_valid_duration);
    player.last_valid_position = 3661.;
    player.last_valid_duration = 7322.;
    state.window_size = iced::Size::new(640., 360.);
    screen(
        &state,
        &mut renderer,
        "restore-compact",
        false,
        1.25,
        &[
            "Restore S12 E145  ·  1:02:48",
            "Replay · CC",
            "01:01:01 / 02:02:02",
        ],
    );
    state.window_size = iced::Size::new(480., 330.);
    screen(
        &state,
        &mut renderer,
        "restore-small",
        false,
        1.,
        &["Restore", "CC", "01:01:01 / 02:02:02"],
    );
    let player = &mut state.domains.player.state;
    (player.last_valid_position, player.last_valid_duration) = old_clock;
    state.window_size = iced::Size::new(1280., 720.);
    screen(
        &state,
        &mut renderer,
        "restore-long",
        true,
        1.,
        &["Restore S12 E145  ·  1:02:48", "Replay · CC"],
    );
    {
        let story = &mut state.domains.player.state.story;
        story.restore = None;
        story.open = true;
        story.exchange = true;
        story.status = Some(
            "No complete captioned line here. Try just after someone speaks.",
        );
        story.exchange_blocked = story.status;
    }
    screen(
        &state,
        &mut renderer,
        "exchange-missing",
        false,
        1.,
        &["Replay exchange", "Rewind 10 seconds", "Back to video"],
    );
    {
        let story = &mut state.domains.player.state.story;
        story.tools = false;
        story.exchange = false;
        story.status = None;
        story.exchange_blocked = None;
    }
    screen(
        &state,
        &mut renderer,
        "consent",
        true,
        1.,
        &["Turn on Story", "Back"],
    );
    state.domains.player.state.story.enabled = true;
    let primary = [
        "Show me why",
        "Catch me up",
        "Browse story threads",
        "My story edits",
    ];
    screen(&state, &mut renderer, "couch", true, 1., &primary);
    screen(&state, &mut renderer, "desktop", false, 1., &primary);
    // Keep all menu actions in the same place as an actual read begins,
    // including a measured disabled row with a real hover explanation.
    let panel = &mut state.domains.player.state.story;
    panel.pause.supported = true;
    panel.pause.context =
        Some(Box::new(super::super::tests::moments::without_dialogue()));
    let menu = [
        "Show me why",
        "Catch me up",
        "Replay last 12 seconds",
        "Follow this thread",
    ];
    screen(&state, &mut renderer, "no-track", false, 1., &menu);
    screen(&state, &mut renderer, "no-track-hover", false, 1., &menu);
    screen(&state, &mut renderer, "no-track-couch", true, 1., &menu);
    state.domains.player.state.story.status =
        Some("Couldn’t prepare that replay. Try again.");
    screen(
        &state,
        &mut renderer,
        "retry-couch",
        true,
        1.,
        &["Couldn’t prepare that replay. Try again.", "Show me why"],
    );
    let panel = &mut state.domains.player.state.story;
    panel.busy = true;
    panel.status = Some("Preparing the last few seconds…");
    screen(&state, &mut renderer, "preparing", false, 1., &menu);
    state.window_size = iced::Size::new(640., 360.);
    screen(
        &state,
        &mut renderer,
        "small-notice",
        false,
        1.25,
        &["Story", "Preparing the last few seconds…", "Cancel"],
    );
    state.window_size = iced::Size::new(1280., 720.);
    let player = &mut state.domains.player.state;
    player.controls = true;
    player.story.busy = false;
    player.story.status = None;
    player.story.open = false;
    player.story.pause.hidden = false;
    player.story.pause.shown_at = Some(Instant::now());
    player.story.pause.token = Some(Uuid::new_v4());
    assert!(
        state
            .domains
            .player
            .state
            .pause_card(state.window_size, 1., false, None)
            .is_none(),
        "pause-recent"
    );
    let panel = &mut state.domains.player.state.story;
    panel.enabled = false;
    screen(
        &state,
        &mut renderer,
        "pause-invitation",
        false,
        1.,
        &["Story", "Try Story"],
    );
    let panel = &mut state.domains.player.state.story;
    panel.enabled = true;
    let context = panel.pause.context.as_mut().unwrap();
    context.season = Some(2);
    context.episode = Some(3);
    context.can_include_earlier = true;
    assert!(
        state
            .domains
            .player
            .state
            .pause_card(state.window_size, 1., false, None)
            .is_none(),
        "pause-partial"
    );
    let context = state
        .domains
        .player
        .state
        .story
        .pause
        .context
        .as_mut()
        .unwrap();
    context.can_search = true;
    context.threads.phrases = vec!["brass key".into()];
    assert!(
        state
            .domains
            .player
            .state
            .pause_card(state.window_size, 1., false, None)
            .is_none(),
        "pause-recurring"
    );
    let panel = &mut state.domains.player.state.story;
    panel.pause.movie_position = Some(1_249_000);
    panel.pause.context = Some(Box::new(super::super::tests::moments::empty()));
    screen(
        &state,
        &mut renderer,
        "pause-movie",
        false,
        1.,
        &[
            "Catch me up",
            "Already seen the opening?",
            "Movie reminder…",
        ],
    );
    let panel = &mut state.domains.player.state.story;
    panel.open = true;
    panel.pause.confirm_movie = panel.pause.movie_position;
    panel.pause.recap_after_confirm = true;
    let confirm =
        ["Seen through 20:49?", "Back to video", "Yes, play reminder"];
    screen(&state, &mut renderer, "confirm-movie", false, 1., &confirm);
    screen(
        &state,
        &mut renderer,
        "confirm-movie-couch",
        true,
        1.,
        &confirm,
    );
    let panel = &mut state.domains.player.state.story;
    panel.open = false;
    panel.pause.recap_after_confirm = false;
    panel.pause.movie_position = None;
    panel.pause.confirm_movie = None;
    state.domains.player.state.story.pause.context =
        Some(Box::new(super::super::tests::moments::connection()));
    let card = [
        "Earlier in S1 E1  ·  03:21",
        "Replay earlier line",
        "Read line",
    ];
    screen(&state, &mut renderer, "pause", false, 1., &card);
    screen(&state, &mut renderer, "pause-couch", true, 1., &card);
    state.domains.player.state.story.pause.line_revealed = true;
    let read = [
        "“If the ferry sinks, leave the brass key under the station clock.”",
        "Replay earlier line",
        "Follow “brass key”",
    ];
    screen(&state, &mut renderer, "read-line", false, 1., &read);
    screen(&state, &mut renderer, "read-couch", true, 1., &read);
    state.domains.player.state.story.pause.line_revealed = false;
    state.window_size = iced::Size::new(640., 360.);
    screen(
        &state,
        &mut renderer,
        "small-pause",
        false,
        1.25,
        &["Replay earlier line"],
    );
    state.window_size = iced::Size::new(1280., 720.);
    let panel = &mut state.domains.player.state.story;
    panel.open = true;
    panel.pause.confirm_earlier = true;
    screen(
        &state,
        &mut renderer,
        "earlier",
        false,
        1.,
        &["Only what I watched here", "I’ve seen all earlier episodes"],
    );
    let panel = &mut state.domains.player.state.story;
    panel.pause = Default::default();
    let options = ["envelope", "station", "dining car", "Back"];
    let panel = &mut state.domains.player.state.story;
    panel.status = Some(CHOOSE_TERM);
    panel.threads = options[..3].iter().map(|s| s.to_string()).collect();
    screen(&state, &mut renderer, "couch-terms", true, 1., &options);
    screen(&state, &mut renderer, "desktop-terms", false, 1., &options);
    let panel = &mut state.domains.player.state.story;
    panel.threads.clear();
    panel.status = None;
    let moments = (1..=3)
        .map(|i| StoryMoment {
            until_ms: i * 8000,
            source_ms: 123_000,
            season: Some(1),
            episode: Some(i as u16),
        })
        .collect();
    state.domains.player.state.story.replay = Some(Replay {
        clips: 3,
        moments,
        duration_ms: 24_000,
        elapsed_ms: 9_000,
        paused: false,
        captions: Some(true),
    });
    let strip = [
        "Pause",
        "Return to video",
        "Captions on",
        "Previous scene",
        "Next scene",
    ];
    screen(&state, &mut renderer, "couch-replay", true, 1., &strip);
    state.window_size = iced::Size::new(640., 360.);
    screen(&state, &mut renderer, "small", false, 1.25, &strip);
    state
        .domains
        .player
        .state
        .story
        .show_replay_controls(Instant::now() - Duration::from_secs(5));
    screen(&state, &mut renderer, "desktop-hidden", false, 1.25, &[]);
    state.window_size = iced::Size::new(1280., 720.);
    screen(&state, &mut renderer, "couch-hidden", true, 1., &[]);
    let story = &mut state.domains.player.state.story;
    story.tools = true;
    story.exchange = true;
    let single = story.replay.as_mut().unwrap();
    single.clips = 1;
    single.moments.truncate(1);
    single.duration_ms = single.moments[0].until_ms;
    single.elapsed_ms = 1_000;
    assert!(!story.choices().iter().any(|(a, _)| *a == Action::NextScene));
    story.show_replay_controls(Instant::now());
    screen(
        &state,
        &mut renderer,
        "exchange-cc",
        false,
        1.,
        &["Return to video", "Captions on", "Replay again"],
    );
    drop(state);
    Box::pin(details::returning_series(&mut renderer)).await;
}
