use super::*;
use std::time::Duration;

fn constant(l: f32, r: f32) -> Stereo {
    Stereo {
        left: [l; 64],
        right: [r; 64],
    }
}

#[test]
fn frames_do_not_interpolate_across_a_seek_or_follow_out_of_order_samples() {
    let mut frames = Frames::default();
    let at = Duration::from_millis;
    frames.update(1, at(50), constant(1., 0.), Motion::Normal);
    frames.update(1, at(75), constant(0., 1.), Motion::Normal);
    let mixed = frames.last.unwrap().2;
    assert!((0.3..0.99).contains(&mixed.left[4]));
    assert!((0.4..0.8).contains(&mixed.right[4]));
    frames.update(1, at(60), constant(1., 0.), Motion::Normal);
    assert_eq!(frames.last.unwrap().1, at(75));
    frames.update(2, at(0), constant(0., 1.), Motion::Normal);
    assert_eq!(frames.last.unwrap().2.left, [0.; 64]);
    frames.update(2, at(20), constant(1., 0.), Motion::Frozen);
    assert_eq!(frames.last.unwrap().1, at(0));
    frames.update(2, at(600), constant(1., 0.), Motion::Normal);
    assert_eq!(frames.last.unwrap().2.left, [1.; 64]);
}

#[tokio::test]
#[ignore = "isolated headless WGPU render of deterministic band levels"]
async fn render_all_audioviz_effects() {
    use iced::{
        Color, Size,
        advanced::renderer::{Headless, Style},
        mouse,
    };
    let mut renderer = <iced::Renderer as Headless>::new(
        iced::Font::default(),
        iced::Pixels(16.),
        None,
    )
    .await
    .unwrap();
    let mut levels = Stereo {
        left: [0.; 64],
        right: [0.; 64],
    };
    for i in 0..64 {
        levels.left[i] = 0.25 + 0.68 * (i as f32 * 0.21).sin().abs();
        levels.right[i] = 0.15 + 0.45 * (i as f32 * 0.13).cos().abs();
    }
    let render = |renderer: &mut iced::Renderer, frame: &Stereo, options| {
        let mut tree = iced_runtime::UserInterface::build(
            shader::view::<()>(frame, options, 400., Default::default()),
            Size::new(640., 400.),
            Default::default(),
            renderer,
        );
        tree.draw(
            renderer,
            &iced::Theme::Dark,
            &Style {
                text_color: Color::WHITE,
            },
            mouse::Cursor::Unavailable,
        );
        let rgba = <iced::Renderer as Headless>::screenshot(
            renderer,
            Size::new(640, 400),
            1.,
            Color::BLACK,
        );
        ::image::RgbaImage::from_raw(640, 400, rgba).unwrap()
    };
    let mut distinct = std::collections::HashSet::new();
    for effect in Effect::ALL {
        let options = Preferences {
            effect,
            ..Default::default()
        };
        let pixels = render(&mut renderer, &levels, options);
        let count = pixels.pixels().filter(|c| c[0] > 4 || c[2] > 4).count();
        assert!(
            count > 200 && count < 640 * 400 * 9 / 10,
            "{effect:?} coverage {count}"
        );
        assert!(distinct.insert(count));
        if let Some(output) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") {
            pixels
                .save(
                    std::path::PathBuf::from(output)
                        .join(format!("visualizer-{effect:?}.png")),
                )
                .unwrap();
        }
        let mono = Preferences {
            effect,
            palette: Palette::Monochrome,
            ..Default::default()
        };
        let frame = render(&mut renderer, &constant(1., 0.), mono);
        assert!(frame.pixels().all(|c| c[0] == c[1] && c[0] == c[2]));
        let size = |left: bool| {
            frame
                .enumerate_pixels()
                .filter(|(x, _, c)| (*x < 320) == left && c[0] > 30)
                .count()
        };
        match effect {
            Effect::CircleSplit | Effect::Wave | Effect::String => {
                assert!(size(true) > 200 && size(false) == 0);
            }
            Effect::Bar => {
                // Mono averages the two channels. At amplitude 0.5 the
                // reference covers exactly 40% of a 400-pixel image.
                let rows = (0..400)
                    .filter(|y| frame.get_pixel(80, *y)[0] > 32)
                    .count();
                assert!((159..=161).contains(&rows), "bar height {rows}");
            }
            Effect::Polygon => {
                assert!(size(true).abs_diff(size(false)) < 50);
            }
        }
    }
}
