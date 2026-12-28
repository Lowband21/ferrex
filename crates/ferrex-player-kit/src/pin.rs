//! An input for a PIN, with a cell for every digit.

use crate::action::{Action, Setting};
use crate::arrange::{Arranged, joined};
use crate::color::mix;
use crate::focus::{holds_input, run};
use crate::label::label;
use crate::paint::{self, Paint, outline, quad};
use crate::tokens::{Ink, Kit, Type, space, tone};
use iced::advanced::text::LineHeight;
use iced::advanced::widget::operation::TextInput;
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, mouse, renderer,
};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::text_input;
use iced::{
    Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, touch,
};
use std::ops::RangeInclusive;

/// An input for a PIN: a cell for every digit that it has to have, and more
/// of them once it gets longer than that.
///
/// A digit shows as a mark. Anything but digits is left out, unless
/// [`Pin::letters`] lets it through. What is typed goes to the end, because
/// nobody could see where else it went. It takes the place of what is there
/// after somebody marked all of that, and so does a whole PIN from the
/// clipboard.
pub fn pin<'a, Message: 'a>(
    kit: &Kit,
    value: &'a str,
    digits: RangeInclusive<usize>,
) -> Pin<'a, Message> {
    Pin {
        kit: *kit,
        value,
        digits,
        letters: false,
        code: false,
        on_input: None,
        on_submit: None,
        id: None,
        then: None,
    }
}

/// See [`pin`].
pub struct Pin<'a, Message> {
    kit: Kit,
    value: &'a str,
    digits: RangeInclusive<usize>,
    letters: bool,
    code: bool,
    on_input: Option<Box<dyn Fn(String) -> Message + 'a>>,
    on_submit: Option<Message>,
    id: Option<Id>,
    then: Option<Action<'a, Message>>,
}

crate::opaque_debug!(Pin);

impl<'a, Message> Pin<'a, Message> {
    /// Takes letters and signs as well.
    #[must_use]
    pub fn letters(self, letters: bool) -> Self {
        Self { letters, ..self }
    }

    /// Takes a code of letters and digits that is no secret, so it shows.
    /// What parts its groups may be pasted with it.
    #[must_use]
    pub fn code(self) -> Self {
        Self { code: true, ..self }
    }

    /// Reports the PIN whenever it changes, and only then: whoever gets a
    /// whole one may send it at once.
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

    /// Names it, so that the keyboard can be sent here.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            id: Some(id.into()),
            ..self
        }
    }

    /// Puts what happens with it right behind the cells, as high as they are.
    #[must_use]
    pub fn then(self, action: Action<'a, Message>) -> Self {
        Self {
            then: Some(action),
            ..self
        }
    }
}

impl<'a, Message: Clone + 'static> From<Pin<'a, Message>>
    for Element<'a, Message>
{
    fn from(pin: Pin<'a, Message>) -> Self {
        let kit = pin.kit;
        let least = (*pin.digits.start()).max(1);
        let most = (*pin.digits.end()).max(least);
        let shown = pin.code;
        let signs = pin.value.chars().take(most).map(|one| {
            let one = if shown {
                one.to_string()
            } else {
                String::new()
            };
            label(&kit, one).size(Type::Title).strong().into()
        });
        let mut cells = Cells {
            kit,
            value: pin.value.to_owned(),
            least,
            most,
            letters: pin.letters,
            shown,
            on_input: pin.on_input,
            on_submit: pin.on_submit,
            id: pin.id,
            children: Vec::new(),
        };
        cells.children.push(cells.input());
        cells.children.extend(signs);
        let cells = Element::new(cells);
        let Some(then) = pin.then else {
            return cells;
        };
        let then = joined([then.view(Setting::Grouped)])
            .line(tone::seam_strong())
            .around()
            .height(kit.px(TALL));
        Element::new(Arranged {
            kit,
            children: vec![cells, then.into()],
            rule: behind,
            cells: None,
        })
    }
}

/// The action keeps its width, and the cells get narrower where there is too
/// little room for both.
fn behind(kit: &Kit, sizes: &[Size], room: f32) -> Vec<Rectangle> {
    let (cells, then) = (sizes[0], sizes[1].width);
    let gap = kit.px(space::SMALL);
    let wide = cells.width.min((room - gap - then).max(0.0));
    let place = |x, width| Rectangle {
        x,
        y: 0.0,
        width,
        height: cells.height,
    };
    vec![place(0.0, wide), place(wide + gap, then)]
}

/// The height and the width of a cell in units.
const TALL: f32 = 48.0;
const WIDE: f32 = 44.0;

/// The cells in place of the input below them, which itself never shows.
struct Cells<'a, Message> {
    kit: Kit,
    value: String,
    least: usize,
    most: usize,
    letters: bool,
    shown: bool,
    on_input: Option<Box<dyn Fn(String) -> Message + 'a>>,
    on_submit: Option<Message>,
    id: Option<Id>,
    /// The input, and then the sign in each filled cell.
    children: Vec<Element<'a, Typed>>,
}

