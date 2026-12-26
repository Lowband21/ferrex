//! Run in a headless WGPU slot. Build and measure the actual player
//! overlays, including the video widget, without a desktop window.
use super::*;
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
    for _ in 0..3 {
        ui.update(
            &[iced::Event::Window(iced::window::Event::RedrawRequested(
                Instant::now(),
            ))],
            mouse::Cursor::Unavailable,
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
            mouse::Cursor::Unavailable,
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
        if state.domains.player.state.story.replay.is_some() {
            assert!(
                shown.y + shown.height < size.height * 0.4,
                "{name} obscures the subtitles"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a headless WGPU renderer and linked libmpv with FERREX_TEST_NULL_OUTPUT=1"]
async fn story_layout_in_desktop_and_couch_players() {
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
    let mut renderer = <iced::Renderer as Headless>::new(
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
}
