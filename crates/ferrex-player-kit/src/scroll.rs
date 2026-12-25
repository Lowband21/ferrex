//! Scrolling with a square bar.

use crate::focus::holds_focus;
use crate::paint;
use crate::press::Focus;
use crate::tokens::{Ink, Kit};
use iced::advanced::widget::operation::{
    Focusable, Scrollable as Scrolls, scrollable::AbsoluteOffset,
};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, overlay,
    renderer,
};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::scrollable::{
    self, Anchor, AutoScroll, Direction, Rail, Scrollbar, Scroller,
};
use iced::{
    Background, Border, Color, Element, Event, Length, Rectangle, Renderer,
    Shadow, Size, Theme, Vector, touch,
};

/// Content that scrolls up and down when it is too long for its place.
///
/// Page Up and Page Down scroll it while the pointer is over it or the
/// keyboard is inside. If nothing inside takes the keyboard, the area does so
/// itself while it is too long. The arrow keys, Home and End then scroll it
/// too.
///
/// The bar floats over the edge of the content, where the margin of a panel
/// leaves room for it.
pub fn scroll<'a, Message: 'a>(
    kit: &Kit,
    content: impl Into<Element<'a, Message>>,
) -> Scroll<'a, Message> {
    let kit = *kit;
    Scroll {
        kit,
        bar: Scrollbar::new()
            .width(kit.px(10.0))
            .scroller_width(kit.px(6.0))
            .margin(0.0),
        content: iced::widget::scrollable(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_, status| style(&kit, status)),
    }
}

/// See [`scroll`].
pub struct Scroll<'a, Message> {
    kit: Kit,
    bar: Scrollbar,
    content: iced::widget::Scrollable<'a, Message>,
}

crate::opaque_debug!(Scroll);

impl<'a, Message> Scroll<'a, Message> {
    /// Its height. By default it takes all the room there is.
    #[must_use]
    pub fn height(self, height: impl Into<Length>) -> Self {
        Self {
            content: self.content.height(height),
            ..self
        }
    }

    /// Names it, so that it can be scrolled from elsewhere.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            content: self.content.id(id),
            ..self
        }
    }

    /// Hears about every move.
    #[must_use]
    pub fn on_scroll(
        self,
        moved: impl Fn(scrollable::Viewport) -> Message + 'a,
    ) -> Self {
        Self {
            content: self.content.on_scroll(moved),
            ..self
        }
    }

    /// Starts at the end and stays there while lines are added, as a log does.
    #[must_use]
    pub fn from_end(self) -> Self {
        Self {
            bar: self.bar.anchor(Anchor::End),
            ..self
        }
    }

    /// Puts a thin bar beside the content, for lines that reach to the edge
    /// and have no margin it could lie in. It takes its room only while there
    /// is something to scroll.
    #[must_use]
    pub fn beside(self) -> Self {
        Self {
            bar: self
                .bar
                .width(self.kit.px(6.0))
                .scroller_width(self.kit.px(4.0))
                .spacing(0.0),
            ..self
        }
    }
}

fn style(kit: &Kit, status: scrollable::Status) -> scrollable::Style {
    // Quiet beside the work, and plain to see for a hand near it.
    let strength = match status {
        scrollable::Status::Active { .. } => 0.3,
        scrollable::Status::Hovered {
            is_vertical_scrollbar_hovered: false,
            ..
        } => 0.45,
        scrollable::Status::Hovered { .. }
        | scrollable::Status::Dragged { .. } => 1.0,
    };
    let dim = kit.ink(Ink::Dim);
    let color = dim.scale_alpha(strength);
    let rail = Rail {
        background: None,
        border: Border::default(),
        scroller: Scroller {
            background: Background::Color(color),
            border: Border::default(),
        },
    };
    scrollable::Style {
        container: iced::widget::container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: AutoScroll {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            shadow: Shadow::default(),
            icon: dim,
        },
    }
}

