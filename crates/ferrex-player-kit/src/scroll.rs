//! Scrolling with a square bar.

use crate::focus::holds_focus;
use crate::tokens::{Ink, Kit};
use iced::advanced::widget::operation::{
    Scrollable as Scrolls, scrollable::AbsoluteOffset,
};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::scrollable::{
    self, AutoScroll, Direction, Rail, Scrollbar, Scroller,
};
use iced::{
    Background, Border, Color, Element, Event, Length, Rectangle, Renderer,
    Shadow, Size, Theme, Vector,
};

/// Content that scrolls up and down when it is too long for its place.
///
/// Page Up and Page Down scroll it while the pointer is over it or the
/// keyboard is inside. The bar floats over the edge of the content, where the
/// margin of a panel leaves room for it.
pub fn scroll<'a, Message: 'a>(
    kit: &Kit,
    content: impl Into<Element<'a, Message>>,
) -> Scroll<'a, Message> {
    let bar = Scrollbar::new()
        .width(kit.px(10.0))
        .scroller_width(kit.px(6.0))
        .margin(0.0);
    let kit = *kit;
    Scroll {
        content: iced::widget::scrollable(content)
            .direction(Direction::Vertical(bar))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_, status| style(&kit, status)),
    }
}

/// See [`scroll`].
pub struct Scroll<'a, Message> {
    content: iced::widget::Scrollable<'a, Message>,
}

crate::opaque_debug!(Scroll);

impl<'a, Message> Scroll<'a, Message> {
    /// Its height. By default it takes all the room there is.
    #[must_use]
    pub fn height(self, height: impl Into<Length>) -> Self {
        Self {
            content: self.content.height(height),
        }
    }

    /// Names it, so that it can be scrolled from elsewhere.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            content: self.content.id(id),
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
        }
    }

    /// Starts at the end and stays there while lines are added, as a log does.
    #[must_use]
    pub fn from_end(self) -> Self {
        Self {
            content: self.content.anchor_bottom(),
        }
    }
}

fn style(kit: &Kit, status: scrollable::Status) -> scrollable::Style {
    let active = match status {
        scrollable::Status::Active { .. } => false,
        scrollable::Status::Hovered {
            is_vertical_scrollbar_hovered,
            ..
        } => is_vertical_scrollbar_hovered,
        scrollable::Status::Dragged { .. } => true,
    };
    let dim = kit.ink(Ink::Dim);
    let color = Color {
        a: if active { 1.0 } else { 0.45 },
        ..dim
    };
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
        Element::new(Paged {
            content: scroll.content.into(),
        })
    }
}

/// Adds the keys that Iced's scrolling area does not know.
struct Paged<'a, Message> {
    content: Element<'a, Message>,
}

/// Scrolls the first area it meets, which is the one inside [`Paged`].
struct Page {
    key: Named,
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
        self.moved = true;
        match self.key {
            Named::PageUp => state.scroll_by(
                AbsoluteOffset { x: 0.0, y: -page },
                bounds,
                content,
            ),
            Named::PageDown => state.scroll_by(
                AbsoluteOffset { x: 0.0, y: page },
                bounds,
                content,
            ),
            _ => self.moved = false,
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Paged<'_, Message> {
    fn tag(&self) -> tree::Tag {
        struct Tag;
        tree::Tag::of::<Tag>()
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
        let tree = &mut tree.children[0];
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
        let Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(key @ (Named::PageUp | Named::PageDown)),
            modifiers,
            ..
        }) = event
        else {
            return;
        };
        let meant = cursor.is_over(layout.bounds())
            || holds_focus(&mut self.content, tree, layout, renderer);
        if !meant || shell.is_event_captured() || !modifiers.is_empty() {
            return;
        }
        let mut page = Page {
            key: *key,
            done: false,
            moved: false,
        };
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, &mut page);
        if page.moved {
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
