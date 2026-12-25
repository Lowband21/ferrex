//! A square dialog over everything else.

use crate::action::Action;
use crate::bar::bar;
use crate::focus::{complete, holds_focus, next, on, previous, run};
use crate::label::prose;
use crate::modal_scope::optional_modal_scope;
use crate::paint::{self, Edges, Paint};
use crate::surface::surface;
use crate::tokens::{Ink, Kit, Type, space, tone};
use iced::advanced::text::IntoFragment;
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, input_method, layout,
    mouse, overlay, renderer,
};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::Column;
use iced::{
    Color, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme,
    Vector, touch, window,
};
use std::borrow::Cow;

/// A question or a small form that has to be dealt with first.
///
/// Show it with [`over`]. It never grows beyond the window: a long body
/// scrolls, and its actions stay in view.
pub fn dialog<'a, Message: 'a>(
    kit: &Kit,
    title: impl IntoFragment<'a>,
    on_cancel: Message,
) -> Dialog<'a, Message> {
    Dialog {
        kit: *kit,
        title: title.into_fragment(),
        body: Vec::new(),
        actions: Vec::new(),
        on_cancel,
        first: None,
        width: 460.0,
    }
}

/// See [`dialog`].
pub struct Dialog<'a, Message> {
    kit: Kit,
    title: Cow<'a, str>,
    body: Vec<Element<'a, Message>>,
    actions: Vec<Action<'a, Message>>,
    on_cancel: Message,
    first: Option<Id>,
    width: f32,
}

crate::opaque_debug!(Dialog);

impl<'a, Message: 'a> Dialog<'a, Message> {
    /// Adds a paragraph.
    #[must_use]
    pub fn say(mut self, words: impl IntoFragment<'a>) -> Self {
        let words = prose(&self.kit, words, Type::Body, Ink::Soft);
        self.body.push(words.into());
        self
    }

    /// Adds anything else, such as an input.
    #[must_use]
    pub fn push(mut self, part: impl Into<Element<'a, Message>>) -> Self {
        self.body.push(part.into());
        self
    }

    /// Adds an action. They share the width of the dialog, and the last one
    /// should be the one that goes ahead.
    #[must_use]
    pub fn action(mut self, action: Action<'a, Message>) -> Self {
        self.actions.push(action);
        self
    }

    /// Puts the keyboard on the control with this ID when the dialog opens.
    /// For anything that cannot be undone, take the harmless one.
    #[must_use]
    pub fn starts_on(self, id: impl Into<Id>) -> Self {
        Self {
            first: Some(id.into()),
            ..self
        }
    }

    /// Its width in units. The default is 460.
    #[must_use]
    pub fn width(self, units: f32) -> Self {
        Self {
            width: units,
            ..self
        }
    }
}

/// Shows a dialog over a page, or only the page.
///
/// While there is a dialog the page neither feels the pointer nor the
/// keyboard. Tab goes around inside the dialog, and Escape cancels. The page
/// keeps its state when a dialog opens and closes.
pub fn over<'a, Message: Clone + 'static>(
    page: impl Into<Element<'a, Message>>,
    dialog: Option<Dialog<'a, Message>>,
) -> Element<'a, Message> {
    let cancel = dialog.as_ref().map(|dialog| dialog.on_cancel.clone());
    let content = dialog.map(Element::from);
    optional_modal_scope(
        page,
        content,
        move |key, modifiers, repeat, composing| {
            let escape = matches!(key, Key::Named(Named::Escape));
            (escape && modifiers.is_empty() && !repeat && !composing)
                .then(|| cancel.clone())
                .flatten()
        },
    )
}

impl<'a, Message: Clone + 'static> From<Dialog<'a, Message>>
    for Element<'a, Message>
{
    fn from(dialog: Dialog<'a, Message>) -> Self {
        let kit = dialog.kit;
        let body = Column::with_children(dialog.body)
            .spacing(kit.px(space::GAP))
            .width(Length::Fill);
        let body = surface(Paint::none(), body)
            .padding(kit.pad(16.0, space::EDGE))
            .width(Length::Fill);
        let actions = crate::action::footer(&kit, dialog.actions);
        Element::new(Window {
            kit,
            children: [
                bar(&kit, dialog.title).into(),
                crate::scroll::scroll(&kit, body)
                    .height(Length::Shrink)
                    .into(),
                actions.into(),
            ],
            width: dialog.width,
            first: dialog.first,
        })
    }
}

/// The frame of a dialog in the middle of the window, with a veil behind it.
struct Window<'a, Message> {
    kit: Kit,
    /// Title, body and actions.
    children: [Element<'a, Message>; 3],
    width: f32,
    first: Option<Id>,
}

