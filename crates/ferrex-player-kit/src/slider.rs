//! An amount that is set by sliding.

use crate::color::mix;
use crate::paint::{self, outline, quad};
use crate::press::Focus;
use crate::tokens::{Ink, Kit, height, tone};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, renderer,
};
use iced::keyboard::{self, Key, key::Named};
use iced::{
    Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, touch,
};
use std::ops::RangeInclusive;

/// An amount between two ends, set by sliding a block along a rail.
///
/// The arrow keys move it by a step and, together with Shift, by ten. Home and
/// End lead to the ends. Write the amount beside it, as it only shows where it
/// lies.
pub fn slider<'a, Message: 'a>(
    kit: &Kit,
    range: RangeInclusive<f32>,
    amount: f32,
    on_change: impl Fn(f32) -> Message + 'a,
) -> Slider<'a, Message> {
    Slider {
        kit: *kit,
        range,
        amount,
        step: 1.0,
        rest: None,
        on_change: Box::new(on_change),
        on_release: None,
        shows: None,
        id: None,
        width: Length::Fill,
        mirrored: false,
        disabled: false,
    }
}

/// See [`slider`].
pub struct Slider<'a, Message> {
    kit: Kit,
    range: RangeInclusive<f32>,
    amount: f32,
    step: f32,
    rest: Option<f32>,
    on_change: Box<dyn Fn(f32) -> Message + 'a>,
    on_release: Option<Message>,
    shows: Option<Box<dyn Fn(f32) -> Color + 'a>>,
    id: Option<Id>,
    width: Length,
    mirrored: bool,
    disabled: bool,
}

crate::opaque_debug!(Slider);

impl<'a, Message> Slider<'a, Message> {
    /// The smallest difference between two amounts. By default it is one.
    #[must_use]
    pub fn step(self, step: f32) -> Self {
        Self { step, ..self }
    }

    /// The usual amount. The rail marks it, and a double press returns to it.
    #[must_use]
    pub fn rest(self, amount: f32) -> Self {
        Self {
            rest: Some(amount),
            ..self
        }
    }

    /// Sends a message once a new amount is settled, after a slide or a key.
    #[must_use]
    pub fn on_release(self, message: Message) -> Self {
        Self {
            on_release: Some(message),
            ..self
        }
    }

