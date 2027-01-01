//! Choosing: from a list, among a few joined segments, on or off, and a set
//! of short words.

use crate::arrange::{Flow, give_way, on_pixels};
use crate::color::mix;
use crate::field::Well;
use crate::keyboard::NativeAction;
use crate::label::{draw_icon, icon, label, prose};
use crate::paint::{self, Edges, Mark, Paint, Side, outline, quad, strip};
use crate::press::{Focus, Press, press};
use crate::surface::surface;
use crate::tip::{Place, beside};
use crate::tokens::{Ink, Kit, Type, height, space, tone};
use iced::advanced::text::{IntoFragment, LineHeight};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Overlay, Renderer as _, Shell, Widget, layout, mouse,
    overlay, renderer,
};
use iced::font::Weight;
use iced::keyboard::{self, Key, key::Named};
use iced::time::{Duration, Instant};
use iced::widget::{row, text_input};
use iced::{
    Alignment, Animation, Border, Color, Element, Event, Length, Padding,
    Point, Rectangle, Renderer, Size, Theme, Vector, touch, window,
};
use lucide_icons::Icon;
use std::borrow::Cow;

/// How long letters typed one after the other count as one word.
const TYPING: Duration = Duration::from_millis(900);
/// The height of an entry in a list, in units.
const ENTRY: f32 = 34.0;

/// Chooses one of several values from a list that opens below.
///
/// Up, Down, Home, End and the first letters of a name move through the list,
/// Enter takes an entry and Escape leaves everything as it was.
pub fn choice<'a, T, S, Message>(
    kit: &Kit,
    entries: impl IntoIterator<Item = (T, S)>,
    chosen: Option<&T>,
    on_choose: impl Fn(T) -> Message + 'a,
) -> Choice<'a, T, Message>
where
    T: Clone + PartialEq + 'a,
    S: IntoFragment<'a>,
    Message: 'a,
{
    let (values, names): (Vec<T>, Vec<Cow<'a, str>>) = entries
        .into_iter()
        .map(|(value, name)| (value, name.into_fragment()))
        .unzip();
    let at = chosen.and_then(|one| values.iter().position(|v| v == one));
    let mut choice = Choice {
        kit: *kit,
        id: None,
        values,
        names,
        at,
        labels: Vec::new(),
        on_choose: Box::new(on_choose),
        width: Length::Shrink,
        disabled: false,
    };
    choice.write(Cow::Borrowed("Choose"));
    choice
}

/// See [`choice`].
pub struct Choice<'a, T, Message> {
    kit: Kit,
    id: Option<Id>,
    values: Vec<T>,
    names: Vec<Cow<'a, str>>,
    at: Option<usize>,
    /// What the closed control says, followed by all entries.
    labels: Vec<Element<'a, Message>>,
    on_choose: Box<dyn Fn(T) -> Message + 'a>,
    width: Length,
    disabled: bool,
}

impl<T, Message> std::fmt::Debug for Choice<'_, T, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Choice")
            .field("names", &self.names)
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

impl<'a, T, Message: 'a> Choice<'a, T, Message> {
    fn write(&mut self, nothing: Cow<'a, str>) {
        let kit = &self.kit;
        let shown = match self.at {
            Some(at) => label(kit, self.names[at].clone()),
            None => label(kit, nothing).ink(Ink::Dim),
        };
        self.labels = std::iter::once(shown.into())
            .chain(self.names.iter().enumerate().map(|(index, name)| {
                let name = label(kit, name.clone()).ink(Ink::Text);
                if Some(index) == self.at {
                    name.strong().into()
                } else {
                    name.into()
                }
            }))
            .collect();
    }

    /// What it says while nothing is chosen.
    #[must_use]
    pub fn placeholder(mut self, words: impl IntoFragment<'a>) -> Self {
        self.write(words.into_fragment());
        self
    }

    /// Names it, so that the keyboard can be sent here.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            id: Some(id.into()),
            ..self
        }
    }

    /// Its width. By default the longest entry fits.
    #[must_use]
    pub fn width(self, width: impl Into<Length>) -> Self {
        Self {
            width: width.into(),
            ..self
        }
    }

    /// Shows the value but does not let it be changed.
    #[must_use]
    pub fn disabled(self, disabled: bool) -> Self {
        Self { disabled, ..self }
    }

    /// Whether there is anything to choose.
    fn usable(&self) -> bool {
        !self.disabled && !self.names.is_empty()
    }

    /// The entry a key leads to from where the list is.
    fn led(&self, key: Named, lit: usize) -> Option<usize> {
        let last = self.names.len().checked_sub(1)?;
        Some(match key {
            Named::ArrowDown => (lit + 1).min(last),
            Named::ArrowUp => lit.saturating_sub(1),
            Named::PageDown => (lit + 8).min(last),
            Named::PageUp => lit.saturating_sub(8),
            Named::Home => 0,
            Named::End => last,
            _ => return None,
        })
    }

    /// The next entry whose name starts with what was typed.
    fn typed(&self, typed: &str, lit: usize) -> Option<usize> {
        let count = self.names.len();
        // One letter goes on to the next entry, a longer word may stay.
        let from = if typed.chars().count() == 1 { 1 } else { 0 };
        (from..count + from)
            .map(|step| (lit + step) % count)
            .find(|index| {
                let name = self.names[*index].to_lowercase();
                name.starts_with(typed)
            })
    }
}