#[derive(Default)]
struct State {
    /// Whether the keyboard was placed when the dialog opened.
    placed: bool,
    /// Whether a letter is being put together from several keys.
    composing: bool,
}

impl<Message> Window<'_, Message> {
    fn frame(layout: Layout<'_>) -> Rectangle {
        let bounds = |index: usize| layout.child(index).bounds();
        bounds(0).union(&bounds(1)).union(&bounds(2)).expand(1.0)
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Window<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let size = limits.max();
        let margin = self.kit.px(space::WIDE);
        let room = Size::new(
            (size.width - 2.0 * margin).max(0.0),
            (size.height - 2.0 * margin).max(0.0),
        );
        let width = self.kit.px(self.width).min(room.width);
        let mut place = |index: usize, height: f32| {
            self.children[index].as_widget_mut().layout(
                &mut tree.children[index],
                renderer,
                &layout::Limits::with_compression(
                    Size::new(width, 0.0),
                    Size::new(width, height.max(0.0)),
                    Size::new(false, true),
                ),
            )
        };
        // The actions take their room first, the body gets what is left.
        let actions = place(2, room.height);
        let title = place(0, room.height - actions.size().height);
        let left = room.height - actions.size().height - title.size().height;
        let body = place(1, left);
        let tall =
            title.size().height + body.size().height + actions.size().height;
        // A little above the middle looks like the middle.
        let x = ((size.width - width) / 2.0).round();
        let y = ((size.height - tall) * 0.44)
            .max(margin.min(((size.height - tall) / 2.0).max(0.0)));
        let mut y = y.round();
        let nodes = [title, body, actions]
            .into_iter()
            .map(|node| {
                let height = node.size().height;
                let node = node.move_to(Point::new(x, y));
                y += height;
                node
            })
            .collect();
        layout::Node::with_children(size, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        crate::arrange::operate(
            &mut self.children,
            tree,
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
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let pressed = matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(_))
                | Event::Touch(touch::Event::FingerPressed { .. })
        );
        if pressed && !cursor.is_over(Self::frame(layout)) {
            // A press beside the dialog does nothing at all. The control that
            // has the keyboard would take it as a reason to give it up.
            shell.capture_event();
            return;
        }
        crate::arrange::update(
            &mut self.children,
            tree,
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::InputMethod(event) => {
                state.composing = matches!(
                    event,
                    input_method::Event::Preedit(text, _) if !text.is_empty()
                );
            }
            // The page behind never hears of a key. So the dialog moves the
            // keyboard itself, among its own controls.
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(Named::Tab),
                modifiers,
                ..
            }) if !shell.is_event_captured() => {
                let walks = !state.composing
                    && (*modifiers - keyboard::Modifiers::SHIFT).is_empty();
                let walk = |operation: &mut dyn Operation| {
                    crate::arrange::operate(
                        &mut self.children,
                        tree,
                        layout,
                        renderer,
                        operation,
                    );
                };
                if walks && modifiers.shift() {
                    complete(previous::<()>(), walk);
                } else if walks {
                    complete(next::<()>(), walk);
                }
                shell.capture_event();
                shell.request_redraw();
                return;
            }
            _ => {}
        }
        let state = tree.state.downcast_mut::<State>();
        let drawn =
            matches!(event, Event::Window(window::Event::RedrawRequested(_)));
        if state.placed || !drawn {
            return;
        }
        state.placed = true;
        let Some(first) = &self.first else { return };
        let parts = self.children.iter_mut().zip(&mut tree.children);
        let held = parts.enumerate().any(|(index, (child, tree))| {
            holds_focus(child, tree, layout.child(index), renderer)
        });
        if held {
            return;
        }
        let parts = self.children.iter_mut().zip(&mut tree.children);
        for (index, (child, tree)) in parts.enumerate() {
            let target = on::<()>(first.clone());
            run(child, tree, layout.child(index), renderer, target);
        }
        shell.request_redraw();
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        crate::arrange::interaction(
            &self.children,
            tree,
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let kit = &self.kit;
        // The page stays recognizable behind the veil.
        let veil = crate::color::veil(tone::PANEL, Color::BLACK, 0.55);
        paint::quad(renderer, layout.bounds(), veil);
        let frame = Self::frame(layout);
        paint::float(renderer, frame, kit.px(20.0));
        Paint::fill(tone::RAISED)
            .edges(Edges::all(tone::SEAM_STRONG))
            .draw(renderer, frame);
        let style = renderer::Style {
            text_color: kit.ink(Ink::Text),
        };
        renderer.with_layer(*viewport, |renderer| {
            crate::arrange::draw(
                &self.children,
                tree,
                renderer,
                theme,
                &style,
                layout,
                cursor,
                viewport,
            );
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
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
