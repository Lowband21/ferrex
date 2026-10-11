//! Feature-local overlay anchoring and native widget/input/focus forwarding.
use crate::domains::ui::messages::UiMessage;
use iced::{Element, Length, Size};

/// Attachment geometry only. Input/focus/IME isolation stays in the shared
/// modal_scope and native widgets. A real Iced overlay also keeps custom card
/// batches below the popup; drawing a panel as an ordinary sibling does not.
pub(super) struct ToolbarPopup<'a> {
    pub(super) underlay: Element<'a, UiMessage>,
    pub(super) popup: Element<'a, UiMessage>,
    pub(super) offset: f32,
}
impl iced::advanced::Widget<UiMessage, iced::Theme, iced::Renderer>
    for ToolbarPopup<'_>
{
    fn size(&self) -> Size<Length> {
        self.underlay.as_widget().size()
    }
    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![
            iced::advanced::widget::Tree::new(&self.underlay),
            iced::advanced::widget::Tree::new(&self.popup),
        ]
    }
    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        tree.diff_children(&[&self.underlay, &self.popup]);
    }
    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.underlay.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        )
    }
    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.underlay.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            operation,
        );
    }
    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, UiMessage>,
        viewport: &iced::Rectangle,
    ) {
        self.underlay.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }
    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        self.underlay.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> iced::mouse::Interaction {
        self.underlay.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'b>,
        _: &iced::Renderer,
        _: &iced::Rectangle,
        translation: iced::Vector,
    ) -> Option<
        iced::advanced::overlay::Element<
            'b,
            UiMessage,
            iced::Theme,
            iced::Renderer,
        >,
    > {
        Some(iced::advanced::overlay::Element::new(Box::new(
            AttachedPanel {
                content: &mut self.popup,
                tree: &mut tree.children[1],
                anchor: layout.bounds().position()
                    + translation
                    + iced::Vector::new(
                        0.0,
                        layout.bounds().height + self.offset,
                    ),
            },
        )))
    }
}
struct AttachedPanel<'a, 'b> {
    content: &'b mut Element<'a, UiMessage>,
    tree: &'b mut iced::advanced::widget::Tree,
    anchor: iced::Point,
}
impl iced::advanced::overlay::Overlay<UiMessage, iced::Theme, iced::Renderer>
    for AttachedPanel<'_, '_>
{
    fn layout(
        &mut self,
        renderer: &iced::Renderer,
        bounds: Size,
    ) -> iced::advanced::layout::Node {
        let limits = iced::advanced::layout::Limits::new(
            Size::ZERO,
            Size::new(
                (bounds.width - self.anchor.x).max(0.0),
                (bounds.height - self.anchor.y).max(0.0),
            ),
        );
        self.content
            .as_widget_mut()
            .layout(self.tree, renderer, &limits)
            .move_to(self.anchor)
    }
    fn operate(
        &mut self,
        layout: iced::advanced::Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(self.tree, layout, renderer, operation);
    }
    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
    ) {
        self.content.as_widget().draw(
            self.tree,
            renderer,
            theme,
            style,
            layout,
            cursor,
            &layout.bounds(),
        );
    }
    fn update(
        &mut self,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, UiMessage>,
    ) {
        self.content.as_widget_mut().update(
            self.tree,
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            &layout.bounds(),
        );
    }
    fn mouse_interaction(
        &self,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        renderer: &iced::Renderer,
    ) -> iced::mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            self.tree,
            layout,
            cursor,
            &layout.bounds(),
            renderer,
        )
    }
    fn overlay<'b>(
        &'b mut self,
        layout: iced::advanced::Layout<'b>,
        renderer: &iced::Renderer,
    ) -> Option<
        iced::advanced::overlay::Element<
            'b,
            UiMessage,
            iced::Theme,
            iced::Renderer,
        >,
    > {
        self.content.as_widget_mut().overlay(
            self.tree,
            layout,
            renderer,
            &layout.bounds(),
            iced::Vector::ZERO,
        )
    }
}