#[derive(Default)]
struct ListState {
    open: bool,
    /// The entry the keyboard or the pointer is on.
    lit: usize,
    /// Whether the keyboard led there, which draws a ring around it.
    keys: bool,
    offset: f32,
    /// How far the wheel went towards the next entry.
    rest: f32,
    hovered: bool,
    focus: Focus,
    typed: String,
    typed_at: Option<Instant>,
}

impl ListState {
    fn open(&mut self, at: Option<usize>, keys: bool) {
        self.open = true;
        self.lit = at.unwrap_or(0);
        self.keys = keys;
        self.rest = 0.0;
        self.typed.clear();
    }
}

impl<T: Clone, Message> Widget<Message, Theme, Renderer>
    for Choice<'_, T, Message>
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ListState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(ListState::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.labels.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<ListState>();
        state.lit = state.lit.min(self.names.len().saturating_sub(1));
        if !self.usable() {
            state.open = false;
        }
        tree.diff_children(&self.labels);
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let kit = self.kit;
        let limits = limits.width(self.width);
        let tall = kit.px(height::CONTROL);
        let before = kit.px(12.0);
        let after = kit.px(36.0);
        let free =
            layout::Limits::new(Size::ZERO, Size::new(f32::INFINITY, tall));
        let widest = self
            .labels
            .iter_mut()
            .zip(&mut tree.children)
            .map(|(label, tree)| {
                label
                    .as_widget_mut()
                    .layout(tree, renderer, &free)
                    .size()
                    .width
            })
            .fold(0.0, f32::max);
        let size = limits.resolve(
            self.width,
            Length::Shrink,
            Size::new(widest + before + after, tall),
        );
        let room = Size::new((size.width - before - after).max(0.0), tall);
        let shown = self.labels[0].as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &layout::Limits::new(Size::ZERO, room),
        );
        let down = ((size.height - shown.size().height) / 2.0).round();
        layout::Node::with_children(
            size,
            vec![shown.move_to(Point::new(before, down))],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<ListState>();
        if state.focus.stops(self.usable()) {
            let bounds = layout.bounds();
            operation.focusable(self.id.as_ref(), bounds, &mut state.focus);
        }
        self.labels[0].as_widget_mut().operate(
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
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<ListState>();
        let usable = self.usable();
        let over = usable
            && cursor
                .position_over(layout.bounds())
                .is_some_and(|at| viewport.contains(at));
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                let here = over && !shell.is_event_captured();
                if state.focus.press(here) {
                    shell.request_redraw();
                }
                if here {
                    state.open(self.at, false);
                    shell.capture_event();
                    shell.invalidate_layout();
                    shell.request_redraw();
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modifiers,
                text,
                ..
            }) if usable
                && state.focus != Focus::None
                && !shell.is_event_captured() =>
            {
                if state.focus.key() {
                    shell.request_redraw();
                }
                if modifiers.control() || modifiers.alt() || modifiers.logo() {
                    return;
                }
                let before = (state.open, state.lit);
                match key {
                    Key::Named(Named::Enter | Named::Space) if state.open => {
                        state.open = false;
                        let value = self.values[state.lit].clone();
                        shell.publish((self.on_choose)(value));
                    }
                    Key::Named(
                        Named::Enter
                        | Named::Space
                        | Named::ArrowDown
                        | Named::ArrowUp,
                    ) if !state.open => state.open(self.at, true),
                    // Tab goes on to the next control and leaves the list.
                    Key::Named(Named::Tab) => {
                        if state.open {
                            state.open = false;
                            shell.invalidate_layout();
                        }
                        return;
                    }
                    Key::Named(key) if state.open => {
                        let Some(lit) = self.led(*key, state.lit) else {
                            return;
                        };
                        state.lit = lit;
                        state.keys = true;
                    }
                    Key::Character(_) => {
                        let Some(text) = text else { return };
                        let now = Instant::now();
                        if !state.open {
                            // This begins a new word as well.
                            state.open(self.at, true);
                        } else if state
                            .typed_at
                            .is_none_or(|at| now > at + TYPING)
                        {
                            state.typed.clear();
                        }
                        state.typed_at = Some(now);
                        state.typed.push_str(&text.to_lowercase());
                        if let Some(lit) = self.typed(&state.typed, state.lit) {
                            state.lit = lit;
                            state.keys = true;
                        }
                    }
                    _ => return,
                }
                shell.capture_event();
                if before != (state.open, state.lit) {
                    shell.invalidate_layout();
                    shell.request_redraw();
                }
            }
            _ => {}
        }
        if state.hovered != over {
            state.hovered = over;
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if self.usable() && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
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
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<ListState>();
        let kit = &self.kit;
        Paint::well().draw(renderer, bounds);
        let text_color =
            kit.ink(if self.disabled { Ink::Dim } else { Ink::Text });
        self.labels[0].as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            &renderer::Style { text_color },
            layout.child(0),
            cursor,
            viewport,
        );
        let arrow = strip(bounds, Side::Right, kit.px(36.0));
        let ink = if state.hovered || state.open {
            Ink::Text
        } else {
            Ink::Dim
        };
        let sign = if state.open {
            Icon::ChevronUp
        } else {
            Icon::ChevronDown
        };
        let color = kit.ink(ink);
        draw_icon(renderer, sign, arrow, kit.px(16.0), color, *viewport);
        if state.focus == Focus::Shown || state.open {
            paint::ring(renderer, bounds, kit);
        } else {
            let line = if state.hovered {
                mix(tone::seam_strong(), kit.ink(Ink::Dim), 0.5)
            } else {
                tone::seam_strong()
            };
            outline(renderer, bounds, 1.0, line);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        _renderer: &Renderer,
        _viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let state = tree.state.downcast_mut::<ListState>();
        if !state.open {
            return None;
        }
        Some(overlay::Element::new(Box::new(List {
            kit: self.kit,
            anchor: layout.bounds() + translation,
            at: self.at,
            values: &self.values,
            on_choose: &*self.on_choose,
            labels: &mut self.labels[1..],
            trees: &mut tree.children[1..],
            state,
        })))
    }
}

