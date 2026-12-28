//! A small window in the colors of a palette, to choose it by.

use crate::color::mix;
use crate::paint::{outline, quad};
use crate::tokens::{Kit, tone};
use ferrex_design::palette::{Palette, Rgb};
use iced::advanced::widget::Tree;
use iced::advanced::{Layout, Renderer as _, Widget, layout, mouse, renderer};
use iced::{
    Color, Element, Length, Radians, Rectangle, Renderer, Size, Theme,
    gradient::Linear,
};

/// Shows what a palette makes of the app: the rail with a chosen page, a panel
/// with words and an amount, the leading button, and the picture behind all of
/// it.
///
/// It takes the width that it gets and is as high as `tall` says, in units.
pub fn sample(kit: &Kit, palette: Palette, tall: f32) -> Sample {
    Sample {
        kit: *kit,
        palette,
        tall,
    }
}

/// See [`sample`].
#[derive(Debug, Clone, Copy)]
pub struct Sample {
    kit: Kit,
    palette: Palette,
    tall: f32,
}

fn shown(Rgb([r, g, b]): Rgb) -> Color {
    Color::from_rgb8(r, g, b)
}

impl<Message> Widget<Message, Theme, Renderer> for Sample {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, self.kit.px(self.tall))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = crate::paint::whole(layout.bounds());
        if !bounds.intersects(viewport) {
            return;
        }
        let Self { kit, palette, .. } = self;
        let px = |units: f32| kit.px(units).max(1.0);
        // A piece of a rectangle, from its left upper corner.
        let piece = |of: Rectangle, x: f32, y: f32, width: f32, height: f32| {
            Rectangle {
                x: (of.x + x).round(),
                y: (of.y + y).round(),
                width: width.round().max(1.0),
                height,
            }
        };

        // Behind everything lies the picture, in the first two colors.
        let canvas = shown(palette.canvas);
        let [first, second] = [palette.first, palette.second].map(shown);
        let picture = Linear::new(Radians(1.9))
            .add_stop(0.0, mix(canvas, first, 0.42))
            .add_stop(0.55, mix(canvas, first, 0.12))
            .add_stop(1.0, mix(canvas, second, 0.42));
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                snap: true,
                ..renderer::Quad::default()
            },
            iced::Background::Gradient(picture.into()),
        );

        // The rail, with the second of its pages chosen.
        let rail = piece(bounds, 0.0, 0.0, bounds.width * 0.3, bounds.height);
        quad(renderer, rail, shown(palette.track));
        let step = bounds.height / 5.0;
        for page in 0..4_u8 {
            let top = step * (f32::from(page) + 0.5);
            let chosen = page == 1;
            if chosen {
                let row = piece(rail, 0.0, top, rail.width, step);
                quad(renderer, row, shown(palette.selected));
                let mark = piece(row, 0.0, 0.0, px(2.0), step);
                quad(renderer, mark, first);
            }
            let long = rail.width * [0.5, 0.6, 0.42, 0.55][usize::from(page)];
            let word =
                piece(rail, px(8.0), top + step / 2.0 - 1.0, long, px(2.0));
            let ink = if chosen { palette.text } else { palette.soft };
            quad(renderer, word, shown(ink));
        }

        // The panel, with a name, two lines, an amount and a button.
        let edge = px(7.0);
        let left = rail.width + edge;
        let panel = piece(
            bounds,
            left,
            edge * 1.6,
            bounds.width - left - edge,
            (bounds.height - 2.6 * edge).round(),
        );
        quad(renderer, panel, shown(palette.panel));
        outline(renderer, panel, 1.0, shown(palette.seam_strong));
        let inside = panel.shrink([px(6.0), px(7.0)]);
        let lines = [
            (0.0, 0.5, px(3.0), palette.text),
            (0.24, 0.86, px(2.0), palette.dim),
            (0.40, 0.62, px(2.0), palette.dim),
        ];
        for (down, long, tall, ink) in lines {
            let line = piece(
                inside,
                0.0,
                inside.height * down,
                inside.width * long,
                tall,
            );
            quad(renderer, line, shown(ink));
        }
        let high = px(9.0);
        let low = inside.height - high;
        let way = inside.width * 0.48;
        let middle = low + high / 2.0;
        let line = piece(inside, 0.0, middle - 1.0, way, px(2.0));
        quad(renderer, line, shown(palette.seam_strong));
        let done = piece(inside, 0.0, middle - 1.0, way * 0.6, px(2.0));
        quad(renderer, done, shown(palette.third));
        let block =
            piece(inside, way * 0.6, middle - px(3.0), px(3.0), px(6.0));
        quad(renderer, block, shown(palette.text));
        let wide = inside.width * 0.36;
        let button = piece(inside, inside.width - wide, low, wide, high);
        quad(renderer, button, second);
        let word =
            piece(button, wide * 0.22, high / 2.0 - 1.0, wide * 0.56, px(2.0));
        quad(renderer, word, canvas);

        outline(renderer, bounds, 1.0, tone::seam_strong());
    }
}

impl<'a, Message: 'a> From<Sample> for Element<'a, Message> {
    fn from(sample: Sample) -> Self {
        Self::new(sample)
    }
}
