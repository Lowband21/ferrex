//! Observe the existing native section's actual layout, without changing it.
//! This uses the same Widget/Shell measurement seam as Browse's native host.
use iced::advanced::Renderer as _;
use iced::advanced::{
    Clipboard, Layout, Shell, Widget,
    layout::{Limits, Node},
    mouse, overlay, renderer,
    widget::{Operation, Tree, tree},
};
use iced::{Element, Event, Length, Rectangle, Size, Vector, widget::Id};

pub fn height<'a, Message: 'a>(
    content: Element<'a, Message>,
    key: String,
    measured: impl Fn(f32) -> Message + 'a,
) -> Element<'a, Message> {
    height_at_least(content, key, 0.0, measured)
}

/// Preserve a solved minimum band height while allowing native wrapped text
/// to expand it. The observation remains the actual native layout height.
pub fn height_at_least<'a, Message: 'a>(
    content: Element<'a, Message>,
    key: String,
    minimum: f32,
    measured: impl Fn(f32) -> Message + 'a,
) -> Element<'a, Message> {
    observe_height(content, key, minimum, move |height| Some(measured(height)))
}

/// Suspend a receipt without replacing its native content/widget tree.
pub fn observe_height<'a, Message: 'a>(
    content: Element<'a, Message>,
    key: String,
    minimum: f32,
    measured: impl Fn(f32) -> Option<Message> + 'a,
) -> Element<'a, Message> {
    Element::new(Measure {
        content,
        key,
        minimum,
        measured: Box::new(measured),
        reveal: None,
    })
}

/// Reveal the native group when it fits; otherwise reveal its existing action
/// shelf. Both rectangles come from this same widget tree, without another
/// stored focus/scroll decision or a competing asynchronous layout receipt.
pub fn reveal_group<'a, Message: 'a>(
    content: Element<'a, Message>,
    target: Option<(Id, Id)>,
    viewport_height: f32,
) -> Element<'a, Message> {
    Element::new(Measure {
        content,
        key: String::new(),
        minimum: 0.0,
        measured: Box::new(|_| None),
        reveal: target.map(|(id, fallback)| RevealTarget::Group {
            id,
            fallback,
            viewport_height,
        }),
    })
}

/// A subregion of a tight native widget, expressed in its own normalized
/// coordinates. The existing poster menu owns these row coordinates.
pub fn reveal_fraction<'a, Message: 'a>(
    content: Element<'a, Message>,
    target: Option<(Id, Rectangle)>,
) -> Element<'a, Message> {
    Element::new(Measure {
        content,
        key: String::new(),
        minimum: 0.0,
        measured: Box::new(|_| None),
        reveal: target.map(|(id, fraction)| RevealTarget::Fraction {
            id,
            fraction,
            frame: None,
        }),
    })
}

/// Visible read-only focus on a measured part of one existing text widget.
pub fn focus_fraction<'a, Message: 'a>(
    content: Element<'a, Message>,
    target: Option<(Id, Rectangle)>,
    scale: f32,
) -> Element<'a, Message> {
    Element::new(Measure {
        content,
        key: String::new(),
        minimum: 0.0,
        measured: Box::new(|_| None),
        reveal: target.map(|(id, fraction)| RevealTarget::Fraction {
            id,
            fraction,
            frame: Some(scale),
        }),
    })
}

fn fraction_bounds(
    native: Rectangle,
    fraction: Rectangle,
    frame: Option<f32>,
) -> Rectangle {
    let padding = frame.map_or(0.0, |scale| 4.0 * scale);
    Rectangle {
        x: native.x + native.width * fraction.x - padding,
        y: native.y + native.height * fraction.y - padding,
        width: native.width * fraction.width + 2.0 * padding,
        height: native.height * fraction.height + 2.0 * padding,
    }
}

enum RevealTarget {
    Group {
        id: Id,
        fallback: Id,
        viewport_height: f32,
    },
    Fraction {
        id: Id,
        fraction: Rectangle,
        frame: Option<f32>,
    },
}

struct ContainerBounds<'a> {
    id: &'a Id,
    bounds: Option<Rectangle>,
}