    /// Paints the rail with the color that each amount stands for.
    #[must_use]
    pub fn shows(self, color: impl Fn(f32) -> Color + 'a) -> Self {
        Self {
            shows: Some(Box::new(color)),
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

    /// Its width. By default it takes all there is.
    #[must_use]
    pub fn width(self, width: impl Into<Length>) -> Self {
        Self {
            width: width.into(),
            ..self
        }
    }

    /// Lets the amount grow from the right end to the left, for the left one
    /// of two that belong together.
    #[must_use]
    pub fn mirrored(self) -> Self {
        Self {
            mirrored: true,
            ..self
        }
    }

    /// Shows the amount but does not let it be changed.
    #[must_use]
    pub fn disabled(self, disabled: bool) -> Self {
        Self { disabled, ..self }
    }

    /// The nearest amount that can be set.
    fn settled(&self, amount: f32) -> f32 {
        let (start, end) = (*self.range.start(), *self.range.end());
        if !amount.is_finite() || end <= start {
            return start;
        }
        let steps = (amount - start) / self.step;
        let amount = if self.step > 0.0 {
            start + steps.round() * self.step
        } else {
            amount
        };
        amount.clamp(start, end)
    }

    /// How far along the rail an amount lies, from 0 at its left end to 1.
    fn share(&self, amount: f32) -> f32 {
        let (start, end) = (*self.range.start(), *self.range.end());
        let share = if !amount.is_finite() || end <= start {
            0.0
        } else {
            ((amount - start) / (end - start)).clamp(0.0, 1.0)
        };
        if self.mirrored { 1.0 - share } else { share }
    }

    /// The block. Its middle runs from half its width after the left edge to
    /// half its width before the right one.
    fn block(&self, bounds: Rectangle) -> Rectangle {
        let size = Size::new(self.kit.px(10.0), self.kit.px(22.0));
        let way = (bounds.width - size.width).max(0.0);
        Rectangle {
            x: (bounds.x + way * self.share(self.amount)).round(),
            y: (bounds.center_y() - size.height / 2.0).round(),
            width: size.width,
            height: size.height,
        }
    }

    /// The amount under the pointer.
    fn at(&self, x: f32, bounds: Rectangle) -> f32 {
        let block = self.kit.px(10.0);
        let way = (bounds.width - block).max(1.0);
        let share = (x - bounds.x - block / 2.0) / way;
        let share = if self.mirrored { 1.0 - share } else { share };
        let (start, end) = (*self.range.start(), *self.range.end());
        self.settled(start + share.clamp(0.0, 1.0) * (end - start))
    }

    /// The amount after a key.
    fn after(&self, key: Named, far: bool) -> Option<f32> {
        let step = if far { self.step * 10.0 } else { self.step };
        let right = if self.mirrored { -step } else { step };
        Some(self.settled(match key {
            Named::ArrowUp => self.amount + step,
            Named::ArrowDown => self.amount - step,
            Named::ArrowRight => self.amount + right,
            Named::ArrowLeft => self.amount - right,
            Named::Home => *self.range.start(),
            Named::End => *self.range.end(),
            _ => return None,
        }))
    }
}

#[derive(Default)]
struct State {
    focus: Focus,
    hovered: bool,
    /// The amount before a slide and the last one that it sent.
    slide: Option<(f32, f32)>,
    click: Option<mouse::Click>,
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for Slider<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Shrink)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, self.width, self.kit.px(height::CONTROL))
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<State>();
        if state.focus.stops(!self.disabled) {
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
        if self.disabled {
            let mut focus = state.focus;
            if matches!(
                event,
                Event::Mouse(mouse::Event::ButtonPressed(_))
                    | Event::Touch(touch::Event::FingerPressed { .. })
            ) {
                focus.press(false);
            }
            *state = State {
                focus,
                ..State::default()
            };
            return;
        }
        let over = cursor
            .position_over(bounds)
            .is_some_and(|at| viewport.contains(at));
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                let at = cursor
                    .position()
                    .filter(|_| over && !shell.is_event_captured());
                if state.focus.press(at.is_some()) {
                    shell.request_redraw();
                }
                let Some(at) = at else { return };
                let click =
                    mouse::Click::new(at, mouse::Button::Left, state.click);
                state.click = Some(click);
                shell.capture_event();
                shell.request_redraw();
                if click.kind() == mouse::click::Kind::Double
                    && let Some(rest) = self.rest
                {
                    state.slide = None;
                    self.settle(shell, rest);
                    return;
                }
                let amount = self.at(at.x, bounds);
                state.slide = Some((self.amount, amount));
                if amount != self.amount {
                    shell.publish((self.on_change)(amount));
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. })
            | Event::Touch(touch::Event::FingerMoved { .. }) => {
                if let Some((before, last)) = state.slide
                    && let Some(at) = cursor.land().position()
                {
                    let amount = self.at(at.x, bounds);
                    if amount != last {
                        state.slide = Some((before, amount));
                        shell.publish((self.on_change)(amount));
                    }
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(
                touch::Event::FingerLifted { .. }
                | touch::Event::FingerLost { .. },
            ) => {
                if let Some((before, last)) = state.slide.take() {
                    if before != last {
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
                    && let Some((before, last)) = state.slide.take()
                {
                    if before != last {
                        shell.publish((self.on_change)(before));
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
                    && let Some(amount) = self.after(*key, modifiers.shift())
                {
                    self.settle(shell, amount);
                    shell.capture_event();
                }
            }
            _ => {}
        }
        let hovered = over || state.slide.is_some();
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
        let sliding = tree.state.downcast_ref::<State>().slide.is_some();
        let over = cursor
            .position_over(layout.bounds())
            .is_some_and(|at| viewport.contains(at));
        if sliding || (over && !self.disabled) {
            mouse::Interaction::ResizingHorizontally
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
        let kit = &self.kit;
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<State>();
        let block = self.block(bounds);
        let dim = |color: Color| {
            if self.disabled {
                mix(tone::panel(), color, 0.45)
            } else {
                color
            }
        };
        let rail = |units: f32| {
            let tall = kit.px(units);
            Rectangle {
                x: bounds.x + block.width / 2.0,
                y: (bounds.center_y() - tall / 2.0).round(),
                width: (bounds.width - block.width).max(0.0),
                height: tall,
            }
        };
        if let Some(rest) = self.rest {
            let line = rail(16.0);
            let mark = Rectangle {
                x: (line.x + line.width * self.share(rest) - 1.0).round(),
                width: 2.0,
                ..line
            };
            quad(renderer, mark, dim(kit.ink(Ink::Dim)));
        }
        if let Some(shows) = &self.shows {
            let line = rail(12.0);
            let count = (line.width / kit.px(6.0)).floor().max(1.0);
            let (start, end) = (*self.range.start(), *self.range.end());
            for index in 0..count as usize {
                let from = index as f32 / count;
                let to = (index + 1) as f32 / count;
                let color = shows(start + (from + to) / 2.0 * (end - start));
                let x = (line.x + line.width * from).round();
                let piece = Rectangle {
                    x,
                    width: (line.x + line.width * to).round() - x,
                    ..line
                };
                quad(renderer, piece, dim(color));
            }
            // A frame shows the color that it stands on.
            let edge = kit.px(2.0);
            outline(renderer, block.expand(1.0), 1.0, tone::canvas());
            outline(renderer, block, edge, kit.ink(Ink::Text));
            outline(renderer, block.shrink(edge), 1.0, tone::canvas());
        } else {
            let line = rail(4.0);
            quad(renderer, line, dim(tone::seam_strong()));
            let share = line.width * self.share(self.amount);
            let done = if self.mirrored {
                Rectangle {
                    x: line.x + share,
                    width: line.width - share,
                    ..line
                }
            } else {
                Rectangle {
                    width: share,
                    ..line
                }
            };
            quad(renderer, done, dim(kit.amount()));
            // A gap keeps the block apart from the rail.
            quad(renderer, block.expand([0.0, 2.0]), tone::panel());
            let held = state.slide.is_some() || state.hovered;
            let color = if held && !self.disabled {
                kit.amount()
            } else {
                dim(kit.ink(Ink::Text))
            };
            quad(renderer, block, color);
        }
        if state.focus == Focus::Shown {
            let around = block.expand(kit.px(5.0));
            renderer.with_layer(*viewport, |renderer| {
                paint::ring(renderer, around, kit);
            });
        }
    }
}

impl<Message: Clone> Slider<'_, Message> {
    /// Sends an amount that is not followed by others.
    fn settle(&self, shell: &mut Shell<'_, Message>, amount: f32) {
        if amount != self.amount {
            shell.publish((self.on_change)(amount));
            self.release(shell);
        }
    }

    fn release(&self, shell: &mut Shell<'_, Message>) {
        if let Some(message) = &self.on_release {
            shell.publish(message.clone());
        }
    }
}

impl<'a, Message: Clone + 'a> From<Slider<'a, Message>>
    for Element<'a, Message>
{
    fn from(slider: Slider<'a, Message>) -> Self {
        Self::new(slider)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: Rectangle = Rectangle {
        x: 20.0,
        y: 0.0,
        width: 210.0,
        height: 36.0,
    };

    fn gap(amount: f32) -> Slider<'static, f32> {
        slider(&Kit::new(1.0), 0.0..=80.0, amount, |amount| amount)
    }

    #[test]
    fn the_pointer_finds_the_amount_that_the_block_shows() {
        for amount in [0.0, 1.0, 15.0, 41.0, 80.0] {
            for slider in [gap(amount), gap(amount).mirrored()] {
                let block = slider.block(BOUNDS);
                assert!(block.x >= BOUNDS.x);
                assert!(block.x + block.width <= BOUNDS.x + BOUNDS.width);
                assert_eq!(slider.at(block.center_x(), BOUNDS), amount);
            }
        }
        assert_eq!(gap(10.0).at(-500.0, BOUNDS), 0.0);
        assert_eq!(gap(10.0).at(5000.0, BOUNDS), 80.0);
    }

    #[test]
    fn amounts_keep_to_the_steps_and_to_the_ends() {
        let slider = gap(12.0).step(2.5);
        assert_eq!(slider.settled(13.0), 12.5);
        assert_eq!(slider.after(Named::ArrowRight, false), Some(15.0));
        assert_eq!(slider.after(Named::ArrowLeft, true), Some(0.0));
        assert_eq!(slider.after(Named::End, false), Some(80.0));
        assert_eq!(slider.after(Named::Tab, false), None);
        // The arrow keys move the block the way they point.
        let slider = gap(12.0).mirrored();
        assert_eq!(slider.after(Named::ArrowLeft, false), Some(13.0));
        assert_eq!(slider.after(Named::ArrowUp, false), Some(13.0));
        assert_eq!(slider.settled(f32::NAN), 0.0);
        // Both ends in one place, and no step at all.
        let kit = Kit::new(1.0);
        let still = super::slider(&kit, 3.0..=3.0, 9.0, |amount| amount);
        assert_eq!(still.at(100.0, BOUNDS), 3.0);
        assert_eq!(still.share(9.0), 0.0);
        assert_eq!(gap(1.0).step(0.0).settled(1.25), 1.25);
    }
}
