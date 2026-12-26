//! Compatibility re-export for playback overlay view helpers.

pub use ferrex_player_playback::view::{calculate_seek_position, format_time};

#[cfg(test)]
mod tests {
    use ferrex_player_playback::{
        PlayerDomainState, PlayerMessage,
        constants::player_controls::{
            SEEK_BAR_CENTER_FROM_BOTTOM, SEEK_BAR_HIT_ZONE_HEIGHT,
        },
    };
    use iced::{
        Color, Event, Font, Pixels, Point, Size, Theme,
        advanced::{
            clipboard,
            renderer::{Headless, Style},
        },
        mouse,
    };
    use iced_test::{
        futures::futures::executor::block_on,
        runtime::{UserInterface, user_interface::Cache},
    };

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
