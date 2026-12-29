//! What a surface draws: a tone, lines along its edges, a mark in the accent
//! and the shadow of a well. Its corners are square, unless it holds the
//! picture of a title or a person, see [`crate::picture::corner`].

use crate::color::{mix, veil};
pub use crate::mesh::stroke_path;
use crate::tokens::{Kit, tone};
use iced::advanced::{Renderer as _, renderer};
use iced::{
    Background, Border, Color, Radians, Rectangle, Renderer, Size, Vector,
    gradient,
};
use std::cell::Cell;
use std::f32::consts::{FRAC_PI_2, PI};

/// One side of a rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// The left edge.
    Left,
    /// The right edge.
    Right,
    /// The top edge.
    Top,
    /// The bottom edge.
    Bottom,
}

/// One-pixel lines along the edges of a surface, inside its bounds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Edges {
    /// The line on the left.
    pub left: Option<Color>,
    /// The line on the right.
    pub right: Option<Color>,
    /// The line on top.
    pub top: Option<Color>,
    /// The line below.
    pub bottom: Option<Color>,
}

impl Edges {
    /// No lines.
    pub const NONE: Self = Self {
        left: None,
        right: None,
        top: None,
        bottom: None,
    };

    /// A line all around.
    pub const fn all(color: Color) -> Self {
        Self {
            left: Some(color),
            right: Some(color),
            top: Some(color),
            bottom: Some(color),
        }
    }

    /// Adds a line on one side.
    #[must_use]
    pub const fn with(mut self, side: Side, color: Color) -> Self {
        match side {
            Side::Left => self.left = Some(color),
            Side::Right => self.right = Some(color),
            Side::Top => self.top = Some(color),
            Side::Bottom => self.bottom = Some(color),
        }
        self
    }

    /// One line on one side.
    pub const fn on(side: Side, color: Color) -> Self {
        Self::NONE.with(side, color)
    }
}

/// A line in the accent, or in the color of a warning, that marks a surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    /// Where it lies.
    pub side: Side,
    /// Its thickness in logical pixels.
    pub width: f32,
    /// Its color.
    pub color: Color,
    /// How much of the side it covers, from the left or the top.
    pub share: f32,
    /// The color of the rest of the side.
    pub track: Option<Color>,
}

impl Mark {
    /// A mark along a whole side.
    pub const fn new(side: Side, width: f32, color: Color) -> Self {
        Self {
            side,
            width,
            color,
            share: 1.0,
            track: None,
        }
    }

    /// Shows the whole length below a mark that covers a part of it.
    #[must_use]
    pub const fn track(self, color: Color) -> Self {
        Self {
            track: Some(color),
            ..self
        }
    }

    /// Covers only a part of the side, which turns the mark into progress.
    #[must_use]
    pub fn share(self, share: f32) -> Self {
        let share = if share.is_finite() { share } else { 0.0 };
        Self {
            share: share.clamp(0.0, 1.0),
            ..self
        }
    }

    fn draw(&self, renderer: &mut Renderer, bounds: Rectangle) {
        let mut strip = strip(bounds, self.side, self.width);
        if let Some(track) = self.track {
            quad(renderer, strip, track);
        }
        match self.side {
            Side::Left | Side::Right => strip.height *= self.share,
            Side::Top | Side::Bottom => strip.width *= self.share,
        }
        quad(renderer, strip, self.color);
    }
}

/// Everything a surface draws behind its content.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Paint {
    /// Its tone. Without one it shows what lies below.
    pub fill: Option<Color>,
    /// Its lines.
    pub edges: Edges,
    /// Its mark.
    pub mark: Option<Mark>,
    /// How far something has come, as a line along its lower edge.
    pub progress: Option<Mark>,
    /// Whether it is cut into the surface around it.
    pub sunk: bool,
    /// The color of text and signs that name none themselves.
    pub text: Option<Color>,
    /// How round it is, see [`crate::picture::corner`].
    pub corner: f32,
}

impl Paint {
    /// A tone without lines.
    pub fn fill(color: Color) -> Self {
        Self {
            fill: Some(color),
            ..Self::default()
        }
    }

    /// Nothing at all.
    pub fn none() -> Self {
        Self::default()
    }

    /// A well: an input, a track, empty artwork.
    pub fn well() -> Self {
        Self {
            sunk: true,
            ..Self::fill(tone::well())
        }
    }

    /// Adds lines.
    #[must_use]
    pub fn edges(self, edges: Edges) -> Self {
        Self { edges, ..self }
    }

    /// Adds a line on one side.
    #[must_use]
    pub fn edge(self, side: Side, color: Color) -> Self {
        let edges = self.edges.with(side, color);
        Self { edges, ..self }
    }

    /// Adds a mark.
    #[must_use]
    pub fn mark(self, mark: Option<Mark>) -> Self {
        Self { mark, ..self }
    }

