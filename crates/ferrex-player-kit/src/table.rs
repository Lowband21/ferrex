//! A table for thousands of rows.
//!
//! Only the rows in view exist. The page hands over how many there are and a
//! function that makes the cells of one. The columns have widths of their own,
//! so nothing moves sideways while rows come and go.

use crate::label::{icon, label};
use crate::paint::{self, Mark, Paint, Side, quad, strip};
use crate::press::{Focus, press};
use crate::surface::surface;
use crate::tokens::{Ink, Kit, Type, height, space, tone};
use iced::advanced::text::IntoFragment;
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, overlay,
    renderer,
};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{Row, Space};
use iced::{
    Alignment, Color, Element, Event, Length, Point, Rectangle, Renderer, Size,
    Theme, Vector, touch,
};
use lucide_icons::Icon;
use std::borrow::Cow;
use std::ops::Range;

/// The height of the names above the columns, in units.
const HEAD: f32 = 32.0;
/// The width of the scroll bar and the shortest its handle gets, in units.
const RAIL: f32 = 10.0;
const HANDLE: f32 = 28.0;

/// A column of a table.
#[derive(Debug, Clone)]
pub struct Column<'a> {
    key: &'static str,
    name: Cow<'a, str>,
    least: f32,
    grows: u16,
    right: bool,
    sorts: bool,
    leaves: u8,
}

/// A column that is as wide as a number of units.
pub fn column<'a>(
    key: &'static str,
    name: impl IntoFragment<'a>,
    units: f32,
) -> Column<'a> {
    Column {
        key,
        name: name.into_fragment(),
        least: units,
        grows: 0,
        right: false,
        sorts: false,
        leaves: 0,
    }
}

impl Column<'_> {
    /// Takes a part of the room that is left. Its units become the least it
    /// needs.
    #[must_use]
    pub fn grows(self, share: u16) -> Self {
        Self {
            grows: share,
            ..self
        }
    }

    /// Puts its content at the right, as numbers want it.
    #[must_use]
    pub fn right(self) -> Self {
        Self {
            right: true,
            ..self
        }
    }

    /// Lets the table be sorted by it.
    #[must_use]
    pub fn sorts(self) -> Self {
        Self {
            sorts: true,
            ..self
        }
    }

    /// Leaves when the table gets too narrow. Columns with a higher rank leave
    /// first, and those without one stay.
    #[must_use]
    pub fn leaves(self, rank: u8) -> Self {
        Self {
            leaves: rank,
            ..self
        }
    }
}

/// The direction rows are sorted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// From small to large, and from A to Z.
    Rising,
    /// From large to small.
    Falling,
}

/// A table with `count` rows. `cells` makes the cells of a row, one for every
/// column in the same order, with a kit for the surface of that row.
pub fn table<'a, Message: Clone + 'static>(
    kit: &Kit,
    id: impl Into<Id>,
    columns: impl IntoIterator<Item = Column<'a>>,
    count: usize,
    cells: impl Fn(usize, &Kit) -> Vec<Element<'a, Message>> + 'a,
) -> Table<'a, Message> {
    Table {
        kit: *kit,
        id: id.into(),
        columns: columns.into_iter().collect(),
        count,
        cells: Box::new(cells),
        selected: None,
        sorted: None,
        on_select: None,
        on_open: None,
        on_sort: None,
        row: height::ROW,
        measured: false,
        head: Vec::new(),
        body: Vec::new(),
    }
    .written()
}

/// The cells of one row.
type Cells<'a, Message> = Vec<Element<'a, Message>>;

