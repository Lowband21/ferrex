//! Hints that open beside a control: a word for a sign without one, or the
//! rest of a line that was too long.

use crate::focus::holds_focus;
use crate::paint::{self, outline, quad};
use crate::press::Focus;
use crate::tokens::{Ink, Kit, Type, space, tone};
use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::paragraph::Plain;
use iced::advanced::text::{
    Alignment, IntoFragment, LineHeight, Renderer as _, Shaping, Text, Wrapping,
};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Overlay, Renderer as _, Shell, Widget, layout, mouse,
    overlay, renderer,
};
use iced::font::Weight;
use iced::keyboard::{self, Key, key::Named};
use iced::time::{Duration, Instant};
use iced::{
    Element, Event, Length, Padding, Point, Rectangle, Renderer, Size, Theme,
    Vector, alignment, touch, window,
};
use std::borrow::Cow;

/// How long the pointer rests on something before its hint opens.
const DELAY: Duration = Duration::from_millis(450);
/// The widest a hint gets before it breaks into lines, in units.
const WIDEST: f32 = 340.0;

/// Where a hint opens. It moves to the other side when it would leave the
/// window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Place {
    /// Below the control.
    #[default]
    Below,
    /// Above it.
    Above,
    /// To its right.
    Right,
}

/// Explains a control with a few words when the pointer rests on it, or at
/// once when a key leads the keyboard to it. Where a page or a panel puts the
/// keyboard by itself, the hint would lie over what somebody wants to read
/// there, so it stays shut.
///
/// A control that shows only a sign needs one. The words must not carry
/// anything that cannot be found elsewhere, except on a part of a drawing that
/// is a [`Tip::stop`]. Without words nothing opens.
pub fn tip<'a, Message: 'a>(
    kit: &Kit,
    content: impl Into<Element<'a, Message>>,
    hint: impl IntoFragment<'a>,
) -> Tip<'a, Message> {
    Tip {
        kit: *kit,
        content: content.into(),
        hint: hint.into_fragment(),
        place: Place::default(),
        stop: false,
    }
}

/// A control with a hint, see [`tip`].
pub struct Tip<'a, Message> {
    kit: Kit,
    content: Element<'a, Message>,
    hint: Cow<'a, str>,
    place: Place,
    stop: bool,
}

impl<Message> Tip<'_, Message> {
    /// Opens the hint on another side.
    #[must_use]
    pub fn place(self, place: Place) -> Self {
        Self { place, ..self }
    }

    /// Lets the keyboard stop here although there is no control inside, so
    /// that nobody needs a pointer to read a drawing.
    #[must_use]
    pub fn stop(self) -> Self {
        Self { stop: true, ..self }
    }
}

crate::opaque_debug!(Tip);

/// What a hint should do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wanted {
    /// Nobody asks for it.
    No,
    /// The pointer rests here.
    Soon,
    /// A key led the keyboard here.
    Now,
}

/// Whether a hint is open, kept in the state of the widget it belongs to.
#[derive(Default)]
pub(crate) struct Hover {
    since: Option<Instant>,
    open: bool,
    /// A press means that the hint did its work. It stays away until the
    /// pointer and the keyboard have left.
    done: bool,
    text: Plain<Paragraph>,
}

impl Hover {
    pub(crate) fn update<Message>(
        &mut self,
        event: &Event,
        wanted: Wanted,
        shell: &mut Shell<'_, Message>,
    ) {
        if wanted == Wanted::No
            && !self.open
            && !self.done
            && self.since.is_none()
        {
            return;
        }
        let now = match event {
            Event::Window(window::Event::RedrawRequested(now)) => *now,
            _ => Instant::now(),
        };
        if matches!(
            event,
            Event::Mouse(
                mouse::Event::ButtonPressed(_)
                    | mouse::Event::WheelScrolled { .. }
            ) | Event::Touch(_)
        ) && wanted != Wanted::No
        {
            self.done = true;
        }
        let open = match wanted {
            Wanted::No => {
                self.since = None;
                self.done = false;
                false
            }
            _ if self.done => false,
            Wanted::Now => true,
            Wanted::Soon => {
                let since = *self.since.get_or_insert(now);
                let open = self.open || now >= since + DELAY;
                if !open {
                    shell.request_redraw_at(since + DELAY);
                }
                open
            }
        };
        if open != self.open {
            self.open = open;
            shell.invalidate_layout();
            shell.request_redraw();
        }
    }

