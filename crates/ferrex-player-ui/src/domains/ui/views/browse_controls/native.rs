//! Measured Browse header and native horizontal scrolling.
use crate::domains::ui::messages::UiMessage;
use iced::advanced::Renderer as _;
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
        let navigation = self.children[0].as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &limits,
        );
        let tools = self.children[2].as_widget_mut().layout(
            &mut tree.children[2],
            renderer,
            &limits,
        );
        let width =
            self.width.max(navigation.size().width + tools.size().width);
        let browse = self.children[1].as_widget_mut().layout(
            &mut tree.children[1],
            renderer,
            &Limits::new(
                Size::new(width, 0.0),
                Size::new(width, f32::INFINITY),
            ),
        );
        let height = navigation
            .size()
            .height
            .max(tools.size().height)
            .max(64.0 * self.scale);
        let browse_height = browse.size().height.max(64.0 * self.scale);
        let tools_width = tools.size().width;
        Node::with_children(
            Size::new(width, height + browse_height),
            vec![
                navigation,
                browse.move_to(Point::new(0.0, height)),
                tools.move_to(Point::new(width - tools_width, 0.0)),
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
        let bounds = layout.bounds();
        let browse_top =
            layout.children().nth(1).expect("Browse row").bounds().y;
        for y in [browse_top - 1.0, bounds.y + bounds.height - 1.0] {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle::new(
                        Point::new(bounds.x, y),
                        Size::new(bounds.width, 1.0),
                    ),
                    ..Default::default()
                },
                ferrex_player_kit::tone::seam_strong(),
            );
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
/// What has the keyboard, and the areas around it that scroll.
struct Target {
    bounds: Rectangle,
    path: Vec<Scroll>,
}
#[derive(Default)]
struct Query {
    target: Option<Target>,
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
        _: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn iced::advanced::widget::operation::Focusable,
    ) {
        if self.target.is_none() && state.is_focused() {
            self.target = Some(Target {
                bounds,
                path: self.path.clone(),
            });
        }
    }
}
struct Reveal(Vec<(Id, f32)>);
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
        let found = self.0.iter().find(|(target, _)| Some(target) == id);
        if let Some((_, x)) = found {
            state.scroll_to(iced::widget::scrollable::AbsoluteOffset {
                x: Some(*x),
                y: None,
            });
        }
    }
}
fn reveal(
    content: &mut Element<'_, UiMessage>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
) {
    let mut query = Query::default();
    content
        .as_widget_mut()
        .operate(tree, layout, renderer, &mut query);
    let Some(target) = query.target else {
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
        if let Some(id) = scroll.id {
            offsets.push((id, x));
        }
        bounds.x -= x;
    }
    content.as_widget_mut().operate(
        tree,
        layout,
        renderer,
        &mut Reveal(offsets),
    );
}
/// Tells how high the header is, and scrolls what has the keyboard into view.
pub fn host<'a>(
    content: Element<'a, UiMessage>,
    measured: impl Fn(f32) -> UiMessage + 'a,
) -> Element<'a, UiMessage> {
    Element::new(Host {
        content,
        measured: Box::new(measured),
    })
}
struct Host<'a> {
    content: Element<'a, UiMessage>,
    measured: Box<dyn Fn(f32) -> UiMessage + 'a>,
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
        vec![Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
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
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            operation,
        );
        reveal(&mut self.content, &mut tree.children[0], layout, renderer);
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
        if (state.published - height).abs() > 0.25 {
            state.published = height;
            shell.publish((self.measured)(height));
        }
        reveal(&mut self.content, &mut tree.children[0], layout, renderer);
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
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