impl<'a, T, Message> From<Choice<'a, T, Message>> for Element<'a, Message>
where
    T: Clone + 'a,
    Message: 'a,
{
    fn from(choice: Choice<'a, T, Message>) -> Self {
        Self::new(choice)
    }
}

/// The open list. It covers the whole window, so that a press beside it closes
/// it and does nothing else.
struct List<'a, 'b, T, Message> {
    kit: Kit,
    anchor: Rectangle,
    at: Option<usize>,
    values: &'b [T],
    on_choose: &'b (dyn Fn(T) -> Message + 'a),
    labels: &'b mut [Element<'a, Message>],
    trees: &'b mut [Tree],
    state: &'b mut ListState,
}

impl<T, Message> List<'_, '_, T, Message> {
    /// The entry at a place in the window.
    fn under(&self, layout: Layout<'_>, at: Point) -> Option<usize> {
        let list = layout.child(0);
        if !list.bounds().contains(at) {
            return None;
        }
        list.children()
            .position(|entry| entry.bounds().contains(at))
    }
}

impl<T: Clone, Message> Overlay<Message, Theme, Renderer>
    for List<'_, '_, T, Message>
{
    fn layout(&mut self, renderer: &Renderer, window: Size) -> layout::Node {
        const GAP: f32 = 2.0;
        let kit = self.kit;
        let entry = kit.px(ENTRY);
        let count = self.labels.len() as f32;
        let below = window.height - self.anchor.y - self.anchor.height - GAP;
        let above = self.anchor.y - GAP;
        let full = count * entry + 2.0;
        let room = if full <= below {
            below
        } else {
            below.max(above)
        };
        let tall = full.min(kit.px(360.0)).min(room - GAP).max(entry + 2.0);
        let (before, after) = (kit.px(12.0), kit.px(36.0));
        let free =
            layout::Limits::new(Size::ZERO, Size::new(f32::INFINITY, entry));
        let widest = self
            .labels
            .iter_mut()
            .zip(self.trees.iter_mut())
            .map(|(label, tree)| {
                let label = label.as_widget_mut();
                label.layout(tree, renderer, &free).size().width
            })
            .fold(0.0, f32::max);
        let width = (widest + before + after + 2.0)
            .max(self.anchor.width)
            .min(window.width - 2.0 * GAP);
        let size = Size::new(width, tall);

        // The entry the keyboard is on stays visible.
        let inner = tall - 2.0;
        let top = self.state.lit as f32 * entry;
        let end = (count * entry - inner).max(0.0);
        self.state.offset = self
            .state
            .offset
            .clamp((top + entry - inner).min(top), top)
            .clamp(0.0, end);

        let limits = layout::Limits::new(
            Size::ZERO,
            Size::new((width - before - after - 2.0).max(0.0), entry),
        );
        let entries = self
            .labels
            .iter_mut()
            .zip(self.trees.iter_mut())
            .enumerate()
            .map(|(index, (label, tree))| {
                let label =
                    label.as_widget_mut().layout(tree, renderer, &limits);
                let down = ((entry - label.size().height) / 2.0).round();
                let label = label.move_to(Point::new(before, down));
                let y = 1.0 + index as f32 * entry - self.state.offset;
                layout::Node::with_children(
                    Size::new(width - 2.0, entry),
                    vec![label],
                )
                .move_to(Point::new(1.0, y))
            })
            .collect();
        let at = beside(self.anchor, size, Place::Below, GAP, window);
        let list = layout::Node::with_children(size, entries).move_to(at);
        layout::Node::with_children(window, vec![list])
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        match event {
            // Here and not in the control, because a dialog around it takes
            // Escape for itself before the control hears of it.
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(Named::Escape),
                ..
            }) => {
                self.state.open = false;
                shell.capture_event();
                shell.invalidate_layout();
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let under =
                    cursor.position().and_then(|at| self.under(layout, at));
                if let Some(index) = under
                    && (self.state.lit != index || self.state.keys)
                {
                    self.state.lit = index;
                    self.state.keys = false;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(_))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                let at = cursor.position();
                let on_list =
                    at.is_some_and(|at| layout.child(0).bounds().contains(at));
                if let Some(index) = at.and_then(|at| self.under(layout, at)) {
                    let value = self.values[index].clone();
                    shell.publish((self.on_choose)(value));
                    self.state.open = false;
                } else if !on_list {
                    self.state.open = false;
                }
                shell.capture_event();
                shell.invalidate_layout();
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let entry = self.kit.px(ENTRY);
                let by = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => -y * entry,
                    mouse::ScrollDelta::Pixels { y, .. } => -y,
                };
                // Scrolling carries the lit entry along, because that one
                // decides what is visible. A touchpad sends many moves that
                // are each shorter than an entry.
                let far = self.state.rest + by;
                let steps = (far / entry).trunc();
                let last = self.labels.len().saturating_sub(1) as f32;
                let to = self.state.lit as f32 + steps;
                let lit = to.clamp(0.0, last);
                self.state.lit = lit as usize;
                // Beyond an end nothing adds up.
                let on = lit == to;
                self.state.rest = if on { far - steps * entry } else { 0.0 };
                shell.capture_event();
                shell.invalidate_layout();
                shell.request_redraw();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let under = cursor.position().and_then(|at| self.under(layout, at));
        if under.is_some() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::Idle
        }
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        let kit = &self.kit;
        let list = layout.child(0);
        let bounds = list.bounds();
        paint::float(renderer, bounds, kit.px(12.0));
        quad(renderer, bounds, tone::raised());
        outline(renderer, bounds, 1.0, tone::seam_strong());
        let inside = bounds.shrink(1.0);
        renderer.with_layer(inside, |renderer| {
            let entries = list.children().enumerate();
            for ((index, entry), (label, tree)) in
                entries.zip(self.labels.iter().zip(self.trees.iter()))
            {
                let row = entry.bounds();
                if !row.intersects(&inside) {
                    continue;
                }
                let chosen = self.at == Some(index);
                let lit = self.state.lit == index;
                let mark = Mark::new(Side::Left, kit.px(3.0), kit.mark());
                Paint {
                    fill: match (lit, chosen) {
                        (true, _) => Some(tone::pressed()),
                        (_, true) => Some(tone::selected()),
                        _ => None,
                    },
                    mark: chosen.then_some(mark),
                    ..Paint::default()
                }
                .draw(renderer, row);
                label.as_widget().draw(
                    tree,
                    renderer,
                    theme,
                    &renderer::Style {
                        text_color: kit.ink(Ink::Text),
                    },
                    entry.child(0),
                    cursor,
                    &inside,
                );
                if chosen {
                    let end = strip(row, Side::Right, kit.px(36.0));
                    let (side, color) = (kit.px(16.0), kit.mark());
                    draw_icon(renderer, Icon::Check, end, side, color, inside);
                }
                if lit && self.state.keys {
                    paint::ring(renderer, row, kit);
                }
            }
        });
    }
}

