//! Observe the native editor after it accepts a pointer press. MouseArea skips
//! its callback when TextInput captures that same press, leaving the OSK bound
//! to the previous field until the first hardware edit.
use crate::common::input_focus::TextInputFocus;
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
    widget::{Operation, Tree, tree},
};
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector};

pub(super) fn observe<'a, Message: Clone + 'a>(
    content: Element<'a, Message>,
    focused: Message,
) -> Element<'a, Message> {
    Element::new(NativeFocus { content, focused })
}

struct NativeFocus<'a, Message> {
    content: Element<'a, Message>,
    focused: Message,
}

impl<Message: Clone> Widget<Message, Theme, Renderer>
    for NativeFocus<'_, Message>
{
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }
    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }
    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }
    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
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
        let position = match event {
            Event::Mouse(iced::mouse::Event::ButtonPressed(
                iced::mouse::Button::Left,
            )) => cursor.position(),
            Event::Touch(iced::touch::Event::FingerPressed {
                position,
                ..
            }) => Some(*position),
            _ => None,
        };
        let admitted = !shell.is_event_captured()
            && position.is_some_and(|position| {
                layout.bounds().contains(position)
                    && viewport.contains(position)
            });
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
        if admitted {
            let mut native = TextInputFocus::default();
            self.content.as_widget_mut().operate(
                tree,
                layout,
                renderer,
                &mut native,
            );
            if native.focused {
                // Observe only. The native press owns caret/selection; the
                // existing reducer retargets the guarded keyboard and reveal.
                shell.publish(self.focused.clone());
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
        self.content
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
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
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