/// See [`table`].
pub struct Table<'a, Message> {
    kit: Kit,
    id: Id,
    columns: Vec<Column<'a>>,
    count: usize,
    cells: Box<dyn Fn(usize, &Kit) -> Cells<'a, Message> + 'a>,
    selected: Option<usize>,
    sorted: Option<(Cow<'a, str>, Order)>,
    on_select: Option<Box<dyn Fn(usize) -> Message + 'a>>,
    on_open: Option<Box<dyn Fn(usize) -> Message + 'a>>,
    on_sort: Option<Box<dyn Fn(&'static str) -> Message + 'a>>,
    row: f32,
    measured: bool,
    head: Cells<'a, Message>,
    body: Vec<(usize, Cells<'a, Message>)>,
}

crate::opaque_debug!(Table);

impl<'a, Message: Clone + 'static> Table<'a, Message> {
    /// The row that is shown elsewhere. When it changes it is scrolled into
    /// view.
    #[must_use]
    pub fn selected(self, selected: Option<usize>) -> Self {
        Self { selected, ..self }
    }

    /// Hears about the row that was pressed or reached with the arrow keys.
    /// Without this, the keys only scroll.
    #[must_use]
    pub fn on_select(self, select: impl Fn(usize) -> Message + 'a) -> Self {
        Self {
            on_select: Some(Box::new(select)),
            ..self
        }
    }

    /// Hears about the row that was opened with Enter or a double-click.
    #[must_use]
    pub fn on_open(self, open: impl Fn(usize) -> Message + 'a) -> Self {
        Self {
            on_open: Some(Box::new(open)),
            ..self
        }
    }

    /// Marks the column the rows are sorted by.
    #[must_use]
    pub fn sorted(self, key: impl IntoFragment<'a>, order: Order) -> Self {
        Self {
            sorted: Some((key.into_fragment(), order)),
            ..self
        }
        .written()
    }

    /// Hears about the column whose name was pressed.
    #[must_use]
    pub fn on_sort(self, sort: impl Fn(&'static str) -> Message + 'a) -> Self {
        Self {
            on_sort: Some(Box::new(sort)),
            ..self
        }
        .written()
    }

    /// Keeps its columns narrow enough to read, see [`space::MEASURE`]. All
    /// of its width can still be pressed.
    #[must_use]
    pub fn measured(self) -> Self {
        Self {
            measured: true,
            ..self
        }
    }

    /// The height of a row in units.
    #[must_use]
    pub fn row_height(self, units: f32) -> Self {
        Self { row: units, ..self }
    }

    /// Writes the names above the columns.
    fn written(mut self) -> Self {
        let kit = self.kit;
        self.head = self
            .columns
            .iter()
            .map(|column| {
                let order = self
                    .sorted
                    .as_ref()
                    .filter(|(key, _)| key == column.key)
                    .map(|(_, order)| *order);
                let name =
                    label(&kit, column.name.clone()).size(Type::Fine).strong();
                let mark = order.map(|order| {
                    let sign = match order {
                        Order::Rising => Icon::ArrowUp,
                        Order::Falling => Icon::ArrowDown,
                    };
                    icon(&kit, sign).size(12.0).ink(Ink::Live)
                });
                let words = Row::new()
                    .push(name)
                    .push(mark)
                    .spacing(kit.px(space::TINY))
                    .align_y(Alignment::Center);
                let across = if column.right {
                    Alignment::End
                } else {
                    Alignment::Start
                };
                let ink =
                    kit.ink(if order.is_some() { Ink::Text } else { Ink::Dim });
                match (&self.on_sort, column.sorts) {
                    (Some(on_sort), true) => press(&kit, words, move |now| {
                        let text =
                            if now.hovered { kit.ink(Ink::Text) } else { ink };
                        Paint::none().text(text)
                    })
                    .align_x(across)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .named(column.name.clone())
                    .on_press(on_sort(column.key))
                    .into(),
                    _ => surface(Paint::none().text(ink), words)
                        .align_x(across)
                        .align_y(Alignment::Center)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .into(),
                }
            })
            .collect();
        self
    }
}

/// Where every column lies, or nothing for one that left.
fn plan(
    columns: &[Column<'_>],
    room: f32,
    gap: f32,
    scale: f32,
) -> Vec<Option<(f32, f32)>> {
    let mut stays = vec![true; columns.len()];
    let needed = |stays: &[bool]| {
        let kept = columns.iter().zip(stays).filter(|(_, stays)| **stays);
        let (sum, count) = kept.fold((0.0, 0.0_f32), |(sum, count), (c, _)| {
            (sum + c.least * scale, count + 1.0)
        });
        sum + gap * (count - 1.0).max(0.0)
    };
    while needed(&stays) > room {
        let last = columns
            .iter()
            .enumerate()
            .filter(|(index, column)| stays[*index] && column.leaves > 0)
            .max_by_key(|(index, column)| (column.leaves, *index));
        match last {
            Some((index, _)) => stays[index] = false,
            None => break,
        }
    }
    let needed = needed(&stays);
    let spare = (room - needed).max(0.0);
    // Without any column that may leave, all of them give way alike.
    let squeeze = if needed > room && needed > 0.0 {
        (room / needed).max(0.0)
    } else {
        1.0
    };
    let shares: u32 = columns
        .iter()
        .zip(&stays)
        .filter(|(_, stays)| **stays)
        .map(|(column, _)| u32::from(column.grows))
        .sum();
    let mut x = 0.0;
    columns
        .iter()
        .zip(stays)
        .map(|(column, stays)| {
            if !stays {
                return None;
            }
            let more = if shares > 0 {
                spare * f32::from(column.grows) / shares as f32
            } else {
                0.0
            };
            let width = (column.least * scale + more) * squeeze;
            let place = (x, width);
            x += width + gap * squeeze;
            Some(place)
        })
        .collect()
}

/// The rows a body of some height shows at an offset.
fn in_view(offset: f64, body: f32, row: f32, count: usize) -> Range<usize> {
    if row <= 0.0 || body <= 0.0 || count == 0 {
        return 0..0;
    }
    let row = f64::from(row);
    let first = (offset / row).floor().max(0.0) as usize;
    let last = ((offset + f64::from(body)) / row).ceil().max(0.0) as usize;
    first.min(count)..last.min(count)
}

/// The furthest a body can be scrolled.
fn furthest(body: f32, row: f32, count: usize) -> f64 {
    (count as f64 * f64::from(row) - f64::from(body)).max(0.0)
}

/// The nearest offset at which a row is completely in view.
fn towards(offset: f64, body: f32, row: f32, index: usize) -> f64 {
    let top = index as f64 * f64::from(row);
    let low = top + f64::from(row) - f64::from(body);
    offset.max(low).min(top)
}

#[derive(Default)]
struct State {
    /// Double precision, because a hundred thousand rows are millions of
    /// pixels long.
    offset: f64,
    /// The rows the trees after the first one belong to.
    rows: Vec<usize>,
    /// The selection that was last brought into view.
    seen: Option<usize>,
    focus: Focus,
    hovered: Option<usize>,
    click: Option<(usize, mouse::Click)>,
    /// How far below its top the handle of the scroll bar is held.
    held: Option<f32>,
    over_rail: bool,
}

/// The measures of a table as it lies in the window.
#[derive(Debug, Clone, Copy)]
struct Measure {
    body: Rectangle,
    row: f32,
    furthest: f64,
    count: usize,
}

impl Measure {
    fn rail(&self, kit: &Kit) -> Rectangle {
        strip(self.body, Side::Right, kit.px(RAIL))
    }

    fn handle(&self, kit: &Kit, offset: f64) -> Option<Rectangle> {
        if self.furthest <= 0.0 {
            return None;
        }
        let rail = self.rail(kit);
        let content = self.count as f32 * self.row;
        let length = (rail.height * rail.height / content)
            .max(kit.px(HANDLE))
            .min(rail.height);
        let share = (offset / self.furthest) as f32;
        Some(Rectangle {
            y: rail.y + (rail.height - length) * share,
            height: length,
            ..rail
        })
    }

    /// The offset at which the top of the handle would lie at `y`.
    fn offset_at(&self, kit: &Kit, y: f32, length: f32) -> f64 {
        let rail = self.rail(kit);
        let way = (rail.height - length).max(1.0);
        let share = ((y - rail.y) / way).clamp(0.0, 1.0);
        f64::from(share) * self.furthest
    }
}

impl<Message> Table<'_, Message> {
    fn measure(&self, bounds: Rectangle) -> Measure {
        let head = self.kit.px(HEAD).min(bounds.height);
        let body = Rectangle {
            y: bounds.y + head,
            height: bounds.height - head,
            ..bounds
        };
        let row = self.kit.px(self.row);
        Measure {
            body,
            row,
            furthest: furthest(body.height, row, self.count),
            count: self.count,
        }
    }

    fn scroll(
        state: &mut State,
        to: f64,
        measure: &Measure,
        shell: &mut Shell<'_, Message>,
    ) -> bool {
        let to = to.clamp(0.0, measure.furthest);
        if state.offset == to {
            return false;
        }
        state.offset = to;
        shell.invalidate_layout();
        shell.request_redraw();
        true
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Table<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        let mut head = Tree::empty();
        head.diff_children(&self.head);
        vec![head]
    }

    fn diff(&self, tree: &mut Tree) {
        // The rows follow in the layout, once it is known which are in view.
        tree.children[0].diff_children(&self.head);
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
        let kit = self.kit;
        let mut size = limits.max();
        if size.height.is_infinite() {
            // Without a height of its own a table would have to show all rows.
            let full = kit.px(HEAD) + self.count as f32 * kit.px(self.row);
            size.height = full.min(kit.px(600.0));
        }
        let measure = self.measure(Rectangle::with_size(size));
        let state = tree.state.downcast_mut::<State>();
        if state.seen != self.selected {
            state.seen = self.selected;
            if let Some(index) = self.selected {
                let body = measure.body.height;
                state.offset = towards(state.offset, body, measure.row, index);
            }
        }
        state.offset = state.offset.clamp(0.0, measure.furthest);
        let view =
            in_view(state.offset, measure.body.height, measure.row, self.count);
        self.body = view
            .clone()
            .map(|index| {
                let kit = kit.lit(self.selected == Some(index));
                (index, (self.cells)(index, &kit))
            })
            .collect();

        // A row that stays in view keeps what its cells remember.
        let mut before: Vec<_> = std::mem::take(&mut state.rows)
            .into_iter()
            .zip(tree.children.drain(1..))
            .collect();
        for (index, cells) in &self.body {
            let known = before.iter().position(|(row, _)| row == index);
            let mut row = match known {
                Some(at) => before.swap_remove(at).1,
                None => Tree::empty(),
            };
            row.diff_children(cells);
            tree.children.push(row);
        }
        state.rows = view.collect();

        let edge = kit.px(space::EDGE);
        let gap = kit.px(14.0);
        let room = (size.width - 2.0 * edge).max(0.0);
        let room = if self.measured {
            room.min(kit.px(space::MEASURE))
        } else {
            room
        };
        let places = plan(&self.columns, room, gap, kit.scale());
        let line = |cells: &mut Cells<'_, Message>,
                    tree: &mut Tree,
                    height: f32| {
            let nodes = cells
                .iter_mut()
                .zip(&mut tree.children)
                .zip(self.columns.iter().zip(&places))
                .map(|((cell, tree), (column, place))| {
                    let Some((x, width)) = *place else {
                        return layout::Node::new(Size::ZERO);
                    };
                    let node = cell.as_widget_mut().layout(
                        tree,
                        renderer,
                        &layout::Limits::new(
                            Size::ZERO,
                            Size::new(width, height),
                        ),
                    );
                    let size = node.size();
                    let right = if column.right {
                        width - size.width
                    } else {
                        0.0
                    };
                    let down = ((height - size.height) / 2.0).round();
                    node.move_to(Point::new((edge + x + right).round(), down))
                })
                .collect();
            layout::Node::with_children(Size::new(size.width, height), nodes)
        };
        let (head, rows) = tree.children.split_at_mut(1);
        let top = kit.px(HEAD).min(size.height);
        let mut nodes = vec![line(&mut self.head, &mut head[0], top)];
        for ((index, cells), tree) in self.body.iter_mut().zip(rows) {
            let y = *index as f64 * f64::from(measure.row) - state.offset;
            let node = line(cells, tree, measure.row);
            nodes.push(node.move_to(Point::new(0.0, top + y as f32)));
        }
        layout::Node::with_children(size, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let Tree {
            state, children, ..
        } = tree;
        let state = state.downcast_mut::<State>();
        let bounds = layout.bounds();
        // Rows that cannot be chosen still have to come into view.
        let keyed =
            self.on_select.is_some() || self.measure(bounds).furthest > 0.0;
        operation.container(Some(&self.id), bounds);
        operation.traverse(&mut |operation| {
            let mut lines = layout.children();
            let head = lines.next().expect("the names of the columns");
            crate::arrange::operate(
                &mut self.head,
                &mut children[0],
                head,
                renderer,
                operation,
            );
            if keyed || state.focus != Focus::None {
                operation.focusable(Some(&self.id), bounds, &mut state.focus);
            }
            for (((_, cells), tree), line) in
                self.body.iter_mut().zip(&mut children[1..]).zip(lines)
            {
                crate::arrange::operate(cells, tree, line, renderer, operation);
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
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let kit = self.kit;
        let measure = self.measure(layout.bounds());
        let state = tree.state.downcast_mut::<State>();
        let handle = measure.handle(&kit, state.offset);

        if let Some(held) = state.held {
            match event {
                Event::Mouse(mouse::Event::CursorMoved { .. })
                | Event::Touch(touch::Event::FingerMoved { .. }) => {
                    if let (Some(at), Some(handle)) =
                        (cursor.land().position(), handle)
                    {
                        let to =
                            measure.offset_at(&kit, at.y - held, handle.height);
                        Self::scroll(state, to, &measure, shell);
                    }
                    shell.capture_event();
                    return;
                }
                Event::Mouse(mouse::Event::ButtonReleased(_))
                | Event::Touch(
                    touch::Event::FingerLifted { .. }
                    | touch::Event::FingerLost { .. },
                ) => {
                    state.held = None;
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
                _ => {}
            }
        }

        let in_body = cursor
            .position_over(measure.body)
            .filter(|at| viewport.contains(*at));
        let rail = measure.rail(&kit);
        let on_rail =
            handle.is_some() && in_body.is_some_and(|at| rail.contains(at));
        let mut lines = layout.children();
        let head = lines.next().expect("the names of the columns");
        crate::arrange::update(
            &mut self.head,
            &mut tree.children[0],
            event,
            head,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        // Rows end at the edge of the body, so a cell below the names of the
        // columns must not feel the pointer there.
        let inside = if in_body.is_some() && !on_rail {
            cursor
        } else {
            cursor.levitate()
        };
        let visible = measure.body.intersection(viewport).unwrap_or_default();
        for (((_, cells), tree), line) in
            self.body.iter_mut().zip(&mut tree.children[1..]).zip(lines)
        {
            crate::arrange::update(
                cells, tree, event, line, inside, renderer, clipboard, shell,
                &visible,
            );
        }

        let state = tree.state.downcast_mut::<State>();
        let under = in_body.filter(|_| !on_rail).and_then(|at| {
            let y = f64::from(at.y - measure.body.y) + state.offset;
            let index = (y / f64::from(measure.row)) as usize;
            (index < self.count).then_some(index)
        });
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                let free = !shell.is_event_captured();
                let here = free && in_body.is_some();
                if state.focus.press(here && self.on_select.is_some()) {
                    shell.request_redraw();
                }
                if !free {
                    return;
                }
                if let (true, Some(handle), Some(at)) =
                    (on_rail, handle, in_body)
                {
                    // Beside the handle, its middle jumps to the pointer.
                    let held = if handle.contains(at) {
                        at.y - handle.y
                    } else {
                        handle.height / 2.0
                    };
                    let to =
                        measure.offset_at(&kit, at.y - held, handle.height);
                    state.held = Some(held);
                    Self::scroll(state, to, &measure, shell);
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
                let (Some(index), Some(at)) = (under, in_body) else {
                    return;
                };
                let last = state
                    .click
                    .filter(|(row, _)| *row == index)
                    .map(|(_, click)| click);
                let click = mouse::Click::new(at, mouse::Button::Left, last);
                state.click = Some((index, click));
                if let Some(on_select) = &self.on_select {
                    if self.selected != Some(index) {
                        shell.publish(on_select(index));
                    }
                    shell.capture_event();
                }
                if click.kind() == mouse::click::Kind::Double
                    && let Some(on_open) = &self.on_open
                {
                    shell.publish(on_open(index));
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta })
                if in_body.is_some() && !shell.is_event_captured() =>
            {
                let by = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => {
                        -y * measure.row * 1.5
                    }
                    mouse::ScrollDelta::Pixels { y, .. } => -y,
                };
                let to = state.offset + f64::from(by);
                // At its end the table lets the page around it scroll.
                if Self::scroll(state, to, &measure, shell) {
                    shell.capture_event();
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(key),
                modifiers,
                ..
            }) if state.focus != Focus::None
                && modifiers.is_empty()
                && !shell.is_event_captured() =>
            {
                if state.focus.key() {
                    shell.request_redraw();
                }
                if *key == Named::Enter {
                    if let (Some(on_open), Some(index)) =
                        (&self.on_open, self.selected)
                    {
                        shell.publish(on_open(index));
                        shell.capture_event();
                    }
                    return;
                }
                let row = f64::from(measure.row);
                let page = (measure.body.height / measure.row).floor();
                // Without a row to choose, the keys move the upper edge.
                let from = match self.on_select {
                    Some(_) => self.selected,
                    None => Some((state.offset / row).round() as usize),
                };
                let page = (page as usize).max(1);
                let Some(next) = led(*key, from, self.count, page) else {
                    return;
                };
                shell.capture_event();
                match &self.on_select {
                    Some(on_select) if self.selected != Some(next) => {
                        shell.publish(on_select(next));
                    }
                    Some(_) => {}
                    None => {
                        let to = next as f64 * row;
                        Self::scroll(state, to, &measure, shell);
                    }
                }
            }
            _ => {}
        }
        let hovered = under.filter(|_| self.on_select.is_some());
        if state.hovered != hovered || state.over_rail != on_rail {
            state.hovered = hovered;
            state.over_rail = on_rail;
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
        let state = tree.state.downcast_ref::<State>();
        let mut lines = layout.children();
        let head = lines.next().expect("the names of the columns");
        let over = crate::arrange::interaction(
            &self.head,
            &tree.children[0],
            head,
            cursor,
            viewport,
            renderer,
        );
        let measure = self.measure(layout.bounds());
        if over != mouse::Interaction::None
            || state.over_rail
            || !cursor.is_over(measure.body)
        {
            return over;
        }
        let inside = self
            .body
            .iter()
            .zip(&tree.children[1..])
            .zip(lines)
            .map(|(((_, cells), tree), line)| {
                crate::arrange::interaction(
                    cells, tree, line, cursor, viewport, renderer,
                )
            })
            .max()
            .unwrap_or_default();
        if inside == mouse::Interaction::None && state.hovered.is_some() {
            mouse::Interaction::Pointer
        } else {
            inside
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
        let kit = &self.kit;
        let state = tree.state.downcast_ref::<State>();
        let measure = self.measure(layout.bounds());
        let mut lines = layout.children();
        let head = lines.next().expect("the names of the columns");
        crate::arrange::draw(
            &self.head,
            &tree.children[0],
            renderer,
            theme,
            style,
            head,
            cursor,
            viewport,
        );
        quad(
            renderer,
            strip(head.bounds(), Side::Bottom, 1.0),
            tone::seam_strong(),
        );
        let Some(visible) = measure.body.intersection(viewport) else {
            return;
        };
        renderer.with_layer(visible, |renderer| {
            let rows = self.body.iter().zip(&tree.children[1..]).zip(lines);
            for (((index, cells), tree), line) in rows {
                let selected = self.selected == Some(*index);
                let hovered = state.hovered == Some(*index);
                let bounds = line.bounds();
                let mark = Mark::new(Side::Left, kit.px(3.0), kit.mark());
                Paint {
                    fill: match (selected, hovered) {
                        (true, _) => Some(tone::selected()),
                        (_, true) => Some(tone::hover()),
                        _ => None,
                    },
                    mark: selected.then_some(mark),
                    ..Paint::none().edge(Side::Bottom, tone::seam())
                }
                .draw(renderer, bounds);
                let style = renderer::Style {
                    text_color: kit.ink(Ink::Text),
                };
                crate::arrange::draw(
                    cells, tree, renderer, theme, &style, line, cursor,
                    &visible,
                );
                if selected && state.focus == Focus::Shown {
                    paint::ring(renderer, bounds, kit);
                }
            }
        });
        let marked = self.selected.is_some_and(|index| {
            self.body.iter().any(|(row, _)| *row == index)
        });
        renderer.with_layer(visible, |renderer| {
            if let Some(handle) = measure.handle(kit, state.offset) {
                let color = kit.ink(Ink::Dim);
                let strength = if state.held.is_some() || state.over_rail {
                    1.0
                } else {
                    0.45
                };
                let color = Color {
                    a: strength,
                    ..color
                };
                let inset = kit.px(2.0);
                quad(renderer, handle.shrink([0.0, inset]), color);
            }
            // With no row to show it on, the whole table shows the keyboard.
            if state.focus == Focus::Shown && !marked {
                paint::ring(renderer, measure.body, kit);
            }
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
        let lines = std::iter::once(&mut self.head)
            .chain(self.body.iter_mut().map(|(_, cells)| cells));
        let overlays: Vec<_> = lines
            .zip(&mut tree.children)
            .zip(layout.children())
            .filter_map(|((cells, tree), line)| {
                crate::arrange::overlays(
                    cells,
                    tree,
                    line,
                    renderer,
                    viewport,
                    translation,
                )
            })
            .collect();
        (!overlays.is_empty())
            .then(|| overlay::Group::with_children(overlays).overlay())
    }
}

/// The row a key leads to.
fn led(
    key: Named,
    selected: Option<usize>,
    count: usize,
    page: usize,
) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match (key, selected) {
        (Named::Home, _) => 0,
        (Named::End, _) => last,
        (Named::ArrowDown | Named::PageDown, None) => 0,
        (Named::ArrowUp | Named::PageUp, None) => last,
        (Named::ArrowDown, Some(at)) => (at + 1).min(last),
        (Named::ArrowUp, Some(at)) => at.min(last).saturating_sub(1),
        (Named::PageDown, Some(at)) => (at + page).min(last),
        (Named::PageUp, Some(at)) => at.min(last).saturating_sub(page),
        _ => return None,
    })
}

impl<'a, Message: 'a> From<Table<'a, Message>> for Element<'a, Message> {
    fn from(table: Table<'a, Message>) -> Self {
        Self::new(table)
    }
}

/// An empty cell, for a column that has nothing to say about a row.
pub fn blank<'a, Message: 'a>() -> Element<'a, Message> {
    Space::new().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_rows_in_view_exist() {
        // Ten rows fit, an eleventh shows while two are cut.
        assert_eq!(in_view(0.0, 420.0, 42.0, 10_000), 0..10);
        assert_eq!(in_view(10.0, 420.0, 42.0, 10_000), 0..11);
        assert_eq!(in_view(0.0, 420.0, 42.0, 3), 0..3);
        assert_eq!(in_view(0.0, 420.0, 42.0, 0), 0..0);
        assert_eq!(in_view(0.0, 0.0, 42.0, 5), 0..0);
        // The table became shorter while it was scrolled down.
        assert!(in_view(90_000.0, 420.0, 42.0, 5).is_empty());
    }

    #[test]
    fn the_last_row_ends_where_the_table_ends() {
        for count in [10, 11, 10_000, 1_000_000] {
            let end = furthest(430.0, 42.0, count);
            let view = in_view(end, 430.0, 42.0, count);
            assert_eq!(view.end, count);
            let bottom = count as f64 * 42.0 - end;
            assert!(count < 11 || (bottom - 430.0).abs() < 0.01);
        }
        assert_eq!(furthest(430.0, 42.0, 3), 0.0);
    }

    #[test]
    fn a_row_is_brought_into_view_by_the_shortest_way() {
        assert_eq!(towards(0.0, 420.0, 42.0, 3), 0.0);
        // One row below the fold moves the table by one row.
        assert_eq!(towards(0.0, 420.0, 42.0, 10), 42.0);
        assert_eq!(towards(4200.0, 420.0, 42.0, 50), 2100.0);
        let end = furthest(420.0, 42.0, 1000);
        assert_eq!(towards(0.0, 420.0, 42.0, 999), end);
        // A body lower than a row shows the top of it.
        assert_eq!(towards(0.0, 20.0, 42.0, 5), 210.0);
    }

    #[test]
    fn keys_stop_at_the_ends() {
        let key = |key, at| led(key, at, 100, 10);
        assert_eq!(key(Named::ArrowDown, Some(99)), Some(99));
        assert_eq!(key(Named::ArrowUp, Some(0)), Some(0));
        assert_eq!(key(Named::PageDown, Some(95)), Some(99));
        assert_eq!(key(Named::PageUp, Some(5)), Some(0));
        assert_eq!(key(Named::End, None), Some(99));
        assert_eq!(key(Named::ArrowDown, None), Some(0));
        assert_eq!(key(Named::ArrowUp, None), Some(99));
        // The selected row is gone since the list became shorter.
        assert_eq!(led(Named::ArrowUp, Some(400), 100, 10), Some(98));
        assert_eq!(led(Named::ArrowDown, Some(0), 0, 10), None);
        assert_eq!(key(Named::Tab, Some(3)), None);
    }

    #[test]
    fn narrow_tables_let_the_least_important_columns_go() {
        let columns = [
            column("title", "Title", 200.0).grows(2),
            column("size", "Size", 80.0).right(),
            column("path", "Folder", 160.0).grows(1).leaves(2),
            column("added", "Added", 90.0).leaves(1),
        ];
        let stays = |room| {
            plan(&columns, room, 14.0, 1.0)
                .iter()
                .map(Option::is_some)
                .collect::<Vec<_>>()
        };
        assert_eq!(stays(900.0), [true, true, true, true]);
        assert_eq!(stays(450.0), [true, true, false, true]);
        assert_eq!(stays(300.0), [true, true, false, false]);
        // What stays fits exactly, whatever the room.
        for room in [900.0, 450.0, 300.0, 120.0] {
            let places = plan(&columns, room, 14.0, 1.0);
            let last = places.iter().flatten().next_back().unwrap();
            assert!((last.0 + last.1 - room).abs() < 0.1, "{room}: {last:?}");
        }
        // Larger text needs more room for the same columns.
        let large = plan(&columns, 700.0, 21.0, 1.5);
        assert!(large[2].is_none() && large[3].is_some());
    }
}