    /// Adds progress.
    #[must_use]
    pub fn progress(self, progress: Option<Mark>) -> Self {
        Self { progress, ..self }
    }

    /// Sets the color of text that names none itself.
    #[must_use]
    pub fn text(self, color: Color) -> Self {
        Self {
            text: Some(color),
            ..self
        }
    }

    /// Gives it the corners of a cover, see [`crate::picture::corner`].
    #[must_use]
    pub fn round(self, corner: f32) -> Self {
        Self { corner, ..self }
    }

    pub(crate) fn draw(&self, renderer: &mut Renderer, bounds: Rectangle) {
        if self.corner > 0.0 {
            return self.draw_round(renderer, bounds);
        }
        if let Some(color) = self.fill {
            quad(renderer, bounds, color);
        }
        if self.sunk {
            sink(renderer, bounds);
        }
        let Edges {
            left,
            right,
            top,
            bottom,
        } = self.edges;
        for (side, color) in [
            (Side::Left, left),
            (Side::Right, right),
            (Side::Top, top),
            (Side::Bottom, bottom),
        ] {
            if let Some(color) = color {
                quad(renderer, strip(bounds, side, 1.0), color);
            }
        }
        for mark in [self.progress, self.mark].into_iter().flatten() {
            mark.draw(renderer, bounds);
        }
    }

    /// One shape with a line all around. Strips along its sides, which make
    /// up the lines, marks and shadows of a square surface, would stick out
    /// of its corners.
    fn draw_round(&self, renderer: &mut Renderer, bounds: Rectangle) {
        let line = self.edges.top;
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: Border {
                    color: line.unwrap_or(Color::TRANSPARENT),
                    width: if line.is_some() { 1.0 } else { 0.0 },
                    radius: self.corner.into(),
                },
                snap: true,
                ..renderer::Quad::default()
            },
            self.fill.unwrap_or(Color::TRANSPARENT),
        );
    }
}

/// The tone behind marked text, dark enough for that text with any accent.
pub(crate) fn selection(kit: &Kit) -> Color {
    mix(tone::well(), kit.mark(), 0.34)
}

/// A square of one color on whole pixels.
pub(crate) fn quad(renderer: &mut Renderer, bounds: Rectangle, color: Color) {
    if bounds.width <= 0.0 || bounds.height <= 0.0 || color.a <= 0.0 {
        return;
    }
    renderer.fill_quad(
        renderer::Quad {
            bounds,
            snap: true,
            ..renderer::Quad::default()
        },
        color,
    );
}

/// A line around a rectangle, inside its bounds.
pub(crate) fn outline(
    renderer: &mut Renderer,
    bounds: Rectangle,
    width: f32,
    color: Color,
) {
    outline_round(renderer, bounds, width, color, 0.0);
}

/// The same around a cover, whose corners it follows.
pub(crate) fn outline_round(
    renderer: &mut Renderer,
    bounds: Rectangle,
    width: f32,
    color: Color,
    corner: f32,
) {
    renderer.fill_quad(
        renderer::Quad {
            bounds,
            border: Border {
                color,
                width,
                radius: corner.into(),
            },
            snap: true,
            ..renderer::Quad::default()
        },
        Color::TRANSPARENT,
    );
}

/// The part of a rectangle along one of its sides.
pub(crate) fn strip(bounds: Rectangle, side: Side, width: f32) -> Rectangle {
    let Rectangle {
        x,
        y,
        width: across,
        height: down,
    } = bounds;
    match side {
        Side::Left => Rectangle { width, ..bounds },
        Side::Right => Rectangle {
            x: x + across - width,
            width,
            ..bounds
        },
        Side::Top => Rectangle {
            height: width,
            ..bounds
        },
        Side::Bottom => Rectangle {
            y: y + down - width,
            height: width,
            ..bounds
        },
    }
}

/// Where the keyboard is. The line is drawn inside the bounds, because square
/// neighbours touch, and a dark line within it keeps it visible on any fill.
pub(crate) fn ring(renderer: &mut Renderer, bounds: Rectangle, kit: &Kit) {
    ring_round(renderer, bounds, kit, 0.0);
}

/// The same around a cover, whose corners it follows.
pub(crate) fn ring_round(
    renderer: &mut Renderer,
    bounds: Rectangle,
    kit: &Kit,
    corner: f32,
) {
    let width = kit.px(2.0);
    outline_round(renderer, bounds, width, kit.mark(), corner);
    let (bounds, corner) = (bounds.shrink(width), (corner - width).max(0.0));
    outline_round(renderer, bounds, 1.0, tone::canvas(), corner);
}

/// The shadow that falls into a well, strongest below its upper edge.
fn sink(renderer: &mut Renderer, bounds: Rectangle) {
    let top = strip(bounds, Side::Top, 8.0_f32.min(bounds.height));
    shade(renderer, top, Side::Top, 0.45, 2.0, 2.5);
    let depth = 5.0_f32.min(bounds.width / 2.0);
    for side in [Side::Left, Side::Right] {
        shade(renderer, strip(bounds, side, depth), side, 0.45, 0.0, 2.5);
    }
}