/// What the input says. The cells decide what becomes of it.
#[derive(Debug, Clone)]
enum Typed {
    Text(String),
    Enter,
}

#[derive(Debug, Default)]
struct State {
    editing: bool,
    hovered: bool,
    /// All of it is marked, so what is typed next takes its place.
    marked: bool,
    click: Option<mouse::Click>,
}

impl State {
    fn looks(&self) -> [bool; 3] {
        [self.editing, self.hovered, self.marked]
    }

    /// Notices what marks all of it, as in any other input, and what lets go
    /// of that. Nobody could see it if only a part were marked.
    fn follow(&mut self, event: &Event, pressed: Option<Point>) {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                if let Some(at) = pressed {
                    let button = mouse::Button::Left;
                    let click = mouse::Click::new(at, button, self.click);
                    self.click = Some(click);
                    self.marked = click.kind() != mouse::click::Kind::Single;
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                physical_key,
                modifiers,
                ..
            }) => match key {
                Key::Named(Named::Home) => self.marked = modifiers.shift(),
                Key::Named(
                    Named::End | Named::ArrowLeft | Named::ArrowRight,
                ) => self.marked = false,
                _ if modifiers.command()
                    && key.to_latin(*physical_key) == Some('a') =>
                {
                    self.marked = true;
                }
                _ => {}
            },
            _ => {}
        }
    }
}

/// Puts the cursor of an input behind its last letter, or marks all of them.
struct Place {
    marked: bool,
}

impl Operation for Place {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn text_input(
        &mut self,
        _id: Option<&Id>,
        _bounds: Rectangle,
        state: &mut dyn TextInput,
    ) {
        if self.marked {
            state.select_all();
        } else {
            state.move_cursor_to_end();
        }
    }
}