/// Chooses one of a few values that are all visible at once.
///
/// It is one stop for Tab. The left and right keys choose.
pub fn segments<'a, T, S, Message>(
    kit: &Kit,
    entries: impl IntoIterator<Item = (T, S)>,
    chosen: &T,
    on_choose: impl Fn(T) -> Message + 'a,
) -> Segments<'a, T, Message>
where
    T: Clone + PartialEq + 'a,
    S: IntoFragment<'a>,
    Message: 'a,
{
    let (values, labels): (Vec<T>, Vec<Element<'a, Message>>) = entries
        .into_iter()
        .map(|(value, name)| (value, Element::from(label(kit, name))))
        .unzip();
    Segments {
        kit: *kit,
        id: None,
        at: values.iter().position(|value| value == chosen),
        values,
        labels,
        on_choose: Box::new(on_choose),
        width: Length::Shrink,
        disabled: false,
    }
}

/// See [`segments`].
pub struct Segments<'a, T, Message> {
    kit: Kit,
    id: Option<Id>,
    at: Option<usize>,
    values: Vec<T>,
    labels: Vec<Element<'a, Message>>,
    on_choose: Box<dyn Fn(T) -> Message + 'a>,
    width: Length,
    disabled: bool,
}

impl<T, Message> std::fmt::Debug for Segments<'_, T, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Segments")
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

