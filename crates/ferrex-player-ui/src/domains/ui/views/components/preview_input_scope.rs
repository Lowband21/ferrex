//! Shared local keyboard scope for authored native stories beneath production overlays.
use crate::{
    common::messages::DomainMessage,
    infra::design_preview::DesignPreviewMessage,
};
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, overlay, renderer,
    widget::{Id, Operation, Tree, operation, tree},
};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, keyboard,
    mouse,
};

pub(crate) fn scope<'a>(
    content: Element<'a, DomainMessage>,
    generation: u64,
    enabled: bool,
    messages: [DomainMessage; 4],
) -> Element<'a, DomainMessage> {
    Element::new(InputScope {
        content,
        generation,
        enabled,
        messages,
        reveal: None,
    })
}
/// Optional measured reveal for long stories. Pointer scrolling is left alone
/// until the focused action changes; returning to a rebuilt tree restores offset.
pub(crate) struct Reveal<'a> {
    pub target: Option<Id>,
    pub scroll_id: Id,
    pub offset: f32,
    pub on_scroll: Box<dyn Fn(f32) -> DomainMessage + 'a>,
}
pub(crate) fn scope_with_reveal<'a>(
    content: Element<'a, DomainMessage>,
    generation: u64,
    enabled: bool,
    messages: [DomainMessage; 4],
    reveal: Reveal<'a>,
) -> Element<'a, DomainMessage> {
    Element::new(InputScope {
        content,
        generation,
        enabled,
        messages,
        reveal: Some(reveal),
    })
}
#[derive(Default)]
struct InputState {
    synchronized_offset: Option<f32>,
    revealed: Option<Id>,
    measured_offset: Option<f32>,
}
struct MeasureFocus {
    target: Id,
    scroll_id: Id,
    control: Option<Rectangle>,
    scroll: Option<(Rectangle, Rectangle, Vector)>,
}
impl Operation for MeasureFocus {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.target) {
            self.control = Some(bounds);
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
        if id == Some(&self.scroll_id) {
            self.scroll = Some((bounds, content, translation));
        }
    }
}
fn set_scroll(
    content: &mut Element<'_, DomainMessage>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
    id: Id,
    offset: f32,
) {
    content.as_widget_mut().operate(
        tree,
        layout,
        renderer,
        &mut operation::scrollable::scroll_to::<()>(
            id,
            operation::scrollable::AbsoluteOffset {
                x: Some(0.0),
                y: Some(offset),
            },
        ),
    );
}
struct InputScope<'a> {
    content: Element<'a, DomainMessage>,
    generation: u64,
    enabled: bool,
    messages: [DomainMessage; 4],
    reveal: Option<Reveal<'a>>,
}
impl Widget<DomainMessage, Theme, Renderer> for InputScope<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<InputState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(InputState::default())
    }
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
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
        if let Some(reveal) = self.reveal.as_ref().filter(|_| self.enabled) {
            let local = tree.state.downcast_mut::<InputState>();
            if local.synchronized_offset != Some(reveal.offset) {
                set_scroll(
                    &mut self.content,
                    &mut tree.children[0],
                    Layout::new(&node),
                    renderer,
                    reveal.scroll_id.clone(),
                    reveal.offset,
                );
                local.synchronized_offset = Some(reveal.offset);
            }
            if local.revealed != reveal.target {
                if let Some(target) = &reveal.target {
                    let mut measure = MeasureFocus {
                        target: target.clone(),
                        scroll_id: reveal.scroll_id.clone(),
                        control: None,
                        scroll: None,
                    };
                    self.content.as_widget_mut().operate(
                        &mut tree.children[0],
                        Layout::new(&node),
                        renderer,
                        &mut measure,
                    );
                    if let (
                        Some(control),
                        Some((viewport, content, translation)),
                    ) = (measure.control, measure.scroll)
                    {
                        let maximum =
                            (content.height - viewport.height).max(0.0);
                        let old = translation.y.clamp(0.0, maximum);
                        let top = (control.y - content.y).max(0.0);
                        let offset = if top < old {
                            top
                        } else if top + control.height > old + viewport.height {
                            top + control.height - viewport.height
                        } else {
                            old
                        }
                        .clamp(0.0, maximum);
                        set_scroll(
                            &mut self.content,
                            &mut tree.children[0],
                            Layout::new(&node),
                            renderer,
                            reveal.scroll_id.clone(),
                            offset,
                        );
                        local.synchronized_offset = Some(offset);
                        local.measured_offset = Some(offset);
                    }
                }
                local.revealed = reveal.target.clone();
            }
        }
        node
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
        shell: &mut Shell<'_, DomainMessage>,
        viewport: &Rectangle,
    ) {
        if let Some(reveal) = self.reveal.as_ref().filter(|_| self.enabled) {
            if let Some(offset) = tree
                .state
                .downcast_mut::<InputState>()
                .measured_offset
                .take()
            {
                if (offset - reveal.offset).abs() > 0.5 {
                    shell.publish((reveal.on_scroll)(offset));
                }
            }
        }
        if self.enabled {
            if let Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modifiers,
                repeat,
                ..
            }) = event
            {
                if !modifiers.control() && !modifiers.alt() && !modifiers.logo()
                {
                    let action =
                        match key {
                            keyboard::Key::Named(keyboard::key::Named::Tab) => {
                                Some(if modifiers.shift() { 0 } else { 1 })
                            }
                            keyboard::Key::Named(
                                keyboard::key::Named::Enter,
                            ) if !repeat => Some(2),
                            keyboard::Key::Named(
                                keyboard::key::Named::Escape,
                            ) if !repeat => Some(3),
                            _ => None,
                        };
                    if let Some(action) = action {
                        shell.publish(DomainMessage::DesignPreview(
                            DesignPreviewMessage::Routed {
                                generation: self.generation,
                                message: Box::new(
                                    self.messages[action].clone(),
                                ),
                            },
                        ));
                        shell.capture_event();
                        return;
                    }
                }
            }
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
    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, DomainMessage, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
