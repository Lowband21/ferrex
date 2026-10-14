//! Observe the existing native section's actual layout, without changing it.
//! This uses the same Widget/Shell measurement seam as Browse's native host.
use crate::domains::ui::messages::UiMessage;
use iced::advanced::{
    Clipboard, Layout, Shell, Widget,
    layout::{Limits, Node},
    mouse, overlay, renderer,
    widget::{Operation, Tree, tree},
};
use iced::{Element, Event, Length, Rectangle, Size, Vector};

pub fn height<'a>(
    content: Element<'a, UiMessage>,
    key: String,
    measured: impl Fn(f32) -> UiMessage + 'a,
) -> Element<'a, UiMessage> {
    height_at_least(content, key, 0.0, measured)
}

/// Preserve a solved minimum band height while allowing native wrapped text
/// to expand it. The observation remains the actual native layout height.
pub fn height_at_least<'a>(
    content: Element<'a, UiMessage>,
    key: String,
    minimum: f32,
    measured: impl Fn(f32) -> UiMessage + 'a,
) -> Element<'a, UiMessage> {
    Element::new(Measure {
        content,
        key,
        minimum,
        measured: Box::new(measured),
    })
}
struct Measure<'a> {
    content: Element<'a, UiMessage>,
    key: String,
    minimum: f32,
    measured: Box<dyn Fn(f32) -> UiMessage + 'a>,
}
#[derive(Default)]
struct State {
    key: String,
    height: Option<f32>,
}
impl Widget<UiMessage, iced::Theme, iced::Renderer> for Measure<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(State {
            key: self.key.clone(),
            height: None,
        })
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.children[0].diff(&self.content);
        let state = tree.state.downcast_mut::<State>();
        if state.key != self.key {
            state.key = self.key.clone();
            state.height = None;
        }
    }
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &Limits,
    ) -> Node {
        self.content.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &limits.min_height(self.minimum),
        )
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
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
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, UiMessage>,
        viewport: &Rectangle,
    ) {
        let height = layout.bounds().height;
        let state = tree.state.downcast_mut::<State>();
        if height.is_finite()
            && state.height.is_none_or(|old| (old - height).abs() > 0.25)
        {
            state.height = Some(height);
            shell.publish((self.measured)(height));
        }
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
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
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
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, UiMessage, iced::Theme, iced::Renderer>>
    {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