impl<T, Message> Segments<'_, T, Message> {
    /// Names it, so that the keyboard can be sent here.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            id: Some(id.into()),
            ..self
        }
    }

    /// Fills its room with segments of one width.
    #[must_use]
    pub fn fill(self) -> Self {
        Self {
            width: Length::Fill,
            ..self
        }
    }

    /// Shows the value but does not let it be changed.
    #[must_use]
    pub fn disabled(self, disabled: bool) -> Self {
        Self { disabled, ..self }
    }

    fn under(&self, layout: Layout<'_>, at: Point) -> Option<usize> {
        layout
            .children()
            .position(|cell| cell.bounds().contains(at))
    }
}

#[derive(Default)]
struct SegmentsState {
    focus: Focus,
    hovered: Option<usize>,
    pressed: Option<usize>,
}

impl<T: Clone, Message> Widget<Message, Theme, Renderer>
    for Segments<'_, T, Message>
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SegmentsState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(SegmentsState::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.labels.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.labels);
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let kit = self.kit;
        let limits = limits.width(self.width);
        let count = self.labels.len();
        let tall = kit.px(height::CONTROL);
        // One pixel around the group and between the segments.
        let lines = count as f32 + 1.0;
        let room = (limits.max().width - lines).max(0.0);
        let side = kit.px(14.0);
        let inner = tall - 2.0;
        let mut measure = |index: usize, width: f32| {
            let size = Size::new(width.max(0.0), inner);
            self.labels[index].as_widget_mut().layout(
                &mut tree.children[index],
                renderer,
                &layout::Limits::new(Size::ZERO, size),
            )
        };
        let mut widths = if self.width.is_fill() && count > 0 {
            vec![room / count as f32; count]
        } else {
            let natural: Vec<f32> = (0..count)
                .map(|index| {
                    let label = measure(index, f32::INFINITY);
                    label.size().width.ceil() + 2.0 * side
                })
                .collect();
            give_way(&natural, room)
        };
        on_pixels(&mut widths);
        let mut x = 1.0;
        let cells: Vec<_> = widths
            .into_iter()
            .enumerate()
            .map(|(index, width)| {
                // Narrow segments give up their padding before their words.
                let least = kit.px(space::TINY);
                let label = measure(index, width - 2.0 * least);
                let free = Size::new(width, inner);
                let at = Point::new(
                    ((width - label.size().width) / 2.0).round(),
                    ((inner - label.size().height) / 2.0).round(),
                );
                let cell =
                    layout::Node::with_children(free, vec![label.move_to(at)])
                        .move_to(Point::new(x, 1.0));
                x += width + 1.0;
                cell
            })
            .collect();
        let size =
            limits.resolve(self.width, Length::Shrink, Size::new(x, tall));
        layout::Node::with_children(size, cells)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<SegmentsState>();
        if state.focus.stops(!self.disabled) {
            let bounds = layout.bounds();
            operation.focusable(self.id.as_ref(), bounds, &mut state.focus);
        }
        for ((label, tree), cell) in self
            .labels
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            label.as_widget_mut().operate(
                tree,
                cell.child(0),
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
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<SegmentsState>();
        let under = cursor
            .position()
            .filter(|at| !self.disabled && viewport.contains(*at))
            .and_then(|at| self.under(layout, at));
        let choose = |index: usize, shell: &mut Shell<'_, Message>| {
            if self.at != Some(index) {
                let value = self.values[index].clone();
                shell.publish((self.on_choose)(value));
            }
        };
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                let here = under.filter(|_| !shell.is_event_captured());
                state.pressed = here;
                if here.is_some() {
                    shell.capture_event();
                    shell.request_redraw();
                }
                if state.focus.press(here.is_some()) {
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. }) => {
                if let Some(pressed) = state.pressed.take() {
                    if under == Some(pressed) {
                        choose(pressed, shell);
                    }
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(key),
                modifiers,
                ..
            }) if !self.disabled
                && state.focus != Focus::None
                && modifiers.is_empty()
                && !shell.is_event_captured() =>
            {
                if state.focus.key() {
                    shell.request_redraw();
                }
                let Some(last) = self.values.len().checked_sub(1) else {
                    return;
                };
                let next = match (key, self.at) {
                    (Named::ArrowRight, Some(at)) => (at + 1).min(last),
                    (Named::ArrowLeft, Some(at)) => at.saturating_sub(1),
                    (Named::ArrowRight | Named::Home, _) => 0,
                    (Named::ArrowLeft | Named::End, _) => last,
                    _ => return,
                };
                choose(next, shell);
                shell.capture_event();
            }
            _ => {}
        }
        if state.hovered != under {
            state.hovered = under;
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if !self.disabled && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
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
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<SegmentsState>();
        let kit = &self.kit;
        // The lines between the segments are what shows of this below them.
        quad(renderer, bounds, tone::seam_strong());
        for (index, ((label, tree), cell)) in self
            .labels
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .enumerate()
        {
            let chosen = self.at == Some(index);
            let hovered = state.hovered == Some(index);
            let pressed = state.pressed == Some(index) && hovered;
            let fill = match (chosen, pressed, hovered) {
                (true, ..) => tone::pressed(),
                (_, true, _) => tone::selected(),
                (_, _, true) => tone::hover(),
                _ => tone::well(),
            };
            quad(renderer, cell.bounds(), fill);
            if chosen && !self.disabled {
                let line = strip(cell.bounds(), Side::Bottom, kit.px(2.0));
                quad(renderer, line, kit.mark());
            }
            let ink = match (self.disabled, chosen || hovered) {
                (true, false) => Ink::Dim,
                (_, true) if !self.disabled => Ink::Text,
                _ => Ink::Soft,
            };
            let ink = if chosen && !self.disabled {
                Ink::Text
            } else {
                ink
            };
            label.as_widget().draw(
                tree,
                renderer,
                theme,
                &renderer::Style {
                    text_color: kit.ink(ink),
                },
                cell.child(0),
                cursor,
                viewport,
            );
        }
        if state.focus == Focus::Shown {
            paint::ring(renderer, bounds, kit);
        }
    }
}

