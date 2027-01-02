//! Compatibility re-export for playback overlay view helpers.

use crate::{domains::ui::playback_ui, state::State};
pub use ferrex_player_playback::view::{calculate_seek_position, format_time};

/// The player is open, and its title has yet to begin.
pub(crate) fn starts_soon(state: &State) -> bool {
    let player = &state.domains.player.state;
    !player.has_internal_session()
        && ferrex_player_playback::view::playback_surface_status(player)
            .is_none()
        && playback_ui::waits(state)
}

#[cfg(test)]
pub(crate) mod tests {
    use ferrex_player_api::{
        services::api::FilmReply, testing::TestApiService,
    };
    use ferrex_player_playback::{
        PlayerDomainState, PlayerMessage,
        constants::player_controls::{
            SEEK_BAR_CENTER_FROM_BOTTOM, SEEK_BAR_HIT_ZONE_HEIGHT,
        },
        contract::PlaybackSource,
        controls::Transport,
        update::resolve_playback_stream_source,
    };
    use iced::{
        Color, Element, Event, Font, Pixels, Point, Rectangle, Size, Theme,
        advanced::{
            clipboard,
            renderer::{Headless, Style},
            widget::{Id, Operation},
        },
        mouse,
    };
    use iced_test::{
        futures::futures::executor::block_on,
        runtime::{UserInterface, user_interface::Cache},
    };
    use lucide_icons::Icon;
    use serde_json::{Value, json};
    use std::{sync::Arc, time::Duration};

    /// The files of one title: on this server, and with two others.
    pub(crate) const FILES: [&str; 3] = [
        "00000000-0000-0000-0000-0000000000b1",
        "00000000-0000-0000-0000-0000000000b2",
        "00000000-0000-0000-0000-0000000000b3",
    ];
    pub(crate) const ALL: [&str; 4] = ["original", "1080p", "720p", "480p"];

    /// What a server says to an app that asks for the first of them. The one at
    /// `plays` does, in one of `qualities`. Nothing comes from the last one.
    pub(crate) fn answer(plays: usize, qualities: &[&str]) -> Value {
        let source = |at: usize, name: &str, cut: &str, about: &str| {
            json!({
                "file": FILES[at], "name": name, "cut": cut, "about": about,
                "plays": at == plays,
                "trouble": (at == 2).then_some("Does not answer"),
            })
        };
        json!({"status": "success", "data": {
            "session": uuid::Uuid::from_u128(7),
            "player": "mpv",
            "method": "original",
            "original": "4K HDR",
            "qualities": qualities,
            "source": {
                "bit_rate": 62_000_000,
                "video": [{"width": 3840, "height": 2160}],
            },
            "sources": [
                source(0, "This server", "1 h 57 min", "1080p · HEVC · 8 Mb/s"),
                source(1, "Aunt Olive", "Director's cut, 2 h 11 min",
                    "4K HDR · HEVC · 62 Mb/s"),
                source(2, "Uncle Bob", "1 h 57 min", "720p · H.264"),
            ],
        }})
    }

    pub(crate) fn reply(status: u16, body: &Value) -> FilmReply {
        FilmReply {
            status,
            body: body.to_string().into_bytes(),
            ..Default::default()
        }
    }

    /// The title, once the server has said this.
    pub(crate) async fn opened(answer: &Value) -> PlaybackSource {
        let server = "http://sources.example";
        let api = TestApiService::new(server);
        api.set_playback_ticket("ticket");
        api.answer_film_requests([reply(200, answer)]);
        let file = FILES[0].parse().unwrap();
        let (api, server) = (Arc::new(api), server.into());
        let (start, together) = (Duration::ZERO, false);
        resolve_playback_stream_source(api, server, file, start, None, together)
            .await
            .unwrap()
    }

    /// Every word on a screen, and where it is.
    #[derive(Debug, Default)]
    pub(crate) struct Words(pub Vec<(String, Rectangle)>);

