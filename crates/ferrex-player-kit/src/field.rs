//! Inputs, each cut into the surface as a well.

use crate::arrange::joined;
use crate::color::mix;
use crate::focus::holds_input;
use crate::label::{icon, label, prose};
use crate::paint::{self, Edges, Paint, Side, outline};
use crate::press::press;
use crate::surface::surface;
use crate::tip::tip;
use crate::tokens::{Ink, Kit, Type, height, space, tone};
use iced::advanced::text::{IntoFragment, LineHeight};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
};
use iced::font::Weight;
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{Column, Row, row, stack, text_input};
use iced::{
    Alignment, Border, Color, Element, Event, Length, Padding, Rectangle,
    Renderer, Size, Theme, Vector,
};
use lucide_icons::Icon;
use std::borrow::Cow;

/// An input for text.
pub fn text<'a, Message: 'a>(kit: &Kit, value: &'a str) -> Field<'a, Message> {
    Field::new(kit, value, Kind::Text)
}

/// An input for a number, with its unit in a cell of its own.
///
/// The value stays text, so that nothing is lost while it is being typed. The
/// up and down keys report steps through [`Field::on_step`].
pub fn number<'a, Message: 'a>(
    kit: &Kit,
    value: &'a str,
    unit: impl IntoFragment<'a>,
) -> Field<'a, Message> {
    Field::new(kit, value, Kind::Number(unit.into_fragment()))
        .width(kit.px(170.0))
}

/// An input for a key or a password. It shows dots until the user asks to see
/// it, which `on_reveal` reports. The caller keeps whether it is `shown`.
pub fn secret<'a, Message: 'a>(
    kit: &Kit,
    value: &'a str,
    shown: bool,
    on_reveal: Message,
) -> Field<'a, Message> {
    Field::new(kit, value, Kind::Secret { shown, on_reveal })
}

/// An input for a folder or a file on the server, joined with a button that
/// opens a browser for it.
pub fn path<'a, Message: 'a>(
    kit: &Kit,
    value: &'a str,
    on_browse: Message,
) -> Field<'a, Message> {
    Field::new(kit, value, Kind::Path { on_browse })
}

/// A search that fills a cell of the header.
pub fn search<'a, Message: 'a>(
    kit: &Kit,
    value: &'a str,
    placeholder: &'a str,
) -> Field<'a, Message> {
    Field::new(kit, value, Kind::Search)
        .placeholder(placeholder)
        .icon(Icon::Search)
}

enum Kind<'a, Message> {
    Text,
    Number(Cow<'a, str>),
    Secret { shown: bool, on_reveal: Message },
    Path { on_browse: Message },
    Search,
}

/// An input, see [`text`], [`number`], [`secret`], [`path`] and [`search`].
pub struct Field<'a, Message> {
    kit: Kit,
    value: &'a str,
    placeholder: &'a str,
    kind: Kind<'a, Message>,
    icon: Option<Icon>,
    hint: Option<Cow<'a, str>>,
    on_input: Option<Box<dyn Fn(String) -> Message + 'a>>,
    on_submit: Option<Message>,
    on_step: Option<Box<dyn Fn(i32) -> Message + 'a>>,
    id: Option<Id>,
    width: Length,
    locked: bool,
    problem: Option<Cow<'a, str>>,
}

crate::opaque_debug!(Field);

impl<'a, Message> Field<'a, Message> {
    fn new(kit: &Kit, value: &'a str, kind: Kind<'a, Message>) -> Self {
        Self {
            kit: *kit,
            value,
            placeholder: "",
            kind,
            icon: None,
            hint: None,
            on_input: None,
            on_submit: None,
            on_step: None,
            id: None,
            width: Length::Fill,
            locked: false,
            problem: None,
        }
    }

    /// What it shows while it is empty.
    #[must_use]
    pub fn placeholder(self, placeholder: &'a str) -> Self {
        Self {
            placeholder,
            ..self
        }
    }