/// The shadow a raised surface casts on what lies beside it.
///
/// `side` is the side of the raised surface that faces its neighbour. The
/// shadow starts there and fades away from it.
pub(crate) fn cast(renderer: &mut Renderer, raised: Rectangle, side: Side) {
    const REACH: f32 = 42.0;
    let (bounds, from) = match side {
        Side::Left => (
            Rectangle {
                x: raised.x - REACH,
                width: REACH,
                ..raised
            },
            Side::Right,
        ),
        Side::Right => (
            Rectangle {
                x: raised.x + raised.width,
                width: REACH,
                ..raised
            },
            Side::Left,
        ),
        Side::Top => (
            Rectangle {
                y: raised.y - REACH,
                height: REACH,
                ..raised
            },
            Side::Bottom,
        ),
        Side::Bottom => (
            Rectangle {
                y: raised.y + raised.height,
                height: REACH,
                ..raised
            },
            Side::Top,
        ),
    };
    shade(renderer, bounds, from, 0.38, 14.0, 14.0);
}

/// A shadow that has yet to fall: the raised pane it belongs to, the side of
/// it that faces its neighbour, and where the shadow can be seen.
pub(crate) type Shadow = (Rectangle, Side, Rectangle);

thread_local! {
    static WAITING: Cell<Option<Shadow>> = const { Cell::new(None) };
}

/// Draws a page and then the shadow of the raised pane beside it.
///
/// A bar on that page may be raised as well and has to lie above the shadow,
/// however deep inside the page it is. So the shadow waits, and such a bar
/// calls [`let_fall`] right before it draws itself.
pub(crate) fn beside_raised(
    renderer: &mut Renderer,
    shadow: Shadow,
    page: impl FnOnce(&mut Renderer),
) {
    let outer = WAITING.replace(Some(shadow));
    page(renderer);
    let_fall(renderer);
    WAITING.set(outer);
}

/// Draws the shadow that waits, if there is one.
pub(crate) fn let_fall(renderer: &mut Renderer) {
    if let Some((raised, side, clip)) = WAITING.take() {
        renderer.with_layer(clip, |renderer| cast(renderer, raised, side));
    }
}

/// Black that fades across `bounds`, starting at one side.
///
/// Iced's own shadows spread to all sides and are even near the edge. This one
/// has the profile of a blurred box in a browser: `offset` is how far it is
/// pushed out and `blur` the spread of its edge.
fn shade(
    renderer: &mut Renderer,
    bounds: Rectangle,
    from: Side,
    strength: f32,
    offset: f32,
    blur: f32,
) {
    let (angle, length) = match from {
        Side::Top => (PI, bounds.height),
        Side::Bottom => (0.0, bounds.height),
        Side::Left => (FRAC_PI_2, bounds.width),
        Side::Right => (3.0 * FRAC_PI_2, bounds.width),
    };
    if length <= 0.0 {
        return;
    }
    let mut fade = gradient::Linear::new(Radians(angle));
    for stop in 0..8_u8 {
        let share = f32::from(stop) / 7.0;
        let distance = (share * length - offset) / blur;
        // The logistic curve stays within 1% of the normal distribution.
        let covered = 1.0 / (1.0 + (1.702 * distance).exp());
        // Fade out completely at the end instead of stopping short.
        let amount = strength * covered * (1.0 - share.powi(6));
        let color = veil(tone::panel(), Color::BLACK, amount);
        fade = fade.add_stop(share, color);
    }
    renderer.fill_quad(
        renderer::Quad {
            bounds,
            snap: true,
            ..renderer::Quad::default()
        },
        Background::from(fade),
    );
}

/// A shadow all around something that floats: a dialog, a menu, a hint.
pub(crate) fn float(renderer: &mut Renderer, bounds: Rectangle, height: f32) {
    // A wide soft one for the distance and a tight one for the edge.
    for (alpha, drop, blur) in
        [(0.75, height, height * 2.4), (0.6, 1.0, height * 0.5)]
    {
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                shadow: iced::Shadow {
                    color: Color {
                        a: alpha,
                        ..Color::BLACK
                    },
                    offset: Vector::new(0.0, drop),
                    blur_radius: blur,
                },
                snap: true,
                ..renderer::Quad::default()
            },
            tone::canvas(),
        );
    }
}

/// A rectangle on whole pixels.
pub(crate) fn whole(bounds: Rectangle) -> Rectangle {
    let (x, y) = (bounds.x.round(), bounds.y.round());
    Rectangle::new(
        iced::Point::new(x, y),
        Size::new(
            (bounds.x + bounds.width).round() - x,
            (bounds.y + bounds.height).round() - y,
        ),
    )
}
