//! Native modal input and focus isolation; callers own content and decisions.
use iced::advanced::Renderer as _;
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, input_method, layout, overlay, renderer,
    widget::{Operation, Tree, tree},
};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, keyboard,
    mouse,
};

/// Construct only while visible. Background draws normally but never receives
/// input or focus operations. The key handler receives repeat and IME state.
pub fn modal_scope<'a, Message: 'a>(
    background: impl Into<Element<'a, Message>>,
    content: impl Into<Element<'a, Message>>,
    key_handler: impl Fn(
        &keyboard::Key,
        keyboard::Modifiers,
        bool,
        bool,
    ) -> Option<Message>
    + 'a,
) -> Element<'a, Message> {
    optional_modal_scope(background, Some(content.into()), key_handler)
}

/// A bounded contextual overlay whose geometry follows its visible content.
/// Input isolation is identical to `modal_scope`; no background controls mount.
pub fn content_modal_scope<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    key_handler: impl Fn(
        &keyboard::Key,
        keyboard::Modifiers,
        bool,
        bool,
    ) -> Option<Message>
    + 'a,
) -> Element<'a, Message> {
    Element::new(Scope {
        background: iced::widget::Space::new().into(),
        content: content.into(),
        active: true,
        content_sized: true,
        key_handler,
    })
}

/// Retain the background widget tree across opening and closing a modal.
/// Only the active surface receives input, focus operations, or overlays.
pub fn optional_modal_scope<'a, Message: 'a>(
    background: impl Into<Element<'a, Message>>,
    content: Option<Element<'a, Message>>,
    key_handler: impl Fn(
        &keyboard::Key,
        keyboard::Modifiers,
        bool,
        bool,
    ) -> Option<Message>
    + 'a,
) -> Element<'a, Message> {
    let active = content.is_some();
    Element::new(Scope {
        background: background.into(),
        content: content.unwrap_or_else(|| iced::widget::Space::new().into()),
        active,
        content_sized: false,
        key_handler,
    })
}

struct Scope<'a, Message, KeyHandler> {
    key_handler: KeyHandler,
    active: bool,
    content_sized: bool,
    background: Element<'a, Message>,
    content: Element<'a, Message>,
}
#[derive(Default)]
struct Local {
    composing: bool,
}
impl<Message, KeyHandler> Widget<Message, Theme, Renderer>
    for Scope<'_, Message, KeyHandler>
where
    KeyHandler:
        Fn(&keyboard::Key, keyboard::Modifiers, bool, bool) -> Option<Message>,
{
    fn size(&self) -> Size<Length> {
        if self.content_sized {
            self.content.as_widget().size()
        } else {
            Size::new(Length::Fill, Length::Fill)
        }
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Local>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Local::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.background), Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[&self.background, &self.content]);
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let background = self.background.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        );
        let content = self.content.as_widget_mut().layout(
            &mut tree.children[1],
            renderer,
            limits,
        );
        let size = if self.content_sized {
            content.size()
        } else {
            background.size()
        };
        layout::Node::with_children(size, vec![background, content])
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if !self.active {
            self.background.as_widget_mut().operate(
                &mut tree.children[0],
                layout.children().next().unwrap(),
                renderer,
                operation,
            );
            return;
        }
        // Traversal and text-input probing see only the active modal.
        self.content.as_widget_mut().operate(
            &mut tree.children[1],
            layout.children().nth(1).unwrap(),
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
        if !self.active {
            tree.state.downcast_mut::<Local>().composing = false;
            self.background.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout.children().next().unwrap(),
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            return;
        }
        if let Event::InputMethod(event) = event {
            tree.state.downcast_mut::<Local>().composing = matches!(event, input_method::Event::Preedit(text, _) if !text.is_empty());
        }
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            repeat,
            ..
        }) = event
        {
            if let Some(message) = (self.key_handler)(
                key,
                *modifiers,
                *repeat,
                tree.state.downcast_ref::<Local>().composing,
            ) {
                shell.publish(message);
                shell.capture_event();
                return;
            }
        }
        self.content.as_widget_mut().update(
            &mut tree.children[1],
            event,
            layout.children().nth(1).unwrap(),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if matches!(
            event,
            Event::Mouse(_)
                | Event::Touch(_)
                | Event::Keyboard(_)
                | Event::InputMethod(_)
        ) {
            shell.capture_event();
        } else {
            self.background.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout.children().next().unwrap(),
                mouse::Cursor::Unavailable,
                renderer,
                clipboard,
                shell,
                viewport,
            );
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
        self.background.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout.children().next().unwrap(),
            if self.active {
                mouse::Cursor::Unavailable
            } else {
                cursor
            },
            viewport,
        );
        if !self.active {
            return;
        }
        // Text inputs and other primitives may batch in separate renderer
        // layers. Keep the modal's entire content above those background batches.
        renderer.with_layer(*viewport, |renderer| {
            self.content.as_widget().draw(
                &tree.children[1],
                renderer,
                theme,
                style,
                layout.children().nth(1).unwrap(),
                cursor,
                viewport,
            );
        });
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if !self.active {
            return self.background.as_widget().mouse_interaction(
                &tree.children[0],
                layout.children().next().unwrap(),
                cursor,
                viewport,
                renderer,
            );
        }
        self.content.as_widget().mouse_interaction(
            &tree.children[1],
            layout.children().nth(1).unwrap(),
            cursor,
            viewport,
            renderer,
        )
    }
    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, Message, Theme, Renderer>> {
        if !self.active {
            return self.background.as_widget_mut().overlay(
                &mut tree.children[0],
                layout.children().next().unwrap(),
                renderer,
                viewport,
                translation,
            );
        }
        self.content.as_widget_mut().overlay(
            &mut tree.children[1],
            layout.children().nth(1).unwrap(),
            renderer,
            viewport,
            translation,
        )
    }
}