impl<'a, Message> Cells<'a, Message> {
    /// The input that takes what is typed.
    fn input(&self) -> Element<'a, Typed> {
        let (size, line) = self.kit.type_size(Type::Body);
        let around = ((self.kit.px(TALL) - 2.0 - line) / 2.0).max(0.0);
        let input = text_input("", &self.value)
            .size(size)
            .line_height(LineHeight::Absolute(line.into()))
            .padding(around)
            .secure(!self.shown)
            .on_input_maybe(self.on_input.is_some().then_some(Typed::Text))
            .on_submit_maybe(self.on_submit.is_some().then_some(Typed::Enter));
        match &self.id {
            Some(id) => input.id(id.clone()).into(),
            None => input.into(),
        }
    }

    /// The PIN when this stands in the input.
    fn taken(&self, typed: &str) -> String {
        let fitting = |typed: &str| {
            let fits = |one: &char| {
                one.is_ascii_digit()
                    || self.letters
                    || (self.shown && one.is_ascii_alphabetic())
            };
            typed.chars().filter(fits).collect::<Vec<_>>()
        };
        // Whoever pastes a whole one means that, and not its first digits
        // behind the ones that were there.
        let added = typed.strip_prefix(self.value.as_str()).map(fitting);
        let whole = added.filter(|added| added.len() >= self.least.max(2));
        let digits = whole.unwrap_or_else(|| fitting(typed));
        digits.into_iter().take(self.most).collect()
    }

    /// Reports what was typed if that changes the PIN.
    fn take(
        &mut self,
        typed: &str,
        state: &mut State,
        shell: &mut Shell<'_, Message>,
    ) {
        let value = self.taken(typed);
        // A letter that does not fit must not empty what is marked.
        let nothing = value.is_empty() && !typed.is_empty();
        if value != self.value && !nothing {
            if let Some(on_input) = &self.on_input {
                shell.publish(on_input(value.clone()));
            }
            self.value = value;
            state.marked = false;
        }
        if typed != self.value {
            // The input must not keep what the cells do not show.
            self.children[0] = self.input();
        }
    }

    fn filled(&self) -> usize {
        self.children.len() - 1
    }

    fn count(&self) -> usize {
        self.filled().clamp(self.least, self.most)
    }

    /// Where a cell lies. Every one has a line before it, and the last one has
    /// another behind it.
    fn cell(&self, bounds: Rectangle, index: usize) -> Rectangle {
        let whole = (bounds.width - 1.0) / self.count() as f32;
        Rectangle {
            x: bounds.x + 1.0 + whole * index as f32,
            y: bounds.y + 1.0,
            width: whole - 1.0,
            height: bounds.height - 2.0,
        }
    }
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for Cells<'_, Message> {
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
        Size::new(Length::Shrink, Length::Fixed(self.kit.px(TALL)))
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let count = self.count() as f32;
        let room = ((limits.max().width - 1.0) / count).floor() - 1.0;
        let wide = self.kit.px(WIDE).min(room).max(0.0);
        let size = Size::new((wide + 1.0) * count + 1.0, self.kit.px(TALL));
        let inside = Size::new(size.width - 2.0, size.height - 2.0);
        let whole = Rectangle::with_size(size);
        let cells = (0..self.filled()).map(|index| self.cell(whole, index));
        let cells: Vec<_> = cells.collect();
        let parts = self.children.iter_mut().zip(&mut tree.children);
        let nodes = parts.enumerate().map(|(index, (part, tree))| {
            let part = part.as_widget_mut();
            let Some(cell) = index.checked_sub(1).map(|sign| cells[sign])
            else {
                let limits = layout::Limits::new(inside, inside);
                let input = part.layout(tree, renderer, &limits);
                return input.move_to(Point::new(1.0, 1.0));
            };
            let limits = layout::Limits::new(Size::ZERO, cell.size());
            let sign = part.layout(tree, renderer, &limits);
            let at = Point::new(
                (cell.center_x() - sign.size().width / 2.0).round(),
                (cell.center_y() - sign.size().height / 2.0).round(),
            );
            sign.move_to(at)
        });
        let nodes = nodes.collect();
        layout::Node::with_children(size, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let input = &mut self.children[0];
        let (state, inside) = (&mut tree.children[0], layout.child(0));
        input
            .as_widget_mut()
            .operate(state, inside, renderer, operation);
        // The program can hand it the keyboard without any event.
        let editing = holds_input(input, state, inside, renderer);
        let now = tree.state.downcast_mut::<State>();
        now.editing = editing;
        now.marked &= editing;
        if editing {
            let place = Place { marked: now.marked };
            run(input, state, inside, renderer, place);
        }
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
        let (held, inside) = (&mut tree.children[0], layout.child(0));
        let mut said = Vec::new();
        let mut own = Shell::new(&mut said);
        self.children[0].as_widget_mut().update(
            held, event, inside, cursor, renderer, clipboard, &mut own,
            viewport,
        );
        if own.is_event_captured() {
            shell.capture_event();
        }
        shell.request_redraw_at(own.redraw_request());
        shell.request_input_method(own.input_method());

        let state = tree.state.downcast_mut::<State>();
        let before = state.looks();
        let at = cursor.position_over(layout.bounds());
        state.follow(event, at);
        // Holding Enter down must not send a PIN again that was refused.
        let again = matches!(
            event,
            Event::Keyboard(keyboard::Event::KeyPressed { repeat: true, .. })
        );
        for said in said {
            match said {
                Typed::Text(typed) => self.take(&typed, state, shell),
                Typed::Enter if again => {}
                Typed::Enter => {
                    if let Some(message) = self.on_submit.clone() {
                        shell.publish(message);
                    }
                }
            }
        }
        let input = &mut self.children[0];
        state.editing = holds_input(input, held, inside, renderer);
        state.marked &= state.editing && !self.value.is_empty();
        state.hovered = at.is_some();
        if state.editing && !matches!(event, Event::Window(_)) {
            let marked = state.marked;
            run(input, held, inside, renderer, Place { marked });
        }
        if state.looks() != before {
            shell.request_redraw();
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
        self.children[0].as_widget().mouse_interaction(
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
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let kit = &self.kit;
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<State>();
        Paint::well().draw(renderer, bounds);
        let side = kit.px(10.0);
        for index in 0..self.count() {
            let cell = self.cell(bounds, index);
            if state.marked && index < self.filled() {
                quad(renderer, cell, paint::selection(kit));
            }
            if index > 0 {
                let line = Rectangle {
                    x: cell.x - 1.0,
                    width: 1.0,
                    ..cell
                };
                quad(renderer, line, tone::seam_strong());
            }
            if index < self.filled() && self.shown {
                let text_color = kit.ink(Ink::Text);
                self.children[index + 1].as_widget().draw(
                    &tree.children[index + 1],
                    renderer,
                    theme,
                    &renderer::Style { text_color },
                    layout.child(index + 1),
                    cursor,
                    viewport,
                );
            } else if index < self.filled() {
                let mark = Rectangle {
                    x: (cell.x + (cell.width - side) / 2.0).round(),
                    y: (cell.y + (cell.height - side) / 2.0).round(),
                    width: side,
                    height: side,
                };
                quad(renderer, mark, kit.ink(Ink::Text));
            }
        }
        if state.editing {
            if self.filled() < self.count() && !state.marked {
                // The next digit goes here.
                let cell = self.cell(bounds, self.filled());
                let long = kit.px(16.0);
                let line = Rectangle {
                    x: (cell.x + (cell.width - long) / 2.0).round(),
                    y: cell.y + cell.height - kit.px(14.0),
                    width: long,
                    height: kit.px(2.0),
                };
                quad(renderer, line, kit.mark());
            }
            paint::ring(renderer, bounds, kit);
            return;
        }
        let line = if state.hovered {
            mix(tone::seam_strong(), kit.ink(Ink::Dim), 0.5)
        } else {
            tone::seam_strong()
        };
        outline(renderer, bounds, 1.0, line);
    }
}
