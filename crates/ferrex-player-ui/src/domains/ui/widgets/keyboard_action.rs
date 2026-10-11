/// Adds native keyboard focus to the pinned Iced pointer-only button without
/// replacing its drawing or pointer behavior. Pass the same UI scale as the
/// wrapped button. The caller owns the action message and enabled state; wrap
/// enabled buttons only. Focus uses the current user accent.
pub fn keyboard_action<'a, Message: Clone + 'a>(
    content: impl Into<iced::Element<'a, Message>>,
    message: Message,
    scale: f32,
) -> iced::Element<'a, Message> {
    keyboard_action_inner(content, message, scale, None)
}

/// The existing action/focus paint with a stable native focus target.
pub fn keyboard_action_with_id<'a, Message: Clone + 'a>(
    content: impl Into<iced::Element<'a, Message>>,
    message: Message,
    scale: f32,
    id: impl Into<iced::advanced::widget::Id>,
) -> iced::Element<'a, Message> {
    keyboard_action_inner(content, message, scale, Some(id.into()))
}
fn keyboard_action_inner<'a, Message: Clone + 'a>(
    content: impl Into<iced::Element<'a, Message>>,
    message: Message,
    scale: f32,
    id: Option<iced::advanced::widget::Id>,
) -> iced::Element<'a, Message> {
    iced::Element::new(KeyboardAction {
        id,
        content: content.into(),
        message,
        scale: if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        },
    })
}
struct KeyboardAction<'a, Message> {
    id: Option<iced::advanced::widget::Id>,
    content: iced::Element<'a, Message>,
    message: Message,
    scale: f32,
}
#[derive(Default)]
struct ActionFocus(bool);
impl iced::advanced::widget::operation::Focusable for ActionFocus {
    fn is_focused(&self) -> bool {
        self.0
    }
    fn focus(&mut self) {
        self.0 = true;
    }
    fn unfocus(&mut self) {
        self.0 = false;
    }
}
impl<Message: Clone>
    iced::advanced::Widget<Message, iced::Theme, iced::Renderer>
    for KeyboardAction<'_, Message>
{
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<ActionFocus>()
    }
    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(ActionFocus::default())
    }
    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }
    fn size(&self) -> iced::Size<iced::Length> {
        self.content.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.content.as_widget_mut().layout(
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
        operation.focusable(
            self.id.as_ref(),
            layout.bounds(),
            tree.state.downcast_mut::<ActionFocus>(),
        );
        self.content.as_widget_mut().operate(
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
        cursor: iced::advanced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &iced::Rectangle,
    ) {
        if !shell.is_event_captured()
            && tree.state.downcast_ref::<ActionFocus>().0
            && matches!(
                event,
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(
                        iced::keyboard::key::Named::Enter
                            | iced::keyboard::key::Named::Space
                    ),
                    repeat: false,
                    modifiers,
                    ..
                }) if modifiers.is_empty()
            )
        {
            shell.publish(self.message.clone());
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
    }
    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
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
        if tree.state.downcast_ref::<ActionFocus>().0 {
            use iced::advanced::Renderer;
            renderer.fill_quad(
                iced::advanced::renderer::Quad {
                    bounds: layout.bounds(),
                    border: iced::Border {
                        color: crate::infra::theme::accent::accent(),
                        width: 2.0 * self.scale,
                        radius: (2.0 * self.scale).into(),
                    },
                    ..Default::default()
                },
                iced::Color::TRANSPARENT,
            );
        }
    }
    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> iced::advanced::mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
}
