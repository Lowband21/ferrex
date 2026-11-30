//! Measured Browse header, native horizontal scrolling and detached popups.
use crate::domains::ui::messages::UiMessage;
use iced::advanced::{
    Clipboard, Layout, Shell, Widget,
    layout::{Limits, Node},
    mouse, overlay, renderer,
    widget::{Id, Operation, Tree, tree},
};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector};
type Renderer = iced::Renderer;
pub const OUTER: &str = "browse-controls-scroll";
pub fn row<'a>(
    navigation: Element<'a, UiMessage>,
    browse: Element<'a, UiMessage>,
    tools: Element<'a, UiMessage>,
    width: f32,
    scale: f32,
) -> Element<'a, UiMessage> {
    Element::new(IntrinsicRow {
        children: vec![navigation, browse, tools],
        width,
        scale,
    })
}
struct IntrinsicRow<'a> {
    children: Vec<Element<'a, UiMessage>>,
    width: f32,
    scale: f32,
}
impl Widget<UiMessage, iced::Theme, Renderer> for IntrinsicRow<'_> {
    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        _: &Limits,
    ) -> Node {
        let limits = Limits::new(Size::ZERO, Size::INFINITE);
        let mut nodes = self.children.iter_mut().zip(&mut tree.children).map(
            |(child, tree)| {
                child.as_widget_mut().layout(tree, renderer, &limits)
            },
        );
        let navigation = nodes.next().expect("navigation group");
        let browse = nodes.next().expect("Browse controls group");
        let tools = nodes.next().expect("tools group");
        let navigation_size = navigation.size();
        let browse_size = browse.size();
        let tools_size = tools.size();
        let gap = 8.0 * self.scale;
        let global_width = navigation_size.width + gap + tools_size.width;
        let inline = global_width + gap + browse_size.width <= self.width;
        let width = self.width.max(global_width).max(browse_size.width);
        let global_height = navigation_size
            .height
            .max(tools_size.height)
            .max(64.0 * self.scale);
        let height = if inline {
            global_height.max(browse_size.height)
        } else {
            global_height
        };
        let browse_height = if inline {
            height
        } else {
            browse_size.height.max(48.0 * self.scale)
        };
        Node::with_children(
            Size::new(width, height + if inline { 0.0 } else { browse_height }),
            vec![
                navigation.move_to(Point::new(
                    0.0,
                    (height - navigation_size.height) / 2.0,
                )),
                browse.move_to(Point::new(
                    if inline {
                        navigation_size.width + gap
                    } else {
                        0.0
                    },
                    (if inline { 0.0 } else { height })
                        + (browse_height - browse_size.height) / 2.0,
                )),
                tools.move_to(Point::new(
                    width - tools_size.width,
                    (height - tools_size.height) / 2.0,
                )),
            ],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let layouts = layout.children().collect::<Vec<_>>();
        // Traverse in reading order when the Browse group occupies row two.
        let order = if layouts[1].bounds().y
            >= layouts[0].bounds().y + layouts[0].bounds().height
        {
            [0, 2, 1]
        } else {
            [0, 1, 2]
        };
        operation.traverse(&mut |operation| {
            for index in order {
                self.children[index].as_widget_mut().operate(
                    &mut tree.children[index],
                    layouts[index],
                    renderer,
                    operation,
                );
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
        shell: &mut Shell<'_, UiMessage>,
        viewport: &Rectangle,
    ) {
        for ((child, tree), layout) in self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child.as_widget_mut().update(
                tree, event, layout, cursor, renderer, clipboard, shell,
                viewport,
            );
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        for ((child, tree), layout) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
        {
            child
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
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
            .map(|((child, tree), layout)| {
                child
                    .as_widget()
                    .mouse_interaction(tree, layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, UiMessage, iced::Theme, Renderer>> {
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
#[derive(Clone)]
struct Scroll {
    id: Option<Id>,
    bounds: Rectangle,
    content: Rectangle,
    translation: Vector,
}
struct Target {
    id: Id,
    bounds: Rectangle,
    focused: bool,
    path: Vec<Scroll>,
}
#[derive(Default)]
struct Query {
    targets: Vec<Target>,
    path: Vec<Scroll>,
    pending: Option<Scroll>,
}
impl Operation for Query {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        let pushed = if let Some(scroll) = self.pending.take() {
            self.path.push(scroll);
            true
        } else {
            false
        };
        operate(self);
        if pushed {
            self.path.pop();
        }
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        self.pending = Some(Scroll {
            id: id.cloned(),
            bounds,
            content,
            translation,
        });
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn iced::advanced::widget::operation::Focusable,
    ) {
        if let Some(id) = id {
            self.targets.push(Target {
                id: id.clone(),
                bounds,
                focused: state.is_focused(),
                path: self.path.clone(),
            });
        }
    }
}
fn query(
    content: &mut Element<'_, UiMessage>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
) -> Query {
    let mut query = Query::default();
    content
        .as_widget_mut()
        .operate(tree, layout, renderer, &mut query);
    query
}
fn focus(
    content: &mut Element<'_, UiMessage>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
    target: Id,
) {
    content.as_widget_mut().operate(
        tree,
        layout,
        renderer,
        &mut iced::advanced::widget::operation::focusable::focus::<()>(target),
    );
}
fn traverse(
    content: &mut Element<'_, UiMessage>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
    backwards: bool,
) {
    let query = query(content, tree, layout, renderer);
    let n = query.targets.len();
    if n == 0 {
        return;
    }
    let next = query
        .targets
        .iter()
        .position(|target| target.focused)
        .map_or(if backwards { n - 1 } else { 0 }, |i| {
            if backwards {
                (i + n - 1) % n
            } else {
                (i + 1) % n
            }
        });
    focus(
        content,
        tree,
        layout,
        renderer,
        query.targets[next].id.clone(),
    );
}
struct Reveal(Vec<(Id, f32, Option<f32>)>);
impl Operation for Reveal {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        _: Rectangle,
        _: Vector,
        state: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        if let Some((_, x, y)) =
            self.0.iter().find(|(target, _, _)| Some(target) == id)
        {
            state.scroll_to(iced::widget::scrollable::AbsoluteOffset {
                x: Some(*x),
                y: *y,
            });
        }
    }
}
fn reveal(
    content: &mut Element<'_, UiMessage>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
    vertical: bool,
) {
    let query = query(content, tree, layout, renderer);
    let Some(target) = query.targets.into_iter().find(|target| target.focused)
    else {
        return;
    };
    let mut bounds = target.bounds;
    let mut offsets = vec![];
    for scroll in target.path.into_iter().rev() {
        let x = if bounds.x < scroll.bounds.x + scroll.translation.x {
            bounds.x - scroll.bounds.x
        } else if bounds.x + bounds.width
            > scroll.bounds.x + scroll.bounds.width + scroll.translation.x
        {
            bounds.x + bounds.width - scroll.bounds.x - scroll.bounds.width
        } else {
            scroll.translation.x
        };
        let x =
            x.clamp(0.0, (scroll.content.width - scroll.bounds.width).max(0.0));
        let y = if vertical {
            let y = if bounds.y < scroll.bounds.y + scroll.translation.y {
                bounds.y - scroll.bounds.y
            } else if bounds.y + bounds.height
                > scroll.bounds.y + scroll.bounds.height + scroll.translation.y
            {
                bounds.y + bounds.height
                    - scroll.bounds.y
                    - scroll.bounds.height
            } else {
                scroll.translation.y
            };
            Some(y.clamp(
                0.0,
                (scroll.content.height - scroll.bounds.height).max(0.0),
            ))
        } else {
            None
        };
        if let Some(id) = scroll.id {
            offsets.push((id, x, y));
        }
        bounds.x -= x;
        bounds.y -= y.unwrap_or(scroll.translation.y);
    }
    content.as_widget_mut().operate(
        tree,
        layout,
        renderer,
        &mut Reveal(offsets),
    );
}
fn tab(event: &Event) -> Option<bool> {
    match event {
        Event::Keyboard(iced::keyboard::Event::KeyPressed {
            key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Tab),
            modifiers,
            repeat: false,
            ..
        }) => Some(modifiers.shift()),
        _ => None,
    }
}
pub fn host<'a>(
    content: Element<'a, UiMessage>,
    popup: Option<Element<'a, UiMessage>>,
    opener: Option<&'static str>,
    close: UiMessage,
    measured: impl Fn(f32) -> UiMessage + 'a,
) -> Element<'a, UiMessage> {
    Element::new(Host {
        content,
        popup,
        opener,
        close,
        measured: Some(Box::new(measured)),
        vertical: false,
    })
}
/// The same native popup/focus isolation for a page with vertical scroll areas.
/// Its caller owns transient menu state, messages and current enablement.
pub(crate) fn popup_host<'a>(
    content: Element<'a, UiMessage>,
    popup: Option<Element<'a, UiMessage>>,
    opener: Option<&'static str>,
    close: UiMessage,
) -> Element<'a, UiMessage> {
    Element::new(Host {
        content,
        popup,
        opener,
        close,
        measured: None,
        vertical: true,
    })
}
struct Host<'a> {
    content: Element<'a, UiMessage>,
    popup: Option<Element<'a, UiMessage>>,
    opener: Option<&'static str>,
    close: UiMessage,
    measured: Option<Box<dyn Fn(f32) -> UiMessage + 'a>>,
    vertical: bool,
}
#[derive(Default)]
struct HostState {
    published: f32,
}
impl Widget<UiMessage, iced::Theme, Renderer> for Host<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<HostState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(HostState::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![
            Tree::new(&self.content),
            self.popup.as_ref().map_or_else(Tree::empty, Tree::new),
        ]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.children[0].diff(&self.content);
        if let Some(popup) = &self.popup {
            tree.children[1].diff(popup)
        } else {
            tree.children[1] = Tree::empty()
        }
    }
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &Limits,
    ) -> Node {
        let node = self.content.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        );
        reveal(
            &mut self.content,
            &mut tree.children[0],
            Layout::new(&node),
            renderer,
            self.vertical,
        );
        node
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if self.vertical && self.popup.is_some() {
            // An open popup owns focus operations as well as key events.
            return;
        }
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            operation,
        );
        reveal(
            &mut self.content,
            &mut tree.children[0],
            layout,
            renderer,
            self.vertical,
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
        shell: &mut Shell<'_, UiMessage>,
        viewport: &Rectangle,
    ) {
        let height = layout.bounds().height;
        let state = tree.state.downcast_mut::<HostState>();
        if (state.published - height).abs() > 0.25
            && let Some(measured) = &self.measured
        {
            state.published = height;
            shell.publish(measured(height));
        }
        reveal(
            &mut self.content,
            &mut tree.children[0],
            layout,
            renderer,
            self.vertical,
        );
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
        renderer: &mut Renderer,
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
        )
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
    ) -> Option<overlay::Element<'b, UiMessage, iced::Theme, Renderer>> {
        let Some(opener) = self.opener else {
            return self.content.as_widget_mut().overlay(
                &mut tree.children[0],
                layout,
                renderer,
                viewport,
                translation,
            );
        };
        let opener = Id::new(opener);
        let query =
            query(&mut self.content, &mut tree.children[0], layout, renderer);
        let target = query
            .targets
            .into_iter()
            .find(|target| target.id == opener)?;
        let mut position =
            Point::new(target.bounds.x, target.bounds.y + target.bounds.height);
        for scroll in target.path {
            position -= scroll.translation;
        }
        position += translation;
        Some(overlay::Element::new(Box::new(Popup {
            content: self.popup.as_mut()?,
            tree: &mut tree.children[1],
            position,
            close: self.close.clone(),
        })))
    }
}
struct Popup<'a, 'b> {
    content: &'a mut Element<'b, UiMessage>,
    tree: &'a mut Tree,
    position: Point,
    close: UiMessage,
}
impl overlay::Overlay<UiMessage, iced::Theme, Renderer> for Popup<'_, '_> {
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> Node {
        let node = self.content.as_widget_mut().layout(
            self.tree,
            renderer,
            &Limits::new(
                Size::ZERO,
                Size::new(
                    (bounds.width - 16.0).max(1.0),
                    (bounds.height - 16.0).max(1.0),
                ),
            ),
        );
        let position = Point::new(
            self.position
                .x
                .clamp(8.0, (bounds.width - node.size().width - 8.0).max(8.0)),
            self.position.y.clamp(
                8.0,
                (bounds.height - node.size().height - 8.0).max(8.0),
            ),
        );
        let node = node.move_to(position);
        let query =
            query(self.content, self.tree, Layout::new(&node), renderer);
        if !query.targets.iter().any(|target| target.focused)
            && let Some(target) = query.targets.first()
        {
            focus(
                self.content,
                self.tree,
                Layout::new(&node),
                renderer,
                target.id.clone(),
            );
        }
        node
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
    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, UiMessage>,
    ) {
        use iced::keyboard::{Event as KeyEvent, Key, key::Named};
        if matches!(
            event,
            Event::Keyboard(KeyEvent::KeyPressed {
                key: Key::Named(Named::Escape),
                ..
            })
        ) || matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
        ) && !cursor.is_over(layout.bounds())
        {
            shell.publish(self.close.clone());
            shell.capture_event();
            return;
        }
        let backwards = tab(event).or_else(|| match event {
            Event::Keyboard(KeyEvent::KeyPressed {
                key: Key::Named(Named::ArrowUp),
                ..
            }) => Some(true),
            Event::Keyboard(KeyEvent::KeyPressed {
                key: Key::Named(Named::ArrowDown),
                ..
            }) => Some(false),
            _ => None,
        });
        if let Some(backwards) = backwards {
            traverse(self.content, self.tree, layout, renderer, backwards);
            reveal(self.content, self.tree, layout, renderer, true);
            shell.capture_event();
            shell.request_redraw();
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
    }
    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &iced::Theme,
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
}
