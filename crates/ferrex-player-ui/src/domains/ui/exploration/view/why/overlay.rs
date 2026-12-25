//! Actual Iced overlay, anchored to the visible native trigger and viewport.
use super::{DomainMessage, PANEL, WhyAction, WhyTarget, intent, trigger_id};
use ferrex_player_kit::{Kit, scroll};
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, overlay, renderer,
    widget::{Operation, Tree, tree},
};
use iced::{
    Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector,
    keyboard::{self, key::Named},
    mouse,
};

pub(super) struct CardWhy<'a> {
    pub underlay: Element<'a, DomainMessage>,
    pub popup: Option<Element<'a, DomainMessage>>,
    pub target: WhyTarget,
    pub scale: f32,
}
impl Widget<DomainMessage, Theme, Renderer> for CardWhy<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<WhyTarget>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(self.target.clone())
    }
    fn size(&self) -> Size<Length> {
        self.underlay.as_widget().size()
    }
    fn children(&self) -> Vec<Tree> {
        std::iter::once(Tree::new(&self.underlay))
            .chain(self.popup.as_ref().map(Tree::new))
            .collect()
    }
    fn diff(&self, tree: &mut Tree) {
        if tree.state.downcast_ref::<WhyTarget>() != &self.target {
            *tree.state.downcast_mut::<WhyTarget>() = self.target.clone();
            tree.children.clear();
        }
        let mut children = vec![&self.underlay];
        children.extend(self.popup.as_ref());
        tree.diff_children(&children);
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.underlay.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        )
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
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
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, DomainMessage>,
        viewport: &Rectangle,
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
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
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
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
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
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, DomainMessage, Theme, Renderer>> {
        let mut trigger = Trigger {
            id: trigger_id(&self.target),
            bounds: None,
        };
        self.underlay.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            &mut trigger,
        );
        // A scrolled alternative has a content-space trigger and a window-space
        // viewport. Clip the same position used to place its disclosure.
        let anchor = trigger.bounds.map(|b| b + translation).filter(|b| {
            b.intersection(viewport)
                .is_some_and(|v| v.width > 0.0 && v.height > 0.0)
        });
        let (underlay_tree, popup_tree) = tree.children.split_at_mut(1);
        let mut overlays: Vec<_> = self
            .underlay
            .as_widget_mut()
            .overlay(
                &mut underlay_tree[0],
                layout,
                renderer,
                viewport,
                translation,
            )
            .into_iter()
            .collect();
        if let (Some(content), Some(anchor)) = (self.popup.as_mut(), anchor) {
            overlays.push(overlay::Element::new(Box::new(AttachedWhy {
                content,
                tree: &mut popup_tree[0],
                anchor,
                scale: self.scale,
                close: intent(&self.target, WhyAction::Close),
            })));
        }
        (!overlays.is_empty())
            .then(|| overlay::Group::with_children(overlays).overlay())
    }
}
struct Trigger {
    id: iced::widget::Id,
    bounds: Option<Rectangle>,
}
impl Operation for Trigger {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn focusable(
        &mut self,
        id: Option<&iced::widget::Id>,
        bounds: Rectangle,
        _: &mut dyn iced::advanced::widget::operation::Focusable,
    ) {
        if id == Some(&self.id) {
            self.bounds = Some(bounds);
        }
    }
}
struct AttachedWhy<'a, 'b> {
    content: &'b mut Element<'a, DomainMessage>,
    tree: &'b mut Tree,
    anchor: Rectangle,
    scale: f32,
    close: DomainMessage,
}
impl overlay::Overlay<DomainMessage, Theme, Renderer> for AttachedWhy<'_, '_> {
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> layout::Node {
        let margin =
            (12.0 * self.scale).min(bounds.width.min(bounds.height) / 2.0);
        let limits = layout::Limits::new(
            Size::ZERO,
            Size::new(
                (PANEL.width * self.scale)
                    .min((bounds.width - 2.0 * margin).max(0.0)),
                (PANEL.height * self.scale)
                    .min((bounds.height - 2.0 * margin).max(0.0)),
            ),
        );
        let node = self
            .content
            .as_widget_mut()
            .layout(self.tree, renderer, &limits);
        let size = node.size();
        let below = self.anchor.y + self.anchor.height + 8.0 * self.scale;
        let y = if below + size.height <= bounds.height - margin {
            below
        } else {
            self.anchor.y - 8.0 * self.scale - size.height
        };
        node.move_to(Point::new(
            (self.anchor.x + self.anchor.width - size.width).clamp(
                margin,
                (bounds.width - size.width - margin).max(margin),
            ),
            y.clamp(margin, (bounds.height - size.height - margin).max(margin)),
        ))
    }
    fn operate(
        &mut self,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(self.tree, layout, renderer, operation);
    }
    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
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
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, DomainMessage>,
    ) {
        if !shell.is_event_captured()
            && matches!(event, Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(Named::Escape), repeat: false, modifiers, ..
        }) if modifiers.is_empty())
        {
            shell.publish(self.close.clone());
            shell.capture_event();
            return;
        }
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
        // The way here keeps the keyboard while somebody reads.
        if !shell.is_event_captured()
            && let Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(key),
                modifiers,
                ..
            }) = event
            && matches!(key, Named::PageUp | Named::PageDown)
            && modifiers.is_empty()
        {
            let (kit, content) = (Kit::new(self.scale), &mut *self.content);
            if scroll::by_key(&kit, *key, content, self.tree, layout, renderer)
            {
                shell.capture_event();
                shell.request_redraw();
            }
        }
        if cursor.is_over(layout.bounds())
            && matches!(
                event,
                Event::Mouse(
                    mouse::Event::ButtonPressed(_)
                        | mouse::Event::ButtonReleased(_)
                        | mouse::Event::WheelScrolled { .. }
                )
            )
        {
            shell.capture_event();
        }
    }
    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
    ) -> mouse::Interaction {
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
        layout: Layout<'b>,
        renderer: &Renderer,
    ) -> Option<overlay::Element<'b, DomainMessage, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            self.tree,
            layout,
            renderer,
            &layout.bounds(),
            Vector::ZERO,
        )
    }
}