    /// The hint as an overlay, while it is open.
    pub(crate) fn overlay<'b, Message: 'b>(
        &'b mut self,
        kit: Kit,
        anchor: Rectangle,
        place: Place,
        words: &'b str,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        (self.open && !words.is_empty()).then(|| {
            overlay::Element::new(Box::new(Hint {
                kit,
                anchor,
                place,
                words,
                text: &mut self.text,
            }))
        })
    }
}

/// What a [`Tip`] remembers.
#[derive(Default)]
struct State {
    hover: Hover,
    /// Whether the keyboard is on the tip itself.
    focus: Focus,
    /// Whether the last key or press was a key that walks.
    walking: bool,
    /// Whether the keyboard is here, on the tip or inside it.
    held: bool,
    /// Whether a key that walks led it here.
    led: bool,
}

impl State {
    /// Follows what somebody presses, and where the keyboard is after it.
    fn follow(&mut self, event: &Event, held: bool) {
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) => {
                self.walking = matches!(
                    key,
                    Key::Named(
                        Named::Tab
                            | Named::ArrowUp
                            | Named::ArrowDown
                            | Named::ArrowLeft
                            | Named::ArrowRight
                            | Named::Home
                            | Named::End
                    )
                );
            }
            Event::Mouse(mouse::Event::ButtonPressed(_))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                self.walking = false;
            }
            _ => {}
        }
        if held != self.held {
            self.held = held;
            self.led = held && self.walking;
        }
    }
}

struct Hint<'b> {
    kit: Kit,
    anchor: Rectangle,
    place: Place,
    words: &'b str,
    text: &'b mut Plain<Paragraph>,
}

impl Hint<'_> {
    fn padding(&self) -> Padding {
        self.kit.pad(6.0, 10.0)
    }
}

impl<Message> Overlay<Message, Theme, Renderer> for Hint<'_> {
    fn layout(&mut self, _renderer: &Renderer, window: Size) -> layout::Node {
        let padding = self.padding();
        let gap = self.kit.px(space::TINY) + 2.0;
        let room = window.width - 2.0 * gap - padding.x();
        let widest = self.kit.px(WIDEST).min(room).max(1.0);
        let (size, line) = self.kit.type_size(Type::Small);
        self.text.update(Text {
            content: self.words,
            bounds: Size::new(widest, f32::INFINITY),
            size: size.into(),
            line_height: LineHeight::Absolute(line.into()),
            font: Kit::font(Weight::Normal),
            align_x: Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::WordOrGlyph,
        });
        let text = self.text.min_bounds();
        let size = Size::new(text.width.ceil(), text.height.ceil());
        let size = size.expand(padding);
        let at = beside(self.anchor, size, self.place, gap, window);
        layout::Node::new(size).move_to(at)
    }

    fn operate(
        &mut self,
        layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.text(None, layout.bounds(), self.words);
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
    ) {
        let bounds = paint::whole(layout.bounds());
        let height = self.kit.px(10.0);
        // The overlay's own layer ends at its bounds, the shadow does not.
        renderer.with_layer(bounds.expand(height * 4.0), |renderer| {
            paint::float(renderer, bounds, height);
            quad(renderer, bounds, tone::raised());
            outline(renderer, bounds, 1.0, tone::seam_strong());
            let padding = self.padding();
            renderer.fill_paragraph(
                self.text.raw(),
                bounds.position() + Vector::new(padding.left, padding.top),
                self.kit.ink(Ink::Text),
                bounds,
            );
        });
    }
}