    /// Puts a sign at its left.
    #[must_use]
    pub fn icon(self, icon: Icon) -> Self {
        Self {
            icon: Some(icon),
            ..self
        }
    }

    /// Shows a key cap after the placeholder of a search: the shortcut that
    /// leads here.
    #[must_use]
    pub fn shortcut(self, keys: impl IntoFragment<'a>) -> Self {
        Self {
            hint: Some(keys.into_fragment()),
            ..self
        }
    }

    /// Reports the text whenever it changes. Without this it is read-only.
    #[must_use]
    pub fn on_input(self, input: impl Fn(String) -> Message + 'a) -> Self {
        Self {
            on_input: Some(Box::new(input)),
            ..self
        }
    }

    /// Reports the Enter key.
    #[must_use]
    pub fn on_submit(self, message: Message) -> Self {
        Self {
            on_submit: Some(message),
            ..self
        }
    }

    /// Reports the up and down keys as 1 and -1, and as 10 and -10 with Shift.
    #[must_use]
    pub fn on_step(self, step: impl Fn(i32) -> Message + 'a) -> Self {
        Self {
            on_step: Some(Box::new(step)),
            ..self
        }
    }

    /// Names it, so that the keyboard can be sent here.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            id: Some(id.into()),
            ..self
        }
    }

    /// Its width. By default it takes the room there is.
    #[must_use]
    pub fn width(self, width: impl Into<Length>) -> Self {
        Self {
            width: width.into(),
            ..self
        }
    }

    /// Shows a lock and cannot be changed, because the value is fixed
    /// elsewhere.
    #[must_use]
    pub fn locked(self, locked: bool) -> Self {
        Self { locked, ..self }
    }

    /// Says below the field, on as many lines as it takes, why its value
    /// cannot be used.
    #[must_use]
    pub fn problem(self, problem: Option<impl IntoFragment<'a>>) -> Self {
        Self {
            problem: problem.map(IntoFragment::into_fragment),
            ..self
        }
    }
}

