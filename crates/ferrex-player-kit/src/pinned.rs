//! Measured contextual framing. The owner keeps domain state, scrolling IDs,
//! keyboard scope, attachment/sheet policy and backdrop outside this widget.
use iced::{
    Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, overlay, renderer,
        widget::{Operation, Tree},
    },
    mouse,
};

/// Reserves the measured footer and optional header before laying out the body.
///
/// Use a shrink-sized `scrollable` body and bounded header/footer content. At
/// very small heights the footer has priority, then the header, then the body.
/// This widget adds no focus traversal, motion, artwork cache or modal behavior.
pub struct PinnedPanel<'a, Message> {
    children: Vec<Element<'a, Message>>,
    gap: f32,
    has_header: bool,
}

impl<Message> std::fmt::Debug for PinnedPanel<'_, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinnedPanel")
            .field("has_header", &self.has_header)
            .field("gap", &self.gap)
            .finish_non_exhaustive()
    }
}

impl<'a, Message> PinnedPanel<'a, Message> {
    /// A body above a footer that always stays visible.
    pub fn new(
        body: impl Into<Element<'a, Message>>,
        footer: impl Into<Element<'a, Message>>,
    ) -> Self {
        Self {
            children: vec![body.into(), footer.into()],
            gap: 0.0,
            has_header: false,
        }
    }

    /// A header that stays above the body.
    pub fn header(mut self, header: impl Into<Element<'a, Message>>) -> Self {
        if self.has_header {
            self.children[0] = header.into();
        } else {
            self.children.insert(0, header.into());
            self.has_header = true;
        }
        self
    }

    /// The gap between header, body and footer.
    pub fn spacing(mut self, gap: f32) -> Self {
        self.gap = gap.max(0.0);
        self
    }
}

impl<'a, Message: 'a> From<PinnedPanel<'a, Message>> for Element<'a, Message> {
    fn from(panel: PinnedPanel<'a, Message>) -> Self {
        Element::new(panel)
    }
}

impl<Message> Widget<Message, Theme, Renderer> for PinnedPanel<'_, Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }
    fn children(&self) -> Vec<Tree> {
        self.children
            .iter()
            .map(|child| Tree::new(child.as_widget()))
            .collect()
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        // Stable child order is header (when present), body, footer. Measure in
        // reverse priority without reordering widget state when bounds change.
        let footer_index = self.children.len() - 1;
        let body_index = footer_index - 1;
        let footer = self.children[footer_index].as_widget_mut().layout(
            &mut tree.children[footer_index],
            renderer,
            &limits.loose(),
        );
        let mut available =
            (limits.max().height - footer.size().height).max(0.0);
        let footer_gap = self.gap.min(available);
        available -= footer_gap;
        let header = self.has_header.then(|| {
            self.children[0].as_widget_mut().layout(
                &mut tree.children[0],
                renderer,
                &limits.loose().max_height(available),
            )
        });
        let header_height =
            header.as_ref().map_or(0.0, |node| node.size().height);
        available = (available - header_height).max(0.0);
        let header_gap = if self.has_header {
            self.gap.min(available)
        } else {
            0.0
        };
        available -= header_gap;
        let body = self.children[body_index].as_widget_mut().layout(
            &mut tree.children[body_index],
            renderer,
            &limits.loose().max_height(available),
        );
        let body_y = header_height + header_gap;
        let footer_y = body_y + body.size().height + footer_gap;
        let mut nodes = Vec::with_capacity(self.children.len());
        if let Some(header) = header {
            nodes.push(header);
        }
        nodes.push(body.move_to(Point::new(0.0, body_y)));
        nodes.push(footer.move_to(Point::new(0.0, footer_y)));
        let width = nodes
            .iter()
            .map(|node| node.size().width)
            .fold(0.0, f32::max);
        let height = footer_y + nodes.last().unwrap().size().height;
        let size = limits.resolve(
            Length::Fill,
            Length::Shrink,
            Size::new(width, height),
        );
        layout::Node::with_children(size, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.traverse(&mut |operation| {
            for ((child, state), layout) in self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                child
                    .as_widget_mut()
                    .operate(state, layout, renderer, operation);
            }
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
        for ((child, state), layout) in self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child.as_widget_mut().update(
                state, event, layout, cursor, renderer, clipboard, shell,
                viewport,
            );
            if shell.is_event_captured() {
                break;
            }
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
        for ((child, state), layout) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
        {
            child
                .as_widget()
                .draw(state, renderer, theme, style, layout, cursor, viewport);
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
        self.children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((child, state), layout)| {
                child.as_widget().mouse_interaction(
                    state, layout, cursor, viewport, renderer,
                )
            })
            .max()
            .unwrap_or_default()
    }
    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, Message, Theme, Renderer>> {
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