impl<'a, Message: 'a> From<Scroll<'a, Message>> for Element<'a, Message> {
    fn from(scroll: Scroll<'a, Message>) -> Self {
        let bar = Direction::Vertical(scroll.bar);
        Element::new(Paged {
            kit: scroll.kit,
            content: scroll.content.direction(bar).into(),
        })
    }
}

/// Adds the keys that Iced's scrolling area does not know.
struct Paged<'a, Message> {
    kit: Kit,
    content: Element<'a, Message>,
}

/// Looks whether an area is too long for its place, and whether something
/// inside takes the keyboard.
#[derive(Default)]
struct Look {
    long: bool,
    taken: bool,
}

impl Operation for Look {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        // The area has announced itself before it lets us in.
        if self.long && !self.taken {
            operate(self);
        }
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        _offset: Vector,
        _state: &mut dyn Scrolls,
    ) {
        // Nobody misses a part of a pixel.
        self.long |= content.height >= bounds.height + 1.0;
    }

    fn focusable(
        &mut self,
        _id: Option<&Id>,
        _bounds: Rectangle,
        _state: &mut dyn Focusable,
    ) {
        self.taken = true;
    }
}

/// Scrolls the first area it meets.
struct Page {
    key: Named,
    /// How far an arrow key goes.
    step: f32,
    done: bool,
    moved: bool,
}

impl Operation for Page {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        if !self.done {
            operate(self);
        }
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        _offset: Vector,
        state: &mut dyn Scrolls,
    ) {
        self.done = true;
        if content.height <= bounds.height {
            return;
        }
        // A part of the old view stays visible, so that nobody loses the line.
        let page = bounds.height * 0.85;
        let y = match self.key {
            Named::ArrowUp => -self.step,
            Named::ArrowDown => self.step,
            Named::PageUp => -page,
            Named::PageDown => page,
            Named::Home => -content.height,
            Named::End => content.height,
            _ => return,
        };
        self.moved = true;
        state.scroll_by(AbsoluteOffset { x: 0.0, y }, bounds, content);
    }
}

/// Scrolls the first area in some content as a key does there, such as Page
/// Down. Tells whether there was anything to scroll.
///
/// Use it for something that is read while a control elsewhere keeps the
/// keyboard.
pub fn by_key<Message>(
    kit: &Kit,
    key: Named,
    content: &mut Element<'_, Message>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
) -> bool {
    let mut page = Page {
        key,
        step: kit.px(40.0),
        done: false,
        moved: false,
    };
    content
        .as_widget_mut()
        .operate(tree, layout, renderer, &mut page);
    page.moved
}

impl<Message> Widget<Message, Theme, Renderer> for Paged<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Focus>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Focus::None)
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
        let Tree {
            state, children, ..
        } = tree;
        let focus = state.downcast_mut::<Focus>();
        let (content, tree) = (self.content.as_widget_mut(), &mut children[0]);
        let mut look = Look::default();
        content.operate(tree, layout, renderer, &mut look);
        if *focus != Focus::None || (look.long && !look.taken) {
            operation.focusable(None, layout.bounds(), focus);
        }
        content.operate(tree, layout, renderer, operation);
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
        let Tree {
            state, children, ..
        } = tree;
        let focus = state.downcast_mut::<Focus>();
        let tree = &mut children[0];
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
        let (key, modifiers) = match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                if focus.press(false) {
                    shell.request_redraw();
                }
                return;
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(key),
                modifiers,
                ..
            }) => (*key, modifiers),
            _ => return,
        };
        if shell.is_event_captured() || !modifiers.is_empty() {
            return;
        }
        let meant = *focus != Focus::None
            || (matches!(key, Named::PageUp | Named::PageDown)
                && (cursor.is_over(layout.bounds())
                    || holds_focus(&mut self.content, tree, layout, renderer)));
        if !meant {
            return;
        }
        let (kit, content) = (&self.kit, &mut self.content);
        if by_key(kit, key, content, tree, layout, renderer) {
            shell.capture_event();
            shell.request_redraw();
        }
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
        if *tree.state.downcast_ref::<Focus>() == Focus::Shown {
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
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