impl<'a, T, Message> From<Segments<'a, T, Message>> for Element<'a, Message>
where
    T: Clone + 'a,
    Message: 'a,
{
    fn from(segments: Segments<'a, T, Message>) -> Self {
        Self::new(segments)
    }
}

/// Turns something on and off. The block is at the right while it is on.
pub fn switch<'a, Message: 'a>(
    kit: &Kit,
    on: bool,
    on_turn: impl Fn(bool) -> Message + 'a,
) -> Switch<'a, Message> {
    Switch {
        kit: *kit,
        id: None,
        on,
        on_turn: Box::new(on_turn),
        words: None,
        disabled: false,
    }
}

/// See [`switch`].
pub struct Switch<'a, Message> {
    kit: Kit,
    id: Option<Id>,
    on: bool,
    on_turn: Box<dyn Fn(bool) -> Message + 'a>,
    words: Option<Element<'a, Message>>,
    disabled: bool,
}

crate::opaque_debug!(Switch);

impl<'a, Message> Switch<'a, Message> {
    /// Says beside it what it turns on. A press on the words turns it too.
    #[must_use]
    pub fn named(self, words: impl IntoFragment<'a>) -> Self {
        let words = prose(&self.kit, words, Type::Body, Ink::Text);
        self.beside(words.width(Length::Fill))
    }

    /// Puts something beside it that is only looked at, such as the name of a
    /// person. A press there turns it too. Together they are as wide as that
    /// wants to be.
    #[must_use]
    pub fn beside(self, content: impl Into<Element<'a, Message>>) -> Self {
        Self {
            words: Some(content.into()),
            ..self
        }
    }

    /// The block itself, without its words.
    fn block(&self) -> Size {
        Size::new(self.kit.px(38.0), self.kit.px(20.0))
    }

    /// Names it, so that the keyboard can be sent here.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            id: Some(id.into()),
            ..self
        }
    }

    /// Shows the state but does not let it be changed.
    #[must_use]
    pub fn disabled(self, disabled: bool) -> Self {
        Self { disabled, ..self }
    }
}

struct SwitchState {
    focus: Focus,
    hovered: bool,
    pressed: bool,
    slide: Animation<bool>,
    now: Instant,
}

