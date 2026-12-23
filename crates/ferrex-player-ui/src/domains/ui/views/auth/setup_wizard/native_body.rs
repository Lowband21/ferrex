//! The entry form owns Tab before Access captures it, and reveals the actual
//! native editor after a focus transfer or reflow. No draft or caret is stored.
use crate::{
    common::{focus, messages::DomainMessage},
    domains::auth::types::SetupStep,
};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Id, Operation, Tree, operation, tree},
    },
};

const SETUP: &str = "auth-setup-step-body";
const ENTRY: &str = "auth-form-body";

pub(in super::super) fn observe<'a>(
    content: Element<'a, DomainMessage>,
    step: Option<SetupStep>,
) -> Element<'a, DomainMessage> {
    Element::new(Body { content, step })
}

struct Body<'a> {
    content: Element<'a, DomainMessage>,
    step: Option<SetupStep>,
}

struct Local {
    step: Option<SetupStep>,
    reset: bool,
    viewport: Option<Size>,
    focused: Option<Id>,
    composing: bool,
}

#[derive(Default)]
struct Measure {
    focused: Option<(Id, Rectangle)>,
    region: Option<(Rectangle, Rectangle, Vector)>,
}
impl Operation for Measure {
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
        f(self);
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if state.is_focused() {
            self.focused = id.cloned().map(|id| (id, bounds));
        }
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _: &mut dyn operation::Scrollable,
    ) {
        if id == Some(&Id::from(SETUP)) || id == Some(&Id::from(ENTRY)) {
            self.region = Some((bounds, content, translation));
        }
    }
}

impl Body<'_> {
    fn reveal(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
    ) -> bool {
        let mut measured = Measure::default();
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            &mut measured,
        );
        let Some((viewport, content, translation)) = measured.region else {
            return false;
        };
        let local = tree.state.downcast_mut::<Local>();
        let focused = measured.focused.as_ref().map(|(id, _)| id.clone());
        let changed = local.reset
            || local.viewport != Some(viewport.size())
            || local.focused != focused;
        let offset = if local.reset {
            Some(0.0)
        } else if changed {
            measured.focused.map(|(_, target)| {
                let top = (target.y - content.y).max(0.0);
                let old = translation.y;
                if target.height > viewport.height || top < old {
                    top.floor()
                } else if top + target.height > old + viewport.height {
                    (top + target.height - viewport.height).ceil()
                } else {
                    old
                }
            })
        } else {
            None
        };
        local.reset = false;
        local.viewport = Some(viewport.size());
        local.focused = focused;
        let Some(y) = offset
            .map(|y| y.clamp(0.0, (content.height - viewport.height).max(0.0)))
        else {
            return false;
        };
        if (y - translation.y).abs() < 0.1 {
            return false;
        }
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            &mut operation::scrollable::scroll_to::<()>(
                Id::from(if self.step.is_some() { SETUP } else { ENTRY }),
                operation::scrollable::AbsoluteOffset {
                    x: None,
                    y: Some(y),
                },
            ),
        );
        true
    }
}

impl Widget<DomainMessage, Theme, Renderer> for Body<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Local>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Local {
            step: self.step,
            reset: false,
            viewport: None,
            focused: None,
            composing: false,
        })
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.children[0].diff(&self.content);
        let local = tree.state.downcast_mut::<Local>();
        if local.step != self.step {
            local.step = self.step;
            local.reset = true;
            local.composing = false;
        }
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
        let node = self.content.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        );
        self.reveal(tree, Layout::new(&node), renderer);
        node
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
        self.reveal(tree, layout, renderer);
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, DomainMessage>,
        viewport: &Rectangle,
    ) {
        if let Event::InputMethod(event) = event {
            tree.state.downcast_mut::<Local>().composing = matches!(event,
                iced::advanced::input_method::Event::Preedit(text, _) if !text.is_empty());
        }
        if !shell.is_event_captured()
            && matches!(
                self.step,
                None | Some(SetupStep::Account | SetupStep::Pin)
            )
            && let Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key,
                modifiers,
                ..
            }) = event
            && let Some(message) = focus::on_key_press(key.clone(), *modifiers)
        {
            if !tree.state.downcast_ref::<Local>().composing {
                shell.publish(DomainMessage::Focus(message));
            }
            // Retain the composing editor; an ignored Tab would otherwise
            // reach Desktop's global subscription behind this local owner.
            shell.capture_event();
            return;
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
        if self.reveal(tree, layout, renderer) {
            shell.request_redraw();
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
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, DomainMessage, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
