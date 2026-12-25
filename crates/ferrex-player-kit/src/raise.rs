//! A page with a raised bar along its bottom.

use crate::focus::Lent;
use crate::paint::{self, Side};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, overlay,
    renderer,
};
use iced::{
    Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector,
};

/// The page ends where the bar begins. A bar without a height is not there.
pub(crate) struct Raised<'a, Message> {
    children: [Element<'a, Message>; 2],
}

impl<'a, Message> Raised<'a, Message> {
    pub(crate) fn new(
        page: Element<'a, Message>,
        bar: Element<'a, Message>,
    ) -> Self {
        Self {
            children: [page, bar],
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Raised<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Lent>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Lent::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let size = limits.max();
        let mut place = |index: usize, size: Size| {
            self.children[index].as_widget_mut().layout(
                &mut tree.children[index],
                renderer,
                &layout::Limits::new(Size::ZERO, size),
            )
        };
        let bar = place(1, size);
        let tall = (size.height - bar.size().height).max(0.0);
        let page = place(0, Size::new(size.width, tall));
        let bar = bar.move_to(Point::new(0.0, tall));
        layout::Node::with_children(size, vec![page, bar])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        crate::arrange::operate(
            &mut self.children,
            tree,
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
        crate::arrange::update(
            &mut self.children,
            tree,
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        let there = layout.child(1).bounds().height > 0.0;
        let operate = |index: usize, operation: &mut dyn Operation| {
            self.children[index].as_widget_mut().operate(
                &mut tree.children[index],
                layout.child(index),
                renderer,
                operation,
            );
        };
        let lent = tree.state.downcast_mut::<Lent>();
        lent.follow(event, there, operate, shell);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        crate::arrange::interaction(
            &self.children,
            tree,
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
        let bar = layout.child(1).bounds();
        for (index, child) in self.children.iter().enumerate() {
            let part = layout.child(index);
            let Some(visible) = part.bounds().intersection(viewport) else {
                continue;
            };
            if index == 1 {
                // The shadow of a pane beside the page falls on the page, but
                // not on this bar, which is raised as well.
                paint::let_fall(renderer);
            }
            renderer.with_layer(visible, |renderer| {
                child.as_widget().draw(
                    &tree.children[index],
                    renderer,
                    theme,
                    style,
                    part,
                    cursor,
                    &visible,
                );
                if index == 0 && bar.height > 0.0 {
                    renderer.with_layer(visible, |renderer| {
                        paint::cast(renderer, bar, Side::Top);
                    });
                }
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
        overlay::from_children(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Raised<'a, Message>> for Element<'a, Message> {
    fn from(raised: Raised<'a, Message>) -> Self {
        Self::new(raised)
    }
}
