//! A surface that can be pressed: the base of every action, cell, tab and row.

use crate::keyboard::NativeAction;
use crate::paint::{self, Paint, Side, strip};
use crate::surface::Frame;
use crate::tokens::{Kit, space};
use iced::advanced::widget::{Id, Operation, Tree, operation, tree};
use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, overlay,
    renderer,
};
use iced::keyboard::{self, Key, key::Named};
use iced::time::Instant;
use iced::{
    Alignment, Color, Element, Event, Length, Padding, Rectangle, Renderer,
    Size, Theme, Vector, touch, window,
};

/// What the user does with a pressable surface right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Status {
    /// The pointer is over it.
    pub hovered: bool,
    /// It is held down.
    pub pressed: bool,
    /// It cannot be pressed.
    pub disabled: bool,
}

/// Where the keyboard is, seen from one control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Focus {
    /// Elsewhere.
    #[default]
    None,
    /// Here, because the pointer pressed it. The next key shows it.
    Quiet,
    /// Here, and visibly so.
    Shown,
}

impl operation::Focusable for Focus {
    fn is_focused(&self) -> bool {
        *self != Self::None
    }

    fn focus(&mut self) {
        *self = Self::Shown;
    }

    fn unfocus(&mut self) {
        *self = Self::None;
    }
}

impl Focus {
    /// Whether Tab may stop here. A control may turn off while it holds the
    /// keyboard, such as Apply after it applied, or a switch that waits for
    /// an answer. Tab then goes on from here and not from the top.
    pub(crate) fn stops(self, usable: bool) -> bool {
        usable || self != Self::None
    }

    /// Follows a pointer press. Returns whether anything changed.
    pub(crate) fn press(&mut self, here: bool) -> bool {
        let before = *self;
        *self = if here { Self::Quiet } else { Self::None };
        *self != before
    }

    /// Follows a key. Returns whether the focus became visible.
    pub(crate) fn key(&mut self) -> bool {
        let quiet = *self == Self::Quiet;
        if quiet {
            *self = Self::Shown;
        }
        quiet
    }
}

/// Makes content pressable.
///
/// Enter and Space press it while it holds the keyboard. Without a message it
/// is disabled. A control inside, such as an action in a row, keeps its own
/// presses.
pub fn press<'a, Message: 'a>(
    kit: &Kit,
    content: impl Into<Element<'a, Message>>,
    paint: impl Fn(Status) -> Paint + 'a,
) -> Press<'a, Message> {
    let content = content.into();
    let hint = content.as_widget().size_hint();
    Press {
        kit: *kit,
        id: None,
        name: None,
        content,
        on_press: None,
        paint: Box::new(paint),
        frame: Frame {
            width: hint.width.fluid(),
            height: hint.height.fluid(),
            down: Alignment::Center,
            ..Frame::default()
        },
        busy: None,
        passed_by: false,
    }
}

/// See [`press`].
pub struct Press<'a, Message> {
    kit: Kit,
    id: Option<Id>,
    name: Option<String>,
    content: Element<'a, Message>,
    on_press: Option<Message>,
    paint: Box<dyn Fn(Status) -> Paint + 'a>,
    frame: Frame,
    busy: Option<Color>,
    passed_by: bool,
}

crate::opaque_debug!(Press);