impl<Message: 'static> Widget<Message, Theme, Renderer>
    for Switch<'_, Message>
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SwitchState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(SwitchState {
            focus: Focus::None,
            hovered: false,
            pressed: false,
            slide: Animation::new(self.on).very_quick(),
            now: Instant::now(),
        })
    }

    fn children(&self) -> Vec<Tree> {
        self.words.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(self.words.as_slice());
    }

    fn size(&self) -> Size<Length> {
        let words = self.words.as_ref();
        let width = words.map(|words| words.as_widget().size().width);
        Size::new(width.unwrap_or(Length::Shrink), Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let block = self.block();
        let Some(words) = &mut self.words else {
            let size = limits.resolve(Length::Shrink, Length::Shrink, block);
            return layout::Node::new(size);
        };
        // The block is as tall as the first line of the words.
        let before = block.width + self.kit.px(space::GAP);
        let words = words.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &limits.loose().shrink(Size::new(before, 0.0)),
        );
        let size = Size::new(
            before + words.size().width,
            words.size().height.max(block.height),
        );
        let words = words.move_to(Point::new(before, 0.0));
        layout::Node::with_children(size, vec![words])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<SwitchState>();
        let bounds = layout.bounds();
        if state.focus.stops(!self.disabled) {
            operation.focusable(self.id.as_ref(), bounds, &mut state.focus);
        }
        if !self.disabled {
            let mut turn = NativeAction {
                message: (self.on_turn)(!self.on),
                focused: state.focus != Focus::None,
            };
            operation.custom(self.id.as_ref(), bounds, &mut turn);
        }
        if let Some(words) = &mut self.words {
            words.as_widget_mut().operate(
                &mut tree.children[0],
                layout.child(0),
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
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<SwitchState>();
        // The switch is small, so the pointer may miss it a little.
        let reach = layout.bounds().expand(self.kit.px(6.0));
        let over = !self.disabled
            && cursor
                .position_over(reach)
                .is_some_and(|at| viewport.contains(at));
        match event {
            Event::Window(window::Event::RedrawRequested(now)) => {
                state.now = *now;
                if state.slide.value() != self.on {
                    let slide = if self.kit.is_still() {
                        Animation::new(self.on).very_quick()
                    } else {
                        state.slide.clone().go(self.on, *now)
                    };
                    state.slide = slide;
                }
                if state.slide.is_animating(*now) {
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                let here = over && !shell.is_event_captured();
                state.pressed = here;
                if here {
                    shell.capture_event();
                }
                if state.focus.press(here) {
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. })
                if state.pressed =>
            {
                state.pressed = false;
                if over {
                    shell.publish((self.on_turn)(!self.on));
                }
                shell.capture_event();
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(key),
                modifiers,
                repeat: false,
                ..
            }) if !self.disabled
                && state.focus != Focus::None
                && modifiers.is_empty()
                && !shell.is_event_captured() =>
            {
                if state.focus.key() {
                    shell.request_redraw();
                }
                if matches!(key, Named::Enter | Named::Space) {
                    shell.publish((self.on_turn)(!self.on));
                    shell.capture_event();
                }
            }
            _ => {}
        }
        if state.hovered != over {
            state.hovered = over;
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let reach = layout.bounds().expand(self.kit.px(6.0));
        if !self.disabled && cursor.is_over(reach) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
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
        if let Some(words) = &self.words {
            words.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout.child(0),
                cursor,
                viewport,
            );
        }
        let bounds = Rectangle::new(layout.position(), self.block());
        let state = tree.state.downcast_ref::<SwitchState>();
        let kit = &self.kit;
        let share = state.slide.interpolate(0.0_f32, 1.0, state.now);
        let off = if state.hovered {
            kit.ink(Ink::Soft)
        } else {
            kit.ink(Ink::Dim)
        };
        let mut color = mix(off, kit.amount(), share);
        if self.disabled {
            color = mix(tone::panel(), color, 0.45);
        }
        quad(renderer, bounds, mix(tone::well(), color, 0.3 * share));
        let line = kit.px(2.0);
        outline(renderer, bounds, line, color);
        // The block takes a little less than half of the inside.
        let inside = bounds.shrink(line);
        let width = (inside.width / 2.0).round();
        let block = Rectangle {
            x: (inside.x + (inside.width - width) * share).round(),
            width,
            ..inside
        };
        quad(renderer, block, color);
        if state.focus == Focus::Shown {
            // It has no neighbours that touch it, so the ring lies around it.
            let around = bounds.expand(kit.px(5.0));
            renderer.with_layer(*viewport, |renderer| {
                paint::ring(renderer, around, kit);
            });
        }
    }
}

impl<'a, Message: 'static> From<Switch<'a, Message>> for Element<'a, Message> {
    fn from(switch: Switch<'a, Message>) -> Self {
        Self::new(switch)
    }
}

/// One of several words that can each be on or off, such as the genres to
/// look for.
pub fn toggle<'a, Message: 'a>(
    kit: &Kit,
    word: impl IntoFragment<'a>,
    on: bool,
    turn: Message,
) -> Press<'a, Message> {
    let word = word.into_fragment();
    let name = word.clone().into_owned();
    let word = label(kit, word).size(Type::Small);
    let word = if on { word.medium() } else { word };
    toggle_control(kit, word, on)
        .named(name)
        .padding(kit.pad(0.0, 11.0))
        .height(kit.px(30.0))
        .on_press(turn)
}

/// A square toggle for a row of tools. Supply an accessible name even when
/// its meaning is clear from the surrounding row.
pub fn icon_toggle<'a, Message: 'a>(
    kit: &Kit,
    sign: Icon,
    name: impl Into<String>,
    on: bool,
    turn: Message,
) -> Press<'a, Message> {
    let side = kit.px(height::CONTROL);
    toggle_control(kit, icon(kit, sign), on)
        .named(name)
        .width(side)
        .height(side)
        .align_x(Alignment::Center)
        .on_press(turn)
}

