//! Draws the gallery into PNG files.

use super::stage::Stage;
use super::{Gallery, Message, Page};
use ferrex_player_kit::focus;
use iced::advanced::image::Renderer as _;
use iced::advanced::widget::Id;
use iced::keyboard::{Modifiers, key::Named};
use std::path::Path;

/// A picture to take: a page, a window, a text scale and what happens before.
struct Shot {
    name: &'static str,
    page: Page,
    size: (f32, f32),
    scale: f32,
    acts: &'static [Act],
}

/// Something the user does before the picture is taken.
enum Act {
    Send(fn() -> Message),
    Focus(&'static str),
    Point(&'static str),
    At(f32, f32),
    Press,
    Key(Named),
    Wait(u64),
}

const LARGE: (f32, f32) = (1440.0, 900.0);
const SMALL: (f32, f32) = (1180.0, 760.0);
const WIDE: (f32, f32) = (2560.0, 1440.0);

const fn shot(name: &'static str, page: Page, size: (f32, f32)) -> Shot {
    Shot {
        name,
        page,
        size,
        scale: 1.0,
        acts: &[],
    }
}

const fn at(scale: f32, shot: Shot) -> Shot {
    Shot { scale, ..shot }
}

const fn after(acts: &'static [Act], shot: Shot) -> Shot {
    Shot { acts, ..shot }
}

const SHOTS: &[Shot] = &[
    shot("overview-1440", Page::Overview, LARGE),
    shot("overview-1180", Page::Overview, SMALL),
    shot("overview-2560", Page::Overview, WIDE),
    at(1.5, shot("overview-text-150", Page::Overview, LARGE)),
    shot("activity-1440", Page::Activity, LARGE),
    shot("activity-1180", Page::Activity, SMALL),
    shot("activity-2560", Page::Activity, WIDE),
    at(1.5, shot("activity-text-150", Page::Activity, LARGE)),
    shot("setting-1440", Page::Libraries, LARGE),
    shot("setting-1180", Page::Libraries, SMALL),
    shot("setting-2560", Page::Libraries, WIDE),
    at(1.5, shot("setting-text-150", Page::Libraries, LARGE)),
    shot("review-1440", Page::Review, LARGE),
    shot("review-1180", Page::Review, SMALL),
    shot("review-2560", Page::Review, WIDE),
    at(1.5, shot("review-text-150", Page::Review, LARGE)),
    shot("table-1440", Page::Catalog, LARGE),
    at(1.5, shot("table-text-150", Page::Catalog, LARGE)),
    shot("parts-1440", Page::Parts, (1440.0, 1800.0)),
    at(1.5, shot("parts-text-150", Page::Parts, (1440.0, 3200.0))),
    shot("bars-900", Page::Bars, (900.0, 640.0)),
    shot("bars-430", Page::Bars, (430.0, 960.0)),
    at(1.5, shot("bars-text-150", Page::Bars, (645.0, 1440.0))),
    // What moves, opens or shows where the keyboard is.
    after(
        &[Act::Point("Machine"), Act::At(677.0, 530.0), Act::Press],
        shot("seam-live", Page::Overview, LARGE),
    ),
    after(
        &[Act::At(500.0, 480.0), Act::Wait(16)],
        shot("lane-pointed", Page::Overview, LARGE),
    ),
    after(
        &[
            Act::Focus("films"),
            Act::Key(Named::ArrowDown),
            Act::Wait(16),
        ],
        shot("list-open", Page::Parts, LARGE),
    ),
    after(
        &[
            Act::Key(Named::Tab),
            Act::Focus("sign"),
            Act::Wait(16),
            Act::Wait(16),
        ],
        shot("focus-hint", Page::Parts, LARGE),
    ),
    after(
        &[Act::Focus("lead")],
        shot("focus-lead", Page::Parts, LARGE),
    ),
    after(
        &[Act::Focus("every")],
        shot("focus-input", Page::Libraries, LARGE),
    ),
    after(
        &[Act::Send(|| Message::Ask(true)), Act::Wait(16)],
        shot("dialog", Page::Libraries, LARGE),
    ),
    after(
        &[Act::Send(|| Message::Strip)],
        shot("strip", Page::Libraries, LARGE),
    ),
    shot("setting-900", Page::Libraries, (900.0, 760.0)),
    shot("setting-700", Page::Libraries, (700.0, 760.0)),
    shot("setting-480", Page::Libraries, (480.0, 760.0)),
    shot("activity-700", Page::Activity, (700.0, 760.0)),
    at(
        2.0,
        shot("setting-text-200", Page::Libraries, (1920.0, 1080.0)),
    ),
];

/// Takes all pictures, or those whose name begins with `only`.
pub fn take(directory: &Path, only: Option<&str>) {
    let wanted = |shot: &&Shot| {
        only.is_none_or(|only| {
            only.split(',').any(|name| shot.name.starts_with(name))
        })
    };
    let mut stage = Stage::new(LARGE.0, LARGE.1);
    for shot in SHOTS.iter().filter(wanted) {
        let size = iced::Size::new(shot.size.0, shot.size.1);
        let mut app = Gallery::new(shot.page, size, shot.scale);
        stage.reset(size);
        // Pictures are read in the background, which a still cannot wait for.
        let _held: Vec<_> = app
            .art
            .all()
            .map(|picture| stage.renderer.load_image(picture))
            .collect();
        for act in shot.acts {
            let messages = match act {
                Act::Send(message) => vec![message()],
                Act::Focus(id) => {
                    let on = focus::on::<()>(Id::new(id));
                    stage.operate(app.view(), on);
                    Vec::new()
                }
                Act::Point(words) => {
                    let place = stage.find(app.view(), *words);
                    let place = place.expect("the words are on the page");
                    let center = place.center();
                    stage.point(app.view(), center.x, center.y)
                }
                Act::At(x, y) => stage.point(app.view(), *x, *y),
                Act::Press => stage.press(app.view()),
                Act::Key(key) => {
                    stage.key(app.view(), *key, Modifiers::empty())
                }
                Act::Wait(millis) => stage.wait(app.view(), *millis),
            };
            for message in messages {
                let _ = app.update(message);
            }
        }
        let pixels = stage.draw(app.view());
        let path = directory.join(format!("kit-{}.png", shot.name));
        let (width, height) = (size.width as u32, size.height as u32);
        image::save_buffer(
            &path,
            &pixels,
            width,
            height,
            image::ColorType::Rgba8,
        )
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        println!("{}", path.display());
    }
}