impl<Message> Press<'_, Message> {
    /// Sends a message when it is pressed.
    #[must_use]
    pub fn on_press(mut self, message: Message) -> Self {
        self.on_press = Some(message);
        self
    }

    /// Sends a message when it is pressed, or disables it.
    #[must_use]
    pub fn on_press_maybe(mut self, message: Option<Message>) -> Self {
        self.on_press = message;
        self
    }

    /// Names it, so that the keyboard can be sent here.
    #[must_use]
    pub fn id(mut self, id: impl Into<Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Says what it does, as a word or a title. It also tells the control
    /// apart from one that takes its place later: without an ID or a name, a
    /// new control in the same spot would inherit the focus.
    #[must_use]
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Its width.
    #[must_use]
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.frame.width = width.into();
        self
    }

    /// Its height.
    #[must_use]
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.frame.height = height.into();
        self
    }

    /// The least height it takes, in logical pixels.
    #[must_use]
    pub fn at_least(mut self, height: f32) -> Self {
        self.frame.lowest = height;
        self
    }

    /// The least width it takes, in logical pixels.
    #[must_use]
    pub(crate) fn no_narrower(mut self, width: f32) -> Self {
        self.frame.narrowest = width;
        self
    }

    /// The room between its edge and its content.
    #[must_use]
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.frame.padding = padding.into();
        self
    }

    /// Keeps its content narrow enough to read, see [`space::MEASURE`]. All
    /// of its width can still be pressed.
    #[must_use]
    pub fn measured(mut self) -> Self {
        self.frame.measure = self.kit.px(space::MEASURE);
        self
    }

    /// Whether Tab passes it by, because the control beside it has a key that
    /// does the same.
    #[must_use]
    pub(crate) fn passed_by(mut self, passed_by: bool) -> Self {
        self.passed_by = passed_by;
        self
    }

    /// Where its content lies from left to right.
    #[must_use]
    pub fn align_x(mut self, across: impl Into<Alignment>) -> Self {
        self.frame.across = across.into();
        self
    }

    /// Where its content lies from top to bottom. The default is the middle.
    #[must_use]
    pub fn align_y(mut self, down: impl Into<Alignment>) -> Self {
        self.frame.down = down.into();
        self
    }

    /// Shows work in progress as a line that runs along its lower edge.
    #[must_use]
    pub fn busy(mut self, color: Option<Color>) -> Self {
        self.busy = color;
        self
    }

    fn identity(&self) -> Identity {
        match (&self.id, &self.name) {
            (Some(id), _) => Identity::Id(id.clone()),
            (None, Some(name)) => Identity::Name(name.clone()),
            (None, None) => Identity::Unknown,
        }
    }
}

/// What tells two controls in the same place apart. An ID counts more than the
/// word on it, so that Pause keeps the keyboard when it becomes Resume.
#[derive(Debug, Clone, PartialEq, Default)]
enum Identity {
    #[default]
    Unknown,
    Id(Id),
    Name(String),
}

#[derive(Debug, Default)]
struct State {
    identity: Identity,
    hovered: bool,
    pressed: bool,
    focus: Focus,
    run: Run,
}

/// The clock of something that moves while work is going on.
#[derive(Debug, Default)]
pub(crate) struct Run {
    since: Option<Instant>,
    now: Option<Instant>,
}

impl Run {
    /// Keeps the clock going while `on`.
    pub(crate) fn tick<Message>(
        &mut self,
        event: &Event,
        on: bool,
        shell: &mut Shell<'_, Message>,
    ) {
        if !on {
            *self = Self::default();
        } else if let Event::Window(window::Event::RedrawRequested(now)) = event
        {
            self.since.get_or_insert(*now);
            self.now = Some(*now);
            shell.request_redraw();
        }
    }

    /// How much of a round of some seconds has passed.
    pub(crate) fn share(&self, round: f32) -> f32 {
        match (self.since, self.now) {
            (Some(since), Some(now)) => {
                ((now - since).as_secs_f32() / round).fract()
            }
            _ => 0.0,
        }
    }

    /// Draws a short line that travels along the lower edge.
    pub(crate) fn draw(
        &self,
        renderer: &mut Renderer,
        bounds: Rectangle,
        color: Color,
        kit: &Kit,
    ) {
        const LENGTH: f32 = 0.34;
        let line = strip(bounds, Side::Bottom, kit.px(2.0));
        if kit.is_still() {
            paint::quad(renderer, line, color);
            return;
        }
        // It enters on the left and leaves on the right.
        let head = self.share(1.4) * (1.0 + LENGTH);
        let (from, to) = ((head - LENGTH).max(0.0), head.min(1.0));
        paint::quad(
            renderer,
            Rectangle {
                x: line.x + line.width * from,
                width: line.width * (to - from).max(0.0),
                ..line
            },
            color,
        );
    }
}

