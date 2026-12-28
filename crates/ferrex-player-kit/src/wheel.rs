//! A color wheel that shows the seed of a palette and what goes with it.

use crate::mesh::Shape;
use crate::paint;
use crate::press::Focus;
use crate::tokens::{Kit, tone};
use ferrex_design::palette::{Colors, Palette, Rgb, Seed};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, renderer,
};
use iced::keyboard::{self, Key, key::Named};
use iced::{
    Color, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme,
    Vector, touch,
};
use std::cell::RefCell;
use std::f32::consts::TAU;

/// All hues around, gray in the middle and strong at the edge, as light as the
/// seed is.
///
/// A handle marks the place of each color of the palette. Whichever one is
/// dragged, the others turn along with it, so that they stay a set. A press
/// beside them brings the first one there.
///
/// The arrow keys turn all of them and make them stronger or weaker, together
/// with Shift by ten steps.
pub fn wheel<'a, Message: 'a>(
    kit: &Kit,
    colors: Colors,
    on_change: impl Fn(Colors) -> Message + 'a,
) -> Wheel<'a, Message> {
    Wheel {
        kit: *kit,
        colors: colors.valid(),
        on_change: Box::new(on_change),
        on_release: None,
        id: None,
        side: 232.0,
    }
}

/// See [`wheel`].
pub struct Wheel<'a, Message> {
    kit: Kit,
    colors: Colors,
    on_change: Box<dyn Fn(Colors) -> Message + 'a>,
    on_release: Option<Message>,
    id: Option<Id>,
    side: f32,
}

crate::opaque_debug!(Wheel);

/// The first handle and the others, from the middle to the edge, in units.
const HANDLES: [f32; 3] = [11.0, 8.5, 8.5];
/// How far from the middle of a handle a press still takes it, in units.
const REACH: f32 = 15.0;
/// How many colors the disc is made of, around and from the middle outwards.
const SPOKES: usize = 96;
const RINGS: usize = 12;

impl<Message> Wheel<'_, Message> {
    /// Sends a message once new colors are settled, after a drag or a key.
    #[must_use]
    pub fn on_release(self, message: Message) -> Self {
        Self {
            on_release: Some(message),
            ..self
        }
    }

    /// Names it, so that the keyboard can be sent here.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            id: Some(id.into()),
            ..self
        }
    }

    /// How wide and high it is, in units.
    #[must_use]
    pub fn side(self, side: f32) -> Self {
        Self { side, ..self }
    }

    /// The middle of the disc and how far it goes. Around it stays room for a
    /// handle at its edge.
    fn disc(&self, bounds: Rectangle) -> (Point, f32) {
        let side = bounds.width.min(bounds.height);
        let room = self.kit.px(HANDLES[0]) + 3.0;
        (bounds.center(), (side / 2.0 - room).max(1.0))
    }

    /// Where the handles lie, the first one first.
    fn handles(&self, bounds: Rectangle) -> [Point; 3] {
        let (middle, radius) = self.disc(bounds);
        self.colors.places().map(|place| {
            let away = radius * place.strength / 100.0;
            on_circle(middle, away, place.hue)
        })
    }

    /// The handle below the pointer. Where several lie on each other it is the
    /// first of them.
    fn handle_at(&self, at: Point, bounds: Rectangle) -> Option<usize> {
        let reach = self.kit.px(REACH);
        let handles = self.handles(bounds);
        let far = |index: &usize| handles[*index].distance(at);
        (0..handles.len())
            .filter(|index| far(index) <= reach)
            // Of equal ones it keeps the first.
            .min_by(|a, b| far(a).total_cmp(&far(b)))
    }

    /// The colors with one handle brought to a point.
    fn with(&self, index: usize, at: Point, bounds: Rectangle) -> Colors {
        let (middle, radius) = self.disc(bounds);
        let away = at - middle;
        let far = away.x.hypot(away.y);
        // In the very middle there is no direction, so it stays.
        let hue = if far < 0.5 {
            self.colors.places()[index].hue
        } else {
            away.x.atan2(-away.y).to_degrees()
        };
        let [second, third] = self.colors.pairing.turns();
        let turn = [0.0, second, third][index];
        self.placed(hue - turn, 100.0 * far / radius)
    }

    /// The colors with the seed at another place, to a tenth.
    fn placed(&self, hue: f32, strength: f32) -> Colors {
        let tenth = |amount: f32| (10.0 * amount).round() / 10.0;
        let seed = Seed {
            hue: tenth(hue.rem_euclid(360.0)),
            strength: tenth(strength.clamp(0.0, 100.0)),
            ..self.colors.seed
        };
        Colors {
            seed,
            ..self.colors
        }
        .valid()
    }

    /// The colors after a key.
    fn after(&self, key: Named, far: bool) -> Option<Colors> {
        let step = if far { 10.0 } else { 1.0 };
        let Seed { hue, strength, .. } = self.colors.seed;
        Some(match key {
            Named::ArrowRight => self.placed(hue + step, strength),
            Named::ArrowLeft => self.placed(hue - step, strength),
            Named::ArrowUp => self.placed(hue, strength + step),
            Named::ArrowDown => self.placed(hue, strength - step),
            _ => return None,
        })
    }
}