impl<'a, Message: Clone + 'static> Field<'a, Message> {
    /// The input itself. It reaches to the edges of the well, so that a press
    /// anywhere in the well lands in it.
    fn input(&mut self, padding: Padding) -> Element<'a, Message> {
        let kit = self.kit;
        if self.locked {
            let value = row![
                label(&kit, self.value).ink(Ink::Soft),
                icon(&kit, Icon::Lock).ink(Ink::Dim),
            ]
            .spacing(kit.px(space::SMALL))
            .align_y(Alignment::Center);
            return surface(Paint::none(), value)
                .padding(padding)
                .width(Length::Fill)
                .into();
        }
        let strong = matches!(self.kind, Kind::Number(_));
        let hidden = matches!(self.kind, Kind::Secret { shown: false, .. });
        let weight = if strong {
            Weight::Semibold
        } else {
            Weight::Normal
        };
        let (size, line) = kit.type_size(Type::Body);
        let search = matches!(self.kind, Kind::Search);
        // A search shows its placeholder together with its shortcut.
        let placeholder = if search { "" } else { self.placeholder };
        let input = text_input(placeholder, self.value)
            .font(Kit::font(weight))
            .size(size)
            .line_height(LineHeight::Absolute(line.into()))
            .padding(padding)
            .secure(hidden)
            .on_input_maybe(self.on_input.take())
            .on_submit_maybe(self.on_submit.take())
            .style(move |_, status| style(&kit, status));
        let input = match self.id.take() {
            Some(id) => input.id(id),
            None => input,
        };
        if !search {
            return input.into();
        }
        let mut words: Vec<Element<'a, Message>> = Vec::new();
        // The layer stays when there is nothing to say. Without it the first
        // letter would replace the input by a new one without the keyboard.
        if self.value.is_empty() {
            words.push(label(&kit, self.placeholder).ink(Ink::Dim).into());
            if let Some(keys) = self.hint.take() {
                let keys = surface(Paint::none(), key_cap(&kit, keys))
                    .padding(Padding::ZERO.left(kit.px(10.0)));
                words.push(keys.into());
            }
        }
        let words = surface(Paint::none(), joined(words)).padding(padding);
        stack![input, words].into()
    }

    fn view(mut self) -> Element<'a, Message> {
        let kit = self.kit;
        let flat = matches!(self.kind, Kind::Search);
        let tall = if flat {
            height::HEADER - 1.0
        } else {
            height::CONTROL - 2.0
        };
        let (_, line) = kit.type_size(Type::Body);
        let around = ((kit.px(tall) - line) / 2.0).floor().max(0.0);
        let side = kit.px(if flat { space::EDGE } else { 12.0 });
        let sign = self.icon.map(|sign| {
            surface(Paint::none(), icon(&kit, sign).ink(Ink::Dim))
                .padding(Padding::ZERO.left(side))
        });
        let input = self.input(Padding {
            top: around,
            right: kit.px(space::SMALL),
            bottom: around,
            left: if sign.is_some() { kit.px(10.0) } else { side },
        });
        // The cell at the right end, with a line before it.
        let end: Option<Element<'a, Message>> = match self.kind {
            Kind::Text | Kind::Search => None,
            Kind::Number(unit) if unit.is_empty() => None,
            Kind::Number(unit) => Some(
                surface(
                    Paint::none(),
                    label(&kit, unit).size(Type::Small).ink(Ink::Dim),
                )
                .padding(kit.pad(0.0, 12.0))
                .height(Length::Fill)
                .align_y(Alignment::Center)
                .edge(Side::Left, tone::SEAM_STRONG)
                .into(),
            ),
            Kind::Secret { shown, on_reveal } => {
                let (sign, word) = if shown {
                    (Icon::EyeOff, "Hide")
                } else {
                    (Icon::Eye, "Show")
                };
                let button = cell(&kit, icon(&kit, sign), word, on_reveal);
                Some(tip(&kit, button, word).into())
            }
            Kind::Path { on_browse } if !self.locked => {
                let word = label(&kit, "Browse").size(Type::Small).medium();
                Some(cell(&kit, word, "Browse", on_browse))
            }
            Kind::Path { .. } => None,
        };
        let content = Row::new()
            .push(sign)
            .push(input)
            .push(end)
            .height(Length::Fill)
            .align_y(Alignment::Center);
        let well = Well {
            kit,
            content: content.into(),
            width: self.width,
            height: if flat {
                Length::Fill
            } else {
                Length::Fixed(kit.px(height::CONTROL))
            },
            flat,
            problem: self.problem.is_some(),
            on_step: self.on_step,
        };
        if flat {
            return well.into();
        }
        let words = self.problem.map(|problem| {
            let sign = icon(&kit, Icon::TriangleAlert)
                .size(13.0)
                .ink(Ink::Attention);
            row![
                // In the middle of the first line.
                surface(Paint::none(), sign)
                    .padding(Padding::ZERO.top(kit.px(1.5))),
                prose(&kit, problem, Type::Fine, Ink::Attention)
                    .width(Length::Fill),
            ]
            .spacing(kit.px(6.0))
        });
        // Also without a problem, so that the input stays the same one while
        // it is being corrected.
        Column::new()
            .push(well)
            .push(words)
            .spacing(kit.px(space::TINY))
            .width(self.width)
            .into()
    }
}

/// A button at the right end of a field.
fn cell<'a, Message: Clone + 'static>(
    kit: &Kit,
    content: impl Into<Element<'a, Message>>,
    name: &str,
    on_press: Message,
) -> Element<'a, Message> {
    let kit = *kit;
    press(&kit, content, move |status| {
        let fill = match (status.pressed, status.hovered) {
            (true, _) => Some(tone::PRESSED),
            (_, true) => Some(tone::HOVER),
            _ => None,
        };
        Paint {
            fill,
            edges: Edges::on(Side::Left, tone::SEAM_STRONG),
            text: Some(kit.ink(Ink::Soft)),
            ..Paint::default()
        }
    })
    .padding(kit.pad(0.0, 10.0))
    .height(Length::Fill)
    .named(name)
    .on_press(on_press)
    .into()
}