impl Operation for ContainerBounds<'_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(self.id) {
            self.bounds = Some(bounds);
        }
    }
}

struct Measure<'a, Message> {
    content: Element<'a, Message>,
    key: String,
    minimum: f32,
    measured: Box<dyn Fn(f32) -> Option<Message> + 'a>,
    reveal: Option<RevealTarget>,
}
#[derive(Default)]
struct State {
    key: String,
    height: Option<f32>,
}
impl<Message> Widget<Message, iced::Theme, iced::Renderer>
    for Measure<'_, Message>
{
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
        if let Some(reveal) = &self.reveal {
            let (id, bounds) = match reveal {
                RevealTarget::Group {
                    id,
                    fallback,
                    viewport_height,
                } => {
                    let group = layout.bounds();
                    let bounds = if group.height <= *viewport_height {
                        Some(group)
                    } else {
                        let mut fallback = ContainerBounds {
                            id: fallback,
                            bounds: None,
                        };
                        self.content.as_widget_mut().operate(
                            &mut tree.children[0],
                            layout,
                            renderer,
                            &mut fallback,
                        );
                        fallback.bounds
                    };
                    (id, bounds)
                }
                RevealTarget::Fraction {
                    id,
                    fraction,
                    frame,
                } => {
                    let native = layout.bounds();
                    (id, Some(fraction_bounds(native, *fraction, *frame)))
                }
            };
            if let Some(bounds) = bounds {
                operation.container(Some(id), bounds);
            }
            operation.traverse(&mut |operation| {
                self.content.as_widget_mut().operate(
                    &mut tree.children[0],
                    layout,
                    renderer,
                    operation,
                );
            });
        } else {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                operation,
            );
        }
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let height = layout.bounds().height;
        let state = tree.state.downcast_mut::<State>();
        if height.is_finite()
            && state.height.is_none_or(|old| (old - height).abs() > 0.25)
        {
            state.height = Some(height);
            if let Some(message) = (self.measured)(height) {
                shell.publish(message);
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
        if let Some(RevealTarget::Fraction {
            fraction,
            frame: Some(scale),
            ..
        }) = &self.reveal
        {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: fraction_bounds(
                        layout.bounds(),
                        *fraction,
                        Some(*scale),
                    ),
                    border: iced::Border {
                        color: super::PRIMARY,
                        width: 3.0 * scale,
                        radius: (4.0 * scale).into(),
                    },
                    ..Default::default()
                },
                iced::Color::TRANSPARENT,
            );
        }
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
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>>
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

/// A presentation receipt is valid only for the current native scene and
/// viewport. This carries no focus state; the caller checks its existing owner.
#[derive(Debug, Clone)]
pub struct LayoutWitness {
    binding: crate::domains::ui::shell_ui::tenfoot::ControllerBinding,
    authority: crate::common::messages::ContentTaskAuthority,
    width: u32,
    height: u32,
    scale: u32,
}
impl LayoutWitness {
    pub fn capture(state: &crate::state::State) -> Option<Self> {
        let binding =
            crate::domains::ui::shell_ui::tenfoot::controller_binding(state)?;
        if state
            .windows
            .get(crate::domains::ui::windows::WindowKind::Main)
            != Some(binding.window)
        {
            return None;
        }
        let authority =
            crate::common::messages::ContentTaskAuthority::capture(state)
                .filter(|authority| authority.is_current(state))?;
        Some(Self {
            binding,
            authority,
            width: state.window_size.width.to_bits(),
            height: state.window_size.height.to_bits(),
            scale: state.domains.ui.state.size_provider.scale.to_bits(),
        })
    }
    pub fn is_current(&self, state: &crate::state::State) -> bool {
        crate::domains::ui::shell_ui::tenfoot::controller_binding(state)
            == Some(self.binding)
            && self.authority.is_current(state)
            && self.width == state.window_size.width.to_bits()
            && self.height == state.window_size.height.to_bits()
            && self.scale
                == state.domains.ui.state.size_provider.scale.to_bits()
    }
    pub fn key(&self) -> String {
        format!(
            "{:?}:{}:{}:{}",
            self.binding, self.width, self.height, self.scale
        )
    }
}