impl<Message: Clone + 'static> Widget<Message, Theme, Renderer>
    for Press<'_, Message>
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            identity: self.identity(),
            ..State::default()
        })
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        let identity = self.identity();
        if state.identity != identity {
            *state = State {
                identity,
                ..State::default()
            };
        }
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.frame.size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.frame.layout(limits, |limits| {
            self.content.as_widget_mut().layout(
                &mut tree.children[0],
                renderer,
                limits,
            )
        })
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        let usable = self.on_press.is_some() && !self.passed_by;
        if state.focus.stops(usable) {
            operation.focusable(self.id.as_ref(), bounds, &mut state.focus);
        }
        if let Some(message) = &self.on_press {
            operation.custom(
                self.id.as_ref(),
                bounds,
                &mut NativeAction {
                    message: message.clone(),
                    focused: state.focus != Focus::None,
                },
            );
        }
        // A control that shows only a sign is found by its name, too.
        if let Some(name) = &self.name {
            operation.text(self.id.as_ref(), bounds, name);
        }
        operation.container(self.id.as_ref(), bounds);
        operation.traverse(&mut |operation| {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout.child(0),
                renderer,
                operation,
            );
        });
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
            layout.child(0),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        let state = tree.state.downcast_mut::<State>();
        let over = self.on_press.is_some()
            && cursor
                .position_over(layout.bounds())
                .is_some_and(|at| viewport.contains(at));
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                let here = over && !shell.is_event_captured();
                state.pressed = here;
                if here {
                    shell.capture_event();
                    shell.request_redraw();
                }
                if state.focus.press(here) {
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. })
                if state.pressed =>
            {
                state.pressed = false;
                if let Some(message) = &self.on_press
                    && over
                {
                    shell.publish(message.clone());
                }
                shell.capture_event();
                shell.request_redraw();
            }
            Event::Touch(touch::Event::FingerLost { .. }) => {
                state.pressed = false;
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modifiers,
                repeat,
                ..
            }) if state.focus != Focus::None && !shell.is_event_captured() => {
                if state.focus.key() {
                    shell.request_redraw();
                }
                let act = matches!(
                    key,
                    Key::Named(Named::Enter) | Key::Named(Named::Space)
                ) && modifiers.is_empty()
                    && !repeat;
                if let Some(message) = &self.on_press
                    && act
                {
                    shell.publish(message.clone());
                    shell.capture_event();
                }
            }
            _ => {}
        }
        if state.hovered != over {
            state.hovered = over;
            shell.request_redraw();
        }
        state.run.tick(event, self.busy.is_some(), shell);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let inside = self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout.child(0),
            cursor,
            viewport,
            renderer,
        );
        if inside != mouse::Interaction::None {
            inside
        } else if self.on_press.is_some() && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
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
        let bounds = layout.bounds();
        if !bounds.intersects(viewport) {
            return;
        }
        let state = tree.state.downcast_ref::<State>();
        let paint = (self.paint)(Status {
            hovered: state.hovered,
            pressed: state.pressed && state.hovered,
            disabled: self.on_press.is_none(),
        });
        paint.draw(renderer, bounds);
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            &renderer::Style {
                text_color: paint.text.unwrap_or(style.text_color),
            },
            layout.child(0),
            cursor,
            viewport,
        );
        if let Some(color) = self.busy {
            state.run.draw(renderer, bounds, color, &self.kit);
        }
        if state.focus == Focus::Shown {
            // Above everything inside, artwork included.
            renderer.with_layer(*viewport, |renderer| {
                paint::ring_round(renderer, bounds, &self.kit, paint.corner);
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
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.child(0),
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: Clone + 'static> From<Press<'a, Message>>
    for Element<'a, Message>
{
    fn from(press: Press<'a, Message>) -> Self {
        Self::new(press)
    }
}