/// A key as it is printed on the keyboard.
pub fn key_cap<'a, Message: 'a>(
    kit: &Kit,
    keys: impl IntoFragment<'a>,
) -> Element<'a, Message> {
    surface(
        Paint::none(),
        label(kit, keys).size(Type::Label).ink(Ink::Dim),
    )
    .padding(kit.pad(1.0, 6.0))
    .outline(tone::SEAM_STRONG)
    .into()
}

fn style(kit: &Kit, status: text_input::Status) -> text_input::Style {
    let value = if status == text_input::Status::Disabled {
        Ink::Soft
    } else {
        Ink::Text
    };
    text_input::Style {
        background: Color::TRANSPARENT.into(),
        border: Border::default(),
        icon: kit.ink(Ink::Dim),
        placeholder: kit.ink(Ink::Dim),
        value: kit.ink(value),
        // Dark enough for the text on it with any accent.
        selection: mix(tone::WELL, kit.mark(), 0.34),
    }
}

impl<'a, Message: Clone + 'static> From<Field<'a, Message>>
    for Element<'a, Message>
{
    fn from(field: Field<'a, Message>) -> Self {
        field.view()
    }
}

/// The well around an input. Its outline follows the input inside.
pub(crate) struct Well<'a, Message> {
    pub kit: Kit,
    pub content: Element<'a, Message>,
    pub width: Length,
    pub height: Length,
    /// Lies flat in a bar instead of being cut into a panel.
    pub flat: bool,
    pub problem: bool,
    pub on_step: Option<Box<dyn Fn(i32) -> Message + 'a>>,
}

#[derive(Debug, Default)]
struct State {
    editing: bool,
    hovered: bool,
}

impl<Message> Widget<Message, Theme, Renderer> for Well<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let edge = if self.flat { 0.0 } else { 1.0 };
        layout::padded(limits, self.width, self.height, edge, |limits| {
            self.content.as_widget_mut().layout(
                &mut tree.children[0],
                renderer,
                &limits.loose(),
            )
        })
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
            layout.child(0),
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
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.child(0),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        let editing = holds_input(
            &mut self.content,
            &mut tree.children[0],
            layout.child(0),
            renderer,
        );
        let state = tree.state.downcast_mut::<State>();
        let hovered = cursor.is_over(layout.bounds());
        if state.editing != editing || state.hovered != hovered {
            *state = State { editing, hovered };
            shell.request_redraw();
        }
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(key),
            modifiers,
            ..
        }) = event
            && let Some(on_step) = &self.on_step
            && editing
            && !shell.is_event_captured()
        {
            let far = if modifiers.shift() { 10 } else { 1 };
            let step = match key {
                Named::ArrowUp => far,
                Named::ArrowDown => -far,
                Named::PageUp => 10,
                Named::PageDown => -10,
                _ => return,
            };
            shell.publish(on_step(step));
            shell.capture_event();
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
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout.child(0),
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
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<State>();
        let kit = &self.kit;
        if !self.flat {
            Paint::well().draw(renderer, bounds);
        }
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout.child(0),
            cursor,
            viewport,
        );
        if state.editing {
            paint::ring(renderer, bounds, kit);
        } else if self.problem {
            outline(renderer, bounds, 1.0, kit.ink(Ink::Attention));
        } else if !self.flat {
            let line = if state.hovered {
                mix(tone::SEAM_STRONG, kit.ink(Ink::Dim), 0.5)
            } else {
                tone::SEAM_STRONG
            };
            outline(renderer, bounds, 1.0, line);
        }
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
            &mut tree.children[0],
            layout.child(0),
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Well<'a, Message>> for Element<'a, Message> {
    fn from(well: Well<'a, Message>) -> Self {
        Self::new(well)
    }
}