fn toggle_control<'a, Message: 'a>(
    kit: &Kit,
    content: impl Into<Element<'a, Message>>,
    on: bool,
) -> Press<'a, Message> {
    let kit = *kit;
    press(&kit, content, move |status| {
        let fill = match (status.pressed, on, status.hovered) {
            (true, ..) => tone::pressed(),
            (_, true, _) => tone::selected(),
            (_, _, true) => tone::hover(),
            _ => tone::track(),
        };
        let line = if on { kit.mark() } else { tone::seam_strong() };
        let ink = kit.ink(if on { Ink::Text } else { Ink::Soft });
        // Whether it is on can still be seen when it cannot be pressed.
        let (line, ink) = if status.disabled {
            let faint = mix(tone::panel(), kit.ink(Ink::Dim), 0.7);
            (mix(tone::panel(), line, 0.45), faint)
        } else {
            (line, ink)
        };
        Paint::fill(fill).edges(Edges::all(line)).text(ink)
    })
}

/// A set of short words in a well, such as endings to skip.
pub fn chips<'a, Message: 'a>(
    kit: &Kit,
    words: &'a [String],
) -> Chips<'a, Message> {
    Chips {
        kit: *kit,
        words,
        on_remove: None,
        draft: None,
        id: None,
        width: Length::Fill,
    }
}

/// See [`chips`].
pub struct Chips<'a, Message> {
    kit: Kit,
    words: &'a [String],
    on_remove: Option<Box<dyn Fn(usize) -> Message + 'a>>,
    draft: Option<Draft<'a, Message>>,
    id: Option<Id>,
    width: Length,
}

struct Draft<'a, Message> {
    value: &'a str,
    placeholder: &'a str,
    on_input: Box<dyn Fn(String) -> Message + 'a>,
    on_add: Message,
}

crate::opaque_debug!(Chips);

impl<'a, Message> Chips<'a, Message> {
    /// Lets every word be removed. It reports the place of the word.
    #[must_use]
    pub fn on_remove(self, remove: impl Fn(usize) -> Message + 'a) -> Self {
        Self {
            on_remove: Some(Box::new(remove)),
            ..self
        }
    }

    /// Lets words be added. The caller keeps what is being typed, and `on_add`
    /// reports the Enter key.
    #[must_use]
    pub fn draft(
        self,
        value: &'a str,
        placeholder: &'a str,
        on_input: impl Fn(String) -> Message + 'a,
        on_add: Message,
    ) -> Self {
        Self {
            draft: Some(Draft {
                value,
                placeholder,
                on_input: Box::new(on_input),
                on_add,
            }),
            ..self
        }
    }

    /// Names the input for new words, so that the keyboard can be sent here.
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
}

impl<'a, Message: Clone + 'static> From<Chips<'a, Message>>
    for Element<'a, Message>
{
    fn from(chips: Chips<'a, Message>) -> Self {
        let kit = chips.kit;
        let words = chips.words.iter().enumerate().map(|(index, word)| {
            let name = label(&kit, word).size(Type::Label).ink(Ink::Soft);
            let remove = chips.on_remove.as_ref().map(|remove| {
                let sign = icon(&kit, Icon::X).size(11.0);
                press(&kit, sign, move |status| {
                    let ink = if status.hovered { Ink::Text } else { Ink::Dim };
                    Paint::none().text(kit.ink(ink))
                })
                .padding(kit.pad(3.0, 4.0))
                .named(format!("Remove {word}"))
                .on_press(remove(index))
            });
            let left = kit.px(6.0);
            let right = if remove.is_some() { 0.0 } else { left };
            surface(
                Paint::none(),
                row![name].push(remove).align_y(Alignment::Center),
            )
            .padding(Padding {
                top: kit.px(1.0),
                right,
                bottom: kit.px(1.0),
                left,
            })
            .outline(tone::seam_strong())
            .into()
        });
        let (size, line) = kit.type_size(Type::Small);
        let draft: Option<Element<'a, Message>> = chips.draft.map(|draft| {
            let input = text_input(draft.placeholder, draft.value)
                .font(Kit::font(Weight::Normal))
                .size(size)
                .line_height(LineHeight::Absolute(line.into()))
                .padding(0.0)
                .on_input(draft.on_input)
                .on_submit(draft.on_add)
                .style(move |_, _| text_input::Style {
                    background: Color::TRANSPARENT.into(),
                    border: Border::default(),
                    icon: kit.ink(Ink::Dim),
                    placeholder: kit.ink(Ink::Dim),
                    value: kit.ink(Ink::Text),
                    selection: paint::selection(&kit),
                });
            match chips.id {
                Some(id) => input.id(id).into(),
                None => input.into(),
            }
        });
        // Room for a few letters, or else it goes on in the next line.
        let rest = draft.is_some().then(|| kit.px(44.0));
        let words = Flow {
            children: words.chain(draft).collect(),
            gap: kit.px(6.0),
            rest,
        };
        let content = surface(Paint::none(), words)
            .padding(kit.pad(6.0, 12.0))
            .width(Length::Fill)
            .at_least(kit.px(height::CONTROL) - 2.0)
            .align_y(Alignment::Center);
        Well {
            kit,
            content: content.into(),
            width: chips.width,
            height: Length::Shrink,
            flat: false,
            problem: false,
            on_key: None,
        }
        .into()
    }
}
