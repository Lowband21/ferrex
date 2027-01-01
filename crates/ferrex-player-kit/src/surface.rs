//! A surface around some content, and the frame it is laid out in.

use crate::paint::{self, Edges, Paint, Side};
use crate::tokens::{Kit, space, tone};
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, overlay,
    renderer,
};
use iced::{
    Alignment, Element, Event, Length, Padding, Rectangle, Renderer, Size,
    Theme, Vector,
};

/// How content is placed inside a surface.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Frame {
    pub width: Length,
    pub height: Length,
    pub narrowest: f32,
    pub lowest: f32,
    /// What it leaves of the height there is to others.
    pub leaves: f32,
    /// The most room that the content gets from left to right.
    pub measure: f32,
    pub padding: Padding,
    pub across: Alignment,
    pub down: Alignment,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            width: Length::Shrink,
            height: Length::Shrink,
            narrowest: 0.0,
            lowest: 0.0,
            leaves: 0.0,
            measure: f32::INFINITY,
            padding: Padding::ZERO,
            across: Alignment::Start,
            down: Alignment::Start,
        }
    }
}

impl Frame {
    pub(crate) fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    pub(crate) fn layout(
        &self,
        limits: &layout::Limits,
        content: impl FnOnce(&layout::Limits) -> layout::Node,
    ) -> layout::Node {
        let highest = (limits.max().height - self.leaves).max(self.lowest);
        let limits = limits.max_height(highest).min_height(self.lowest);
        layout::positioned(
            &limits.min_width(self.narrowest),
            self.width,
            self.height,
            self.padding,
            |limits| content(&limits.loose().max_width(self.measure)),
            |node, size| node.align(self.across, self.down, size),
        )
    }
}

/// Puts content on a surface.
///
/// It takes the width and height of its content, unless told otherwise.
pub fn surface<'a, Message: 'a>(
    paint: Paint,
    content: impl Into<Element<'a, Message>>,
) -> Surface<'a, Message> {
    let content = content.into();
    let hint = content.as_widget().size_hint();
    Surface {
        content,
        paint,
        frame: Frame {
            width: hint.width.fluid(),
            height: hint.height.fluid(),
            ..Frame::default()
        },
        clip: false,
        floats: 0.0,
    }
}

/// A panel that fills its pane.
pub fn panel<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
) -> Surface<'a, Message> {
    surface(Paint::fill(tone::panel()), content).fill()
}

/// A line across, one pixel high.
pub fn rule<'a, Message: 'a>(color: iced::Color) -> Surface<'a, Message> {
    surface(Paint::fill(color), iced::widget::Space::new())
        .width(Length::Fill)
        .height(1.0)
}

/// See [`surface`].
pub struct Surface<'a, Message> {
    content: Element<'a, Message>,
    paint: Paint,
    frame: Frame,
    clip: bool,
    floats: f32,
}

crate::opaque_debug!(Surface);

impl<Message> Surface<'_, Message> {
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

    /// Takes all the room there is.
    #[must_use]
    pub fn fill(self) -> Self {
        self.width(Length::Fill).height(Length::Fill)
    }

    /// The least height it takes, in logical pixels.
    #[must_use]
    pub fn at_least(mut self, height: f32) -> Self {
        self.frame.lowest = height;
        self
    }

    /// Leaves so much of the height there is to its neighbours in a column, in
    /// logical pixels. It only takes more than the rest to have its least
    /// height, see [`Self::at_least`].
    #[must_use]
    pub fn leaving(mut self, height: f32) -> Self {
        self.frame.leaves = height;
        self
    }

    /// The room between its edge and its content.
    #[must_use]
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.frame.padding = padding.into();
        self
    }

    /// Keeps its content narrow enough to read, see [`space::MEASURE`]. The
    /// surface itself still takes all its width.
    #[must_use]
    pub fn measured(mut self, kit: &Kit) -> Self {
        self.frame.measure = kit.px(space::MEASURE);
        self
    }

    /// Where its content lies from left to right.
    #[must_use]
    pub fn align_x(mut self, across: impl Into<Alignment>) -> Self {
        self.frame.across = across.into();
        self
    }

    /// Where its content lies from top to bottom.
    #[must_use]
    pub fn align_y(mut self, down: impl Into<Alignment>) -> Self {
        self.frame.down = down.into();
        self
    }

    /// Puts its content in the middle.
    #[must_use]
    pub fn center(self) -> Self {
        self.align_x(Alignment::Center).align_y(Alignment::Center)
    }

    /// Adds a line on one side.
    #[must_use]
    pub fn edge(mut self, side: Side, color: iced::Color) -> Self {
        self.paint.edges = self.paint.edges.with(side, color);
        self
    }

    /// Adds a line all around.
    #[must_use]
    pub fn outline(mut self, color: iced::Color) -> Self {
        self.paint.edges = Edges::all(color);
        self
    }

    /// Lifts it above the page, by a height in logical pixels. A shadow falls
    /// on what lies below it.
    #[must_use]
    pub fn floats(mut self, height: f32) -> Self {
        self.floats = height;
        self
    }

    /// Cuts what does not fit.
    #[must_use]
    pub fn clip(mut self) -> Self {
        self.clip = true;
        self
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Surface<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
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
        operation.container(None, layout.bounds());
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
            layout.child(0),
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
        let bounds = layout.bounds();
        let Some(visible) = bounds.intersection(viewport) else {
            return;
        };
        if self.floats > 0.0 {
            paint::float(renderer, bounds, self.floats);
        }
        self.paint.draw(renderer, bounds);
        let style = renderer::Style {
            text_color: self.paint.text.unwrap_or(style.text_color),
        };
        let draw = |renderer: &mut Renderer, viewport: &Rectangle| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                &style,
                layout.child(0),
                cursor,
                viewport,
            );
        };
        if self.clip {
            renderer.with_layer(visible, |renderer| draw(renderer, &visible));
        } else {
            draw(renderer, viewport);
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

impl<'a, Message: 'a> From<Surface<'a, Message>> for Element<'a, Message> {
    fn from(surface: Surface<'a, Message>) -> Self {
        Self::new(surface)
    }
}