    impl Operation for Words {
        fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
            f(self);
        }
        fn text(&mut self, _: Option<&Id>, bounds: Rectangle, words: &str) {
            self.0.push((words.to_owned(), bounds));
        }
    }

    impl Words {
        pub(crate) fn has(&self, words: &str) -> bool {
            self.0.iter().any(|(one, _)| one == words)
        }

        /// Where these are, which have to be there once.
        #[track_caller]
        pub(crate) fn at(&self, words: &str) -> Rectangle {
            let mut found = self.0.iter().filter(|(one, _)| one == words);
            let Some((_, bounds)) = found.next() else {
                panic!("no {words:?} in {:?}", self.0);
            };
            assert!(found.next().is_none(), "{words:?} is there twice");
            *bounds
        }
    }

    /// The app's own typefaces, for pictures that look like it.
    pub(crate) fn bring_fonts() {
        ferrex_player_kit::typeface::bring();
        iced_wgpu::graphics::text::font_system()
            .write()
            .unwrap()
            .load_font(lucide_icons::lucide_font_bytes().into());
    }

    pub(crate) fn renderer() -> iced::Renderer {
        bring_fonts();
        block_on(<iced::Renderer as Headless>::new(
            Font::with_name("Inter"),
            Pixels(16.0),
            None,
        ))
        .expect("a graphics driver, if only one in software")
    }

    /// The words of a screen. It leaves a picture where the environment names a
    /// folder for them.
    pub(crate) fn read<Message>(
        renderer: &mut iced::Renderer,
        screen: Element<'_, Message>,
        size: Size,
        name: &str,
    ) -> Words {
        let mut ui =
            UserInterface::build(screen, size, Cache::default(), renderer);
        let mut words = Words::default();
        ui.operate(renderer, &mut words);
        if let Some(folder) = std::env::var_os("FERREX_STORY_SHOTS") {
            // Buttons look disabled until a frame has been asked for.
            let now = iced::time::Instant::now();
            let frame = iced::window::Event::RedrawRequested(now);
            let cursor = mouse::Cursor::Unavailable;
            let _ = ui.update(
                &[Event::Window(frame)],
                cursor,
                renderer,
                &mut clipboard::Null,
                &mut Vec::new(),
            );
            let style = Style {
                text_color: Color::WHITE,
            };
            ui.draw(renderer, &Theme::Dark, &style, cursor);
            let (width, height) = (size.width as u32, size.height as u32);
            let pixels = <iced::Renderer as Headless>::screenshot(
                renderer,
                Size::new(width, height),
                1.0,
                Color::from_rgb8(52, 74, 92),
            );
            let file = format!("{name}.png");
            image::save_buffer(
                std::path::Path::new(&folder).join(file),
                &pixels,
                width,
                height,
                image::ColorType::Rgba8,
            )
            .unwrap();
        }
        words
    }

    /// The controls over a film with the panel open.
    fn panel(
        player: &PlayerDomainState,
        size: Size,
        scale: f32,
    ) -> Element<'_, PlayerMessage> {
        let local = Transport::Local;
        player.controls_overlay(
            size,
            scale,
            local,
            std::convert::identity,
            None,
        )
    }

    #[tokio::test]
    async fn the_sources_are_listed_over_the_qualities() {
        let mut player = PlayerDomainState::default();
        player.last_valid_position = 2_710.0;
        player.last_valid_duration = 7_020.0;
        player.show_quality_scale = true;
        player.set_playback_source(opened(&answer(0, &ALL)).await);
        let mut renderer = renderer();
        let check = Icon::Check.unicode().to_string();
        for (width, height, scale) in [
            (1280.0, 720.0, 1.0),
            (760.0, 960.0, 1.55),
            (420.0, 760.0, 1.0),
        ] {
            let size = Size::new(width, height);
            let name = format!("sources-{width}x{height}");
            let screen = panel(&player, size, scale);
            let words = read(&mut renderer, screen, size, &name);
            let order = [
                "Source",
                "This server",
                "1 h 57 min · 1080p · HEVC · 8 Mb/s",
                "Aunt Olive",
                "Director's cut, 2 h 11 min · 4K HDR · HEVC · 62 Mb/s",
                "Uncle Bob",
                "Does not answer",
                "Auto",
                "45:10 / 01:57:00",
            ];
            let places = order.map(|one| words.at(one));
            for (above, below) in places.iter().zip(&places[1..]) {
                assert!(above.y + above.height <= below.y, "{name}: {words:?}");
            }
            for (one, bounds) in order.iter().zip(places) {
                let end = bounds.x + bounds.width;
                assert!(bounds.x >= 0.0 && end <= width, "{name} cuts {one}");
                let end = bounds.y + bounds.height;
                assert!(end <= height, "{name} hides {one}");
            }
            assert!(!words.has("1 h 57 min · 720p · H.264"));
            // Only what plays has the mark, before its name.
            let (mark, own) = (words.at(&check).center(), places[1]);
            assert!(mark.x < own.x && (mark.y - own.y).abs() < 40.0 * scale);

            for (file, name) in FILES.iter().zip([1, 3, 5]) {
                let at = places[name].center();
                let left = mouse::Button::Left;
                let mut messages = Vec::new();
                let click = [
                    mouse::Event::ButtonPressed(left),
                    mouse::Event::ButtonReleased(left),
                ]
                .map(Event::Mouse);
                let screen = panel(&player, size, scale);
                let cache = Cache::default();
                let mut ui =
                    UserInterface::build(screen, size, cache, &mut renderer);
                let _ = ui.update(
                    &click,
                    mouse::Cursor::Available(at),
                    &mut renderer,
                    &mut clipboard::Null,
                    &mut messages,
                );
                assert!(
                    matches!(messages.as_slice(),
                        [PlayerMessage::SourceSelected(one)] if one == file),
                    "{messages:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn the_panel_only_has_what_there_is_to_choose() {
        let mut player = PlayerDomainState::default();
        player.last_valid_duration = 7_020.0;
        player.show_quality_scale = true;
        let mut renderer = renderer();
        let size = Size::new(1280.0, 720.0);
        let gauge = Icon::Gauge.unicode().to_string();
        let mut shown = |player: &PlayerDomainState, name| {
            let screen = panel(player, size, 1.0);
            let words = read(&mut renderer, screen, size, name);
            [gauge.as_str(), "Source", "Auto"].map(|one| words.has(one))
        };
        let mut alone = answer(1, &ALL);
        alone["data"]["sources"] = json!([]);
        player.set_playback_source(opened(&alone).await);
        assert_eq!(shown(&player, "qualities-only"), [true, false, true]);

        // The way to the sources is there without any qualities.
        player.set_playback_source(opened(&answer(1, &ALL[..1])).await);
        assert_eq!(shown(&player, "sources-only"), [true, true, false]);

        // Nobody changes the cut while others watch the same.
        player.in_step = true;
        assert_eq!(shown(&player, "in-step"), [false, false, false]);
        player.set_playback_source(opened(&answer(0, &ALL)).await);
        assert_eq!(shown(&player, "in-step-qualities"), [true, false, true]);
    }

    /// Iced draws a rectangular handle as tall as its slider. The block on the
    /// time bar must stay small without making the bar harder to hit.
    #[test]
    fn the_time_bar_is_taller_for_the_pointer_than_for_the_eye() {
        let size = Size::new(1000.0, 600.0);
        let rail = size.height - SEEK_BAR_CENTER_FROM_BOTTOM;
        let reach = SEEK_BAR_HIT_ZONE_HEIGHT / 2.0;
        let mut player = PlayerDomainState::default();
        player.last_valid_position = 50.0;
        player.last_valid_duration = 100.0;
        player.source_duration = Some(100.0);
        let mut renderer = block_on(<iced::Renderer as Headless>::new(
            Font::DEFAULT,
            Pixels(16.0),
            None,
        ))
        .expect("a graphics driver, if only one in software");
        let controls = |renderer: &mut iced::Renderer| {
            let controls = player.build_controls(size.width);
            UserInterface::build(controls, size, Cache::default(), renderer)
        };

        for y in [rail - reach + 1.0, rail, rail + reach - 1.0] {
            let position = Point::new(750.0, y);
            let left = mouse::Button::Left;
            let mut messages = Vec::new();
            controls(&mut renderer).update(
                &[
                    Event::Mouse(mouse::Event::CursorMoved { position }),
                    Event::Mouse(mouse::Event::ButtonPressed(left)),
                    Event::Mouse(mouse::Event::ButtonReleased(left)),
                ],
                mouse::Cursor::Available(position),
                &mut renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            let [PlayerMessage::Seek(to), PlayerMessage::SeekRelease] =
                messages.as_slice()
            else {
                panic!("at {y}: {messages:?}");
            };
            assert!((75.0..78.0).contains(to), "at {y}: {to}");
        }

        controls(&mut renderer).draw(
            &mut renderer,
            &Theme::Dark,
            &Style {
                text_color: Color::WHITE,
            },
            mouse::Cursor::Unavailable,
        );
        let pixels = <iced::Renderer as Headless>::screenshot(
            &mut renderer,
            Size::new(1000, 600),
            1.0,
            Color::BLACK,
        );
        // Half of the film has played, so the block is in the middle.
        let white = |y: usize| pixels[(y * 1000 + 500) * 4] > 200;
        let area = (rail - reach) as usize..(rail + reach) as usize;
        let block = area.filter(|y| white(*y)).count();
        assert!((10..=20).contains(&block), "the block is {block} tall");
        assert!(white(rail as usize), "the block is not on the rail");
    }
}