/// Where something of a size goes beside its anchor without leaving the
/// window.
pub(crate) fn beside(
    anchor: Rectangle,
    size: Size,
    place: Place,
    gap: f32,
    window: Size,
) -> Point {
    let below = anchor.y + anchor.height + gap;
    let above = anchor.y - gap - size.height;
    let right = anchor.x + anchor.width + gap;
    let (x, y) = match place {
        Place::Below if below + size.height > window.height && above >= 0.0 => {
            (anchor.x, above)
        }
        Place::Below => (anchor.x, below),
        Place::Above if above < 0.0 => (anchor.x, below),
        Place::Above => (anchor.x, above),
        Place::Right if right + size.width > window.width => (anchor.x, below),
        Place::Right => (right, anchor.y + (anchor.height - size.height) / 2.0),
    };
    let within = |at: f32, size: f32, window: f32| {
        at.min(window - size - gap)
            .max(gap.min(window - size))
            .max(0.0)
    };
    Point::new(
        within(x, size.width, window.width).round(),
        within(y, size.height, window.height).round(),
    )
}

impl<Message> Widget<Message, Theme, Renderer> for Tip<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if self.stop {
            let focus = &mut tree.state.downcast_mut::<State>().focus;
            operation.focusable(None, layout.bounds(), focus);
        }
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            operation,
        );
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        let speaks = !self.hint.is_empty();
        let inside = speaks
            && holds_focus(
                &mut self.content,
                &mut tree.children[0],
                layout,
                renderer,
            );
        let state = tree.state.downcast_mut::<State>();
        let pressed = matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                | Event::Touch(touch::Event::FingerPressed { .. })
        );
        if pressed && state.focus.press(false) {
            shell.request_redraw();
        }
        state.follow(event, inside || state.focus != Focus::None);
        let wanted = if state.led {
            Wanted::Now
        } else if speaks && cursor.is_over(layout.bounds()) {
            Wanted::Soon
        } else {
            Wanted::No
        };
        state.hover.update(event, wanted, shell);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        if tree.state.downcast_ref::<State>().focus == Focus::Shown {
            renderer.with_layer(*viewport, |renderer| {
                paint::ring(renderer, layout.bounds(), &self.kit);
            });
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let hover = &mut tree.state.downcast_mut::<State>().hover;
        let anchor = layout.bounds() + translation;
        let hint = hover.overlay(self.kit, anchor, self.place, &self.hint);
        let inner = self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        );
        // A menu that opened from the control is worth more than its hint.
        inner.or(hint)
    }
}

impl<'a, Message: 'a> From<Tip<'a, Message>> for Element<'a, Message> {
    fn from(tip: Tip<'a, Message>) -> Self {
        Self::new(tip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hint_stays_inside_the_window() {
        let window = Size::new(400.0, 300.0);
        let size = Size::new(120.0, 30.0);
        let anchor =
            |x, y| Rectangle::new(Point::new(x, y), Size::new(36.0, 36.0));
        let inside = |at: Point| {
            at.x >= 0.0
                && at.y >= 0.0
                && at.x + size.width <= window.width
                && at.y + size.height <= window.height
        };
        for place in [Place::Below, Place::Above, Place::Right] {
            for (x, y) in
                [(0.0, 0.0), (364.0, 0.0), (0.0, 264.0), (364.0, 264.0)]
            {
                let at = beside(anchor(x, y), size, place, 6.0, window);
                assert!(inside(at), "{place:?} at {x}, {y}: {at:?}");
            }
        }
        // It never covers the control it explains.
        let low = beside(anchor(0.0, 264.0), size, Place::Below, 6.0, window);
        assert!(low.y + size.height <= 264.0);
    }
}