/// A point around the middle, clockwise from the top.
fn on_circle(middle: Point, away: f32, degrees: f32) -> Point {
    let (sin, cos) = degrees.to_radians().sin_cos();
    Point::new(middle.x + away * sin, middle.y - away * cos)
}

fn shown(Rgb([r, g, b]): Rgb) -> Color {
    Color::from_rgb8(r, g, b)
}

/// The colors of the disc, from the middle outwards and clockwise from the top.
fn disc_colors(light: f32) -> Vec<Color> {
    let mut colors = Vec::with_capacity((RINGS + 1) * SPOKES);
    for ring in 0..=RINGS {
        for spoke in 0..SPOKES {
            let seed = Seed {
                hue: 360.0 * spoke as f32 / SPOKES as f32,
                strength: 100.0 * ring as f32 / RINGS as f32,
                light,
            };
            colors.push(shown(seed.color()));
        }
    }
    colors
}

/// A handle that is held.
#[derive(Clone, Copy)]
struct Drag {
    index: usize,
    /// From the pointer to the middle of the handle.
    offset: Vector,
    /// The colors before it, and the last ones that it sent.
    before: Colors,
    last: Colors,
}

#[derive(Default)]
struct State {
    focus: Focus,
    hovered: Option<usize>,
    drag: Option<Drag>,
    /// The disc for one lightness. It takes a moment to work out.
    disc: RefCell<Option<(u32, Vec<Color>)>>,
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for Wheel<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let most = limits.max();
        let side = self.kit.px(self.side).min(most.width).min(most.height);
        layout::Node::new(Size::new(side, side))
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<State>();
        if state.focus.stops(true) {
            let bounds = layout.bounds();
            operation.focusable(self.id.as_ref(), bounds, &mut state.focus);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        let (middle, radius) = self.disc(bounds);
        // The corners of the square around the disc are not part of it.
        let over = cursor.position_over(bounds).filter(|at| {
            viewport.contains(*at)
                && at.distance(middle) <= radius + self.kit.px(HANDLES[0])
        });
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                let at = over.filter(|_| !shell.is_event_captured());
                if state.focus.press(at.is_some()) {
                    shell.request_redraw();
                }
                let Some(at) = at else { return };
                shell.capture_event();
                shell.request_redraw();
                let before = self.colors;
                // Taking hold of a handle does not move it.
                let (index, offset, last) = match self.handle_at(at, bounds) {
                    Some(index) => {
                        let offset = self.handles(bounds)[index] - at;
                        (index, offset, before)
                    }
                    None => (0, Vector::ZERO, self.with(0, at, bounds)),
                };
                state.drag = Some(Drag {
                    index,
                    offset,
                    before,
                    last,
                });
                if last != before {
                    shell.publish((self.on_change)(last));
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. })
            | Event::Touch(touch::Event::FingerMoved { .. }) => {
                if let Some(drag) = &mut state.drag
                    && let Some(at) = cursor.land().position()
                {
                    let to = self.with(drag.index, at + drag.offset, bounds);
                    if to != drag.last {
                        drag.last = to;
                        shell.publish((self.on_change)(to));
                    }
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(
                touch::Event::FingerLifted { .. }
                | touch::Event::FingerLost { .. },
            ) => {
                if let Some(drag) = state.drag.take() {
                    if drag.last != drag.before {
                        self.release(shell);
                    }
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(key),
                modifiers,
                ..
            }) if !shell.is_event_captured() => {
                if *key == Named::Escape
                    && let Some(drag) = state.drag.take()
                {
                    if drag.last != drag.before {
                        shell.publish((self.on_change)(drag.before));
                    }
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
                if state.focus == Focus::None {
                    return;
                }
                if state.focus.key() {
                    shell.request_redraw();
                }
                let other =
                    modifiers.control() || modifiers.alt() || modifiers.logo();
                if !other
                    && let Some(colors) = self.after(*key, modifiers.shift())
                {
                    if colors != self.colors {
                        shell.publish((self.on_change)(colors));
                        self.release(shell);
                    }
                    shell.capture_event();
                }
            }
            _ => {}
        }
        let hovered = match &state.drag {
            Some(drag) => Some(drag.index),
            None => over.and_then(|at| self.handle_at(at, bounds)),
        };
        if state.hovered != hovered {
            state.hovered = hovered;
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State>();
        let (middle, radius) = self.disc(layout.bounds());
        let inside = |at: Point| at.distance(middle) <= radius;
        if state.drag.is_some() {
            mouse::Interaction::Grabbing
        } else if state.hovered.is_some() {
            mouse::Interaction::Grab
        } else if cursor.position_over(*viewport).is_some_and(inside) {
            mouse::Interaction::Crosshair
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let kit = &self.kit;
        let state = tree.state.downcast_ref::<State>();
        let (middle, radius) = self.disc(bounds);
        let light = self.colors.seed.light;

        let mut shape = Shape::default();
        let mut disc = state.disc.borrow_mut();
        let known = disc.as_ref().is_some_and(|(at, _)| *at == light.to_bits());
        if !known {
            *disc = Some((light.to_bits(), disc_colors(light)));
        }
        if let Some((_, colors)) = &*disc {
            shape.disc(middle, radius, colors, SPOKES);
        }

        // The way from the middle to each handle shows how they are paired.
        // On a light wheel it is dark and on a dark one light.
        let handles = self.handles(bounds);
        let way = if light > 55.0 {
            tone::canvas()
        } else {
            Color::WHITE
        };
        let palette = Palette::from(self.colors);
        let colors = [palette.first, palette.second, palette.third].map(shown);
        let places = self.colors.places();
        let apart = |index: usize| {
            places[..index].iter().all(|place| *place != places[index])
        };
        // The first one lies on top.
        let drawn = || (0..handles.len()).rev().filter(|index| apart(*index));
        for index in drawn() {
            let line = [middle, handles[index]];
            shape.line(&line, kit.px(1.5), way.scale_alpha(0.55));
        }
        for index in drawn() {
            let more = match &state.drag {
                Some(drag) if drag.index == index => 3.0,
                _ if state.hovered == Some(index) => 2.0,
                _ => 0.0,
            };
            let size = kit.px(HANDLES[index]) + more;
            let edge = kit.px(2.5);
            // A dark line and a light one, so one of them stands out anywhere.
            shape.circle(handles[index], size + 1.0, tone::canvas());
            shape.circle(handles[index], size, Color::WHITE);
            shape.circle(handles[index], size - edge, colors[index]);
        }
        shape.draw(renderer, clip);

        if state.focus == Focus::Shown {
            renderer.with_layer(*viewport, |renderer| {
                paint::ring(renderer, bounds, kit);
            });
        }
    }
}

impl<Message: Clone> Wheel<'_, Message> {
    fn release(&self, shell: &mut Shell<'_, Message>) {
        if let Some(message) = &self.on_release {
            shell.publish(message.clone());
        }
    }
}

impl<'a, Message: Clone + 'a> From<Wheel<'a, Message>>
    for Element<'a, Message>
{
    fn from(wheel: Wheel<'a, Message>) -> Self {
        Self::new(wheel)
    }
}

impl Shape {
    /// A disc of colors that run into each other, `spokes` around for each step
    /// from its middle to its edge.
    fn disc(
        &mut self,
        middle: Point,
        radius: f32,
        colors: &[Color],
        spokes: usize,
    ) {
        let rings = colors.len() / spokes;
        let solid = radius - 0.5;
        let point = |away: f32, spoke: usize| {
            on_circle(middle, away, 360.0 * spoke as f32 / spokes as f32)
        };
        let mut before: Option<Vec<u32>> = None;
        for (index, ring) in colors.chunks(spokes).enumerate() {
            let away = solid * index as f32 / (rings - 1) as f32;
            let row: Vec<u32> = ring
                .iter()
                .enumerate()
                .map(|(spoke, color)| self.vertex(point(away, spoke), *color))
                .collect();
            if let Some(before) = before {
                self.belt(&before, &row);
            }
            before = Some(row);
        }
        let (Some(before), Some(edge)) = (before, colors.chunks(spokes).last())
        else {
            return;
        };
        let gone: Vec<u32> = edge
            .iter()
            .enumerate()
            .map(|(spoke, color)| {
                let color = Color { a: 0.0, ..*color };
                self.vertex(point(radius + 0.5, spoke), color)
            })
            .collect();
        self.belt(&before, &gone);
    }

    /// The surface between two closed lines of as many points.
    fn belt(&mut self, inside: &[u32], outside: &[u32]) {
        for index in 0..inside.len() {
            let next = (index + 1) % inside.len();
            self.span(
                [inside[index], inside[next]],
                [outside[index], outside[next]],
            );
        }
    }

    fn circle(&mut self, middle: Point, radius: f32, color: Color) {
        const CORNERS: usize = 40;
        // Against the clock, as `fill` wants them.
        let corners: [Point; CORNERS] = std::array::from_fn(|index| {
            let (sin, cos) = (TAU * index as f32 / CORNERS as f32).sin_cos();
            Point::new(middle.x + radius * sin, middle.y + radius * cos)
        });
        self.fill(&corners, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_design::palette::Pairing;

    const BOUNDS: Rectangle = Rectangle {
        x: 40.0,
        y: 10.0,
        width: 232.0,
        height: 232.0,
    };

    fn paired(pairing: Pairing) -> Wheel<'static, Colors> {
        let colors = Colors {
            pairing,
            ..Colors::default()
        };
        wheel(&Kit::new(1.0), colors, |colors| colors)
    }

    #[test]
    fn a_press_on_a_handle_finds_it_and_changes_nothing() {
        for pairing in Pairing::ALL {
            let wheel = paired(pairing);
            let handles = wheel.handles(BOUNDS);
            for (index, at) in handles.into_iter().enumerate() {
                let found = wheel.handle_at(at, BOUNDS).unwrap();
                // Of those that lie on each other it is the first.
                assert!(found <= index && handles[found].distance(at) < 0.01);
                let same = wheel.with(found, at, BOUNDS);
                let seed = wheel.colors.seed;
                assert!((same.seed.hue - seed.hue).abs() < 0.11);
                assert!((same.seed.strength - seed.strength).abs() < 0.11);
                assert_eq!(same.seed.light, seed.light);
                assert_eq!(same.pairing, pairing);
            }
        }
    }

    #[test]
    fn whichever_handle_is_dragged_the_others_turn_along() {
        for pairing in Pairing::ALL {
            let wheel = paired(pairing);
            let (middle, radius) = wheel.disc(BOUNDS);
            for index in 0..3 {
                for (degrees, away) in [(10.0, 0.4), (200.0, 0.9)] {
                    let to = on_circle(middle, away * radius, degrees);
                    let colors = wheel.with(index, to, BOUNDS);
                    let moved = super::wheel(&wheel.kit, colors, |new| new);
                    let there = moved.handles(BOUNDS);
                    assert!(there[index].distance(to) < 0.6, "{pairing:?}");
                    for (is, was) in there.iter().zip(wheel.handles(BOUNDS)) {
                        // All of them are as far from the middle.
                        let far = is.distance(middle) - to.distance(middle);
                        assert!(far.abs() < 0.6 && is.distance(was) > 1.0);
                    }
                }
            }
        }
    }

    #[test]
    fn a_handle_stops_at_the_edge_and_keeps_its_hue_in_the_middle() {
        let wheel = paired(Pairing::Opposite);
        let far = wheel.with(0, Point::new(900.0, 126.0), BOUNDS);
        assert_eq!(far.seed.strength, 100.0);
        assert!((far.seed.hue - 90.0).abs() < 0.2);
        let gray = wheel.with(0, BOUNDS.center(), BOUNDS);
        assert_eq!(gray.seed.strength, 0.0);
        assert_eq!(gray.seed.hue, wheel.colors.seed.hue);
    }

    #[test]
    fn the_keyboard_turns_the_wheel_and_moves_to_its_edge() {
        let wheel = paired(Pairing::Split);
        let Seed { hue, strength, .. } = wheel.colors.seed;
        let seed = |key, far| wheel.after(key, far).unwrap().seed;
        assert_eq!(seed(Named::ArrowRight, false).hue, hue + 1.0);
        assert_eq!(seed(Named::ArrowLeft, true).hue, hue - 10.0);
        let stronger = seed(Named::ArrowUp, true).strength;
        assert!((stronger - strength - 10.0).abs() < 0.06);
        assert!(seed(Named::ArrowDown, false).strength < strength);
        assert_eq!(wheel.after(Named::Tab, false), None);
    }

    #[test]
    fn the_disc_is_gray_in_the_middle_and_strong_up_to_its_edge() {
        let colors = disc_colors(78.0);
        assert_eq!(colors.len(), (RINGS + 1) * SPOKES);
        // From the weakest to the strongest part of a color.
        let strength = |color: &Color| {
            let [r, g, b, _] = color.into_rgba8();
            r.max(g).max(b) - r.min(g).min(b)
        };
        assert!(colors[..SPOKES].iter().all(|gray| strength(gray) <= 1));
        let edge = &colors[RINGS * SPOKES..];
        assert!(edge.iter().all(|color| strength(color) > 70));

        let middle = Point::new(50.0, 60.0);
        let mut disc = Shape::default();
        disc.disc(middle, 100.0, &colors, SPOKES);
        let far = |shown: bool| {
            let corners = disc.corners();
            let corners = corners.filter(|(_, seen)| (*seen > 0.0) == shown);
            corners.fold(0.0, |far: f32, (at, _)| far.max(at.distance(middle)))
        };
        assert!((far(true) - 99.5).abs() < 0.01);
        assert!((far(false) - 100.5).abs() < 0.01);
    }
}
