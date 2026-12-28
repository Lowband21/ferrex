//! Seams: the lines between panes, which can be dragged.
//!
//! A [`Seam`] says where a line starts and how far it may go. It is meant for
//! a `const`, so that a page's view and its update agree on it:
//!
//! ```
//! use ferrex_player_kit::seam::Seam;
//!
//! const MACHINE: Seam =
//!     Seam::share("overview.machine", 0.38).min(260.0).rest(300.0);
//! ```
//!
//! What the user made of it is a [`Pane`]. All of them live in one [`Panes`],
//! plain data that the app stores for each device. A pane keeps the size it was
//! given: in a window too small for it, it is only shown smaller.

use crate::color::mix;
use crate::focus::{Lent, Seen};
use crate::paint::{self, Paint, Side, quad};
use crate::press::Focus;
use crate::tokens::{Ink, Kit, tone};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, overlay,
    renderer,
};
use iced::keyboard::{self, Key, key::Named};
use iced::{
    Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector,
    touch,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How large a pane is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Extent {
    /// A number of units at 100% text scale. For panes along the side, which
    /// keep their width when the window grows.
    Units(f32),
    /// A share of the room for both panes. For panes that grow with the
    /// window.
    Share(f32),
}

/// What the user made of a seam.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    /// The size of the pane while it is open. A collapsed pane keeps it.
    pub size: Extent,
    /// Whether it is collapsed.
    #[serde(default)]
    pub collapsed: bool,
}

/// Where a seam starts and how far it may be dragged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seam {
    key: &'static str,
    start: Pane,
    min: f32,
    max: f32,
    rest: f32,
    collapsed_to: Option<f32>,
    closes: bool,
}

/// How far the arrow keys move a seam, in units. With Shift they go further.
const STEP: f32 = 16.0;
const STRIDE: f32 = 64.0;

impl Seam {
    const fn new(key: &'static str, size: Extent) -> Self {
        Self {
            key,
            start: Pane {
                size,
                collapsed: false,
            },
            min: 120.0,
            max: f32::INFINITY,
            rest: 120.0,
            collapsed_to: None,
            closes: false,
        }
    }

    /// A seam whose pane starts with a number of units and keeps its size when
    /// the window grows. The key names it among the stored sizes.
    pub const fn units(key: &'static str, units: f32) -> Self {
        Self::new(key, Extent::Units(units))
    }

    /// A seam whose pane starts with a share of the room and grows with the
    /// window.
    pub const fn share(key: &'static str, share: f32) -> Self {
        Self::new(key, Extent::Share(share))
    }

    /// The smallest its pane gets, in units.
    #[must_use]
    pub const fn min(self, min: f32) -> Self {
        Self { min, ..self }
    }

    /// The largest its pane gets, in units.
    #[must_use]
    pub const fn max(self, max: f32) -> Self {
        Self { max, ..self }
    }

    /// What the pane on the other side keeps, in units.
    #[must_use]
    pub const fn rest(self, rest: f32) -> Self {
        Self { rest, ..self }
    }

    /// Lets the pane collapse to a number of units when it is dragged well
    /// below its smallest size.
    #[must_use]
    pub const fn collapses_to(self, units: f32) -> Self {
        Self {
            collapsed_to: Some(units),
            ..self
        }
    }

    /// Says that nobody needs what lies in the pane any more once they push it
    /// shut. [`Change::shut`] then asks to close it, and the pane keeps its
    /// size for what comes next.
    #[must_use]
    pub const fn closes(self) -> Self {
        Self {
            closes: true,
            ..self
        }
    }

    /// Starts collapsed.
    #[must_use]
    pub const fn starts_collapsed(self) -> Self {
        Self {
            start: Pane {
                size: self.start.size,
                collapsed: true,
            },
            ..self
        }
    }

    /// Its name among the stored sizes.
    pub const fn key(&self) -> &'static str {
        self.key
    }

    /// A stored pane if this seam can use it, or else its start.
    ///
    /// Stored sizes come from a file that another version or a person may have
    /// written.
    fn known(&self, pane: Option<Pane>) -> Pane {
        let Some(pane) = pane else { return self.start };
        let usable = match (pane.size, self.start.size) {
            (Extent::Units(size), Extent::Units(_)) => {
                size.is_finite() && size > 0.0
            }
            (Extent::Share(size), Extent::Share(_)) => size > 0.0 && size < 1.0,
            _ => false,
        };
        Pane {
            size: if usable { pane.size } else { self.start.size },
            collapsed: pane.collapsed && self.collapsed_to.is_some(),
        }
    }

    /// The smallest and largest size in pixels, in a room for both panes.
    fn limits(&self, room: f32, scale: f32) -> (f32, f32) {
        let (min, rest) = (self.min * scale, self.rest * scale);
        if min + rest > room {
            // There is not enough for both, so both give way alike.
            let size = room * min / (min + rest).max(f32::EPSILON);
            return (size, size);
        }
        (min, (self.max * scale).clamp(min, room - rest))
    }

    /// The size of the pane in whole pixels, in a room for both panes, and
    /// whether it is collapsed.
    pub fn fit(
        &self,
        pane: Option<Pane>,
        room: f32,
        scale: f32,
    ) -> (f32, bool) {
        let pane = self.known(pane);
        let room = room.max(0.0);
        if let Some(units) = self.collapsed_to
            && pane.collapsed
        {
            return ((units * scale).min(room).round(), true);
        }
        let size = match pane.size {
            Extent::Units(units) => units * scale,
            Extent::Share(share) => share * room,
        };
        let (min, max) = self.limits(room, scale);
        (size.clamp(min, max).round(), false)
    }

    /// The pane after its edge was moved to `wanted` pixels.
    ///
    /// `before` is the pane as it was when the move began. A pane that
    /// collapses remembers that size, not the last one on the way.
    pub fn moved(
        &self,
        before: Option<Pane>,
        wanted: f32,
        room: f32,
        scale: f32,
    ) -> Pane {
        let (min, max) = self.limits(room.max(0.0), scale);
        if let Some(units) = self.collapsed_to
            && wanted < (units * scale + min) / 2.0
        {
            return Pane {
                collapsed: true,
                ..self.known(before)
            };
        }
        let size = wanted.clamp(min, max);
        Pane {
            size: match self.start.size {
                Extent::Units(_) => Extent::Units(size / scale),
                Extent::Share(_) => Extent::Share(size / room.max(1.0)),
            },
            collapsed: false,
        }
    }

    /// The pane after an arrow key moved its edge by a number of units.
    fn stepped(
        &self,
        pane: Option<Pane>,
        by: f32,
        room: f32,
        scale: f32,
    ) -> Pane {
        let (size, collapsed) = self.fit(pane, room, scale);
        let known = self.known(pane);
        if collapsed {
            // The first step out brings the old size back.
            return Pane {
                collapsed: by <= 0.0,
                ..known
            };
        }
        let (min, _) = self.limits(room, scale);
        if by < 0.0 && size <= min.round() && self.collapsed_to.is_some() {
            return Pane {
                collapsed: true,
                ..known
            };
        }
        // A step never falls through to collapsed on the way.
        self.moved(pane, (size + by * scale).max(min), room, scale)
    }
}

/// The sizes of all panes on this device, by the key of their seam.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Panes(BTreeMap<String, Pane>);

impl Panes {
    /// What the user made of a seam, or nothing if it was never moved.
    pub fn get(&self, seam: &Seam) -> Option<Pane> {
        self.0.get(seam.key).copied()
    }

    /// Takes over a change that a seam reported.
    pub fn apply(&mut self, change: Change) {
        match change.pane {
            Some(pane) => {
                self.0.insert(change.key.to_owned(), pane);
            }
            None => {
                self.0.remove(change.key);
            }
        }
    }

    /// Whether a pane is collapsed.
    pub fn is_collapsed(&self, seam: &Seam) -> bool {
        seam.known(self.get(seam)).collapsed
    }

    /// Collapses or opens a pane, as a button beside it does.
    pub fn collapse(&mut self, seam: &Seam, collapsed: bool) {
        let pane = Pane {
            collapsed,
            ..seam.known(self.get(seam))
        };
        self.0.insert(seam.key.to_owned(), pane);
    }

    /// Turns a pane from open to collapsed and back.
    pub fn toggle(&mut self, seam: &Seam) {
        self.collapse(seam, !self.is_collapsed(seam));
    }

    /// Forgets everything, so that all seams go back to their start.
    pub fn reset(&mut self) {
        self.0.clear();
    }
}

/// What the user did to a seam. Pass it to [`Panes::apply`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Change {
    /// The key of the seam.
    pub key: &'static str,
    /// The new pane. Nothing means the start of the seam.
    pub pane: Option<Pane>,
    /// Whether the move is over. Only then is it worth storing.
    pub settled: bool,
    /// Whether what lies in the pane should close, see [`Seam::closes`].
    pub shut: bool,
}

/// How two panes lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lie {
    /// Side by side.
    Across,
    /// One above the other.
    Down,
}

/// What becomes of the second pane.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Second {
    /// It lies beside the first one, with the seam between them.
    Beside,
    /// It is not there, and the first one has all the room.
    Absent,
    /// It lies over the first one along the far side, this many pixels wide.
    Over(f32),
}

/// Two panes with a seam between them.
///
/// The seam sizes the first pane, or the second with
/// [`second`](Split::second). It can be dragged, moved with the arrow keys and
/// set back with a double-click. Home and End go to the limits, and Enter
/// collapses and opens a pane that can collapse.
pub fn split<'a, Message: 'a>(
    kit: &Kit,
    seam: Seam,
    panes: &Panes,
    first: impl Into<Element<'a, Message>>,
    second: impl Into<Element<'a, Message>>,
) -> Split<'a, Message> {
    Split {
        kit: *kit,
        id: Id::from(format!("seam:{}", seam.key)),
        seam,
        pane: panes.get(&seam),
        lie: Lie::Across,
        sizes_second: false,
        slim: false,
        raised: false,
        way: Second::Beside,
        children: [first.into(), second.into()],
        on_change: None,
        on_close: None,
    }
}

/// See [`split`].
pub struct Split<'a, Message> {
    kit: Kit,
    id: Id,
    seam: Seam,
    pane: Option<Pane>,
    lie: Lie,
    sizes_second: bool,
    slim: bool,
    raised: bool,
    way: Second,
    children: [Element<'a, Message>; 2],
    on_change: Option<Box<dyn Fn(Change) -> Message + 'a>>,
    on_close: Option<Message>,
}

crate::opaque_debug!(Split);

impl<'a, Message> Split<'a, Message> {
    /// Puts the panes one above the other.
    #[must_use]
    pub fn down(self) -> Self {
        Self {
            lie: Lie::Down,
            ..self
        }
    }

    /// Sizes the second pane. The first one then takes what is left.
    #[must_use]
    pub fn second(self) -> Self {
        Self {
            sizes_second: true,
            ..self
        }
    }

    /// Draws the seam as a single line, for a strip that belongs to the frame.
    #[must_use]
    pub fn slim(self) -> Self {
        Self { slim: true, ..self }
    }

    /// Lets the second pane cast a shadow on the first.
    #[must_use]
    pub fn raised(self) -> Self {
        Self {
            raised: true,
            ..self
        }
    }

    /// Hears about every move. Without this the seam stands still.
    #[must_use]
    pub fn on_change(self, change: impl Fn(Change) -> Message + 'a) -> Self {
        Self {
            on_change: Some(Box::new(change)),
            ..self
        }
    }

    /// Gives all the room to the first pane, without a seam.
    ///
    /// Use this instead of leaving the split out, and an empty element for the
    /// second pane. The first pane then keeps the keyboard and its place when
    /// the second one comes and goes.
    #[must_use]
    pub fn alone(self, alone: bool) -> Self {
        if alone {
            Self {
                way: Second::Absent,
                ..self
            }
        } else {
            self
        }
    }

    /// Lays the second pane over the first as a sheet, `width` logical pixels
    /// wide. Escape sends `on_close`.
    #[must_use]
    pub fn sheet(self, width: f32, on_close: Message) -> Self {
        Self {
            way: Second::Over(width),
            raised: true,
            on_close: Some(on_close),
            ..self
        }
    }

    /// The thickness of the seam. It is odd, so that its grip has a middle.
    fn thickness(&self) -> f32 {
        if self.slim {
            return 1.0;
        }
        let thickness = self.kit.px(7.0);
        if thickness % 2.0 == 0.0 {
            thickness + 1.0
        } else {
            thickness
        }
    }

    fn along(&self, point: Point) -> f32 {
        match self.lie {
            Lie::Across => point.x,
            Lie::Down => point.y,
        }
    }

    fn room(&self, size: Size) -> f32 {
        let main = match self.lie {
            Lie::Across => size.width,
            Lie::Down => size.height,
        };
        (main - self.thickness()).max(0.0)
    }

    /// Whether the seam can be moved now.
    fn movable(&self) -> bool {
        self.way == Second::Beside && self.on_change.is_some()
    }

    /// Where both panes go in a room.
    fn places(&self, size: Size) -> [Rectangle; 2] {
        let whole = Rectangle::with_size(size);
        let nothing = Rectangle::with_size(Size::ZERO);
        match self.way {
            Second::Absent => [whole, nothing],
            Second::Over(width) => {
                let width = width.min(size.width);
                let x = size.width - width;
                [whole, Rectangle { x, width, ..whole }]
            }
            Second::Beside => {
                let room = self.room(size);
                let (sized, _) =
                    self.seam.fit(self.pane, room, self.kit.scale());
                let first = if self.sizes_second {
                    room - sized
                } else {
                    sized
                };
                let after = first + self.thickness();
                match self.lie {
                    Lie::Across => [
                        Rectangle {
                            width: first,
                            ..whole
                        },
                        Rectangle {
                            x: after,
                            width: room - first,
                            ..whole
                        },
                    ],
                    Lie::Down => [
                        Rectangle {
                            height: first,
                            ..whole
                        },
                        Rectangle {
                            y: after,
                            height: room - first,
                            ..whole
                        },
                    ],
                }
            }
        }
    }

    /// What shows of a pane. A sheet covers a part of the first one.
    fn seen(&self, index: usize, layout: Layout<'_>) -> Rectangle {
        let pane = layout.child(index).bounds();
        if index == 0 && matches!(self.way, Second::Over(_)) {
            let sheet = layout.child(1).bounds();
            return Rectangle {
                width: sheet.x - pane.x,
                ..pane
            };
        }
        pane
    }

    /// The seam itself, between the two panes of a layout.
    fn line(&self, layout: Layout<'_>) -> Rectangle {
        let bounds = layout.bounds();
        let first = layout.child(0).bounds();
        let thickness = self.thickness();
        match self.lie {
            Lie::Across => Rectangle {
                x: first.x + first.width,
                width: thickness,
                ..bounds
            },
            Lie::Down => Rectangle {
                y: first.y + first.height,
                height: thickness,
                ..bounds
            },
        }
    }

    /// Whether the pointer can take hold of the seam. It can a little beside
    /// what is drawn, too.
    fn holds(&self, layout: Layout<'_>, cursor: mouse::Cursor) -> bool {
        // The slim one lies on a bar with buttons and leaves them their room.
        let spare = self.kit.px(if self.slim { 4.0 } else { 3.0 });
        let line = self.line(layout);
        let grip = match self.lie {
            Lie::Across => line.expand([0.0, spare]),
            Lie::Down => line.expand([spare, 0.0]),
        };
        self.movable() && cursor.is_over(grip)
    }

    fn publish(
        &self,
        shell: &mut Shell<'_, Message>,
        pane: Option<Pane>,
        settled: bool,
    ) {
        if let Some(on_change) = &self.on_change {
            let collapsed = pane.is_some_and(|pane| pane.collapsed);
            let shut = self.seam.closes && settled && collapsed;
            let pane = pane.map(|pane| Pane {
                collapsed: collapsed && !shut,
                ..pane
            });
            shell.publish(on_change(Change {
                key: self.seam.key,
                pane,
                settled,
                shut,
            }));
        }
    }

    /// The pane after a move of the pointer.
    fn dragged(&self, drag: &Drag, at: Point, size: Size) -> Pane {
        let by = self.along(at) - drag.from;
        let by = if self.sizes_second { -by } else { by };
        let (room, scale) = (self.room(size), self.kit.scale());
        self.seam.moved(drag.before, drag.size + by, room, scale)
    }

    /// The pane after a key, while the seam holds the keyboard.
    fn pressed(&self, key: Named, far: bool, size: Size) -> Option<Pane> {
        let (room, scale) = (self.room(size), self.kit.scale());
        let (less, more) = match self.lie {
            Lie::Across => (Named::ArrowLeft, Named::ArrowRight),
            Lie::Down => (Named::ArrowUp, Named::ArrowDown),
        };
        // The arrows move the line. Seen from the second pane that is the
        // other way around.
        let (shrink, grow) = if self.sizes_second {
            (more, less)
        } else {
            (less, more)
        };
        let step = if far { STRIDE } else { STEP };
        let (min, max) = self.seam.limits(room, scale);
        let known = self.seam.known(self.pane);
        if key == grow {
            Some(self.seam.stepped(self.pane, step, room, scale))
        } else if key == shrink {
            Some(self.seam.stepped(self.pane, -step, room, scale))
        } else if key == Named::Home {
            Some(self.seam.moved(self.pane, min, room, scale))
        } else if key == Named::End {
            Some(self.seam.moved(self.pane, max, room, scale))
        } else if matches!(key, Named::Enter | Named::Space)
            && self.seam.collapsed_to.is_some()
        {
            Some(Pane {
                collapsed: !known.collapsed,
                ..known
            })
        } else {
            None
        }
    }
}

#[derive(Default)]
struct State {
    drag: Option<Drag>,
    hovered: bool,
    focus: Focus,
    click: Option<mouse::Click>,
    lent: Lent,
}

/// A move with the pointer, from where it began.
#[derive(Debug, Clone, Copy)]
struct Drag {
    from: f32,
    size: f32,
    before: Option<Pane>,
    now: Option<Pane>,
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for Split<'_, Message> {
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
        if !self.movable() {
            let state = tree.state.downcast_mut::<State>();
            state.drag = None;
            state.hovered = false;
            state.focus = Focus::None;
        }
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
        let nodes = self
            .places(size)
            .into_iter()
            .zip(self.children.iter_mut().zip(&mut tree.children))
            .map(|(place, (child, tree))| {
                let limits = layout::Limits::new(Size::ZERO, place.size());
                let node =
                    child.as_widget_mut().layout(tree, renderer, &limits);
                // The pane is as large as the seam says, whatever its content
                // makes of it.
                layout::Node::with_children(place.size(), vec![node])
                    .move_to(place.position())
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
        let line = self.line(layout);
        let seen = [0, 1].map(|index| self.seen(index, layout));
        let (movable, way) = (self.movable(), self.way);
        let Tree {
            state, children, ..
        } = tree;
        let focus = &mut state.downcast_mut::<State>().focus;
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for (index, (child, tree)) in self
                .children
                .iter_mut()
                .zip(children.iter_mut())
                .enumerate()
            {
                // Tab meets the seam where the eye does, between the panes.
                if index == 1 && movable {
                    operation.focusable(Some(&self.id), line, focus);
                }
                if index == 1 && way == Second::Absent {
                    break;
                }
                child.as_widget_mut().operate(
                    tree,
                    layout.child(index).child(0),
                    renderer,
                    &mut Seen::new(operation, seen[index]),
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
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let size = layout.bounds().size();
        let over = self.holds(layout, cursor);
        let state = tree.state.downcast_mut::<State>();

        if let Some(drag) = state.drag {
            match event {
                Event::Mouse(mouse::Event::CursorMoved { .. })
                | Event::Touch(touch::Event::FingerMoved { .. }) => {
                    if let Some(at) = cursor.land().position() {
                        let pane = Some(self.dragged(&drag, at, size));
                        if drag.now != pane {
                            state.drag = Some(Drag { now: pane, ..drag });
                            self.publish(shell, pane, false);
                        }
                    }
                    shell.capture_event();
                    return;
                }
                Event::Mouse(mouse::Event::ButtonReleased(
                    mouse::Button::Left,
                ))
                | Event::Touch(
                    touch::Event::FingerLifted { .. }
                    | touch::Event::FingerLost { .. },
                ) => {
                    state.drag = None;
                    if drag.now.is_some() {
                        self.publish(shell, drag.now, true);
                    }
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: Key::Named(Named::Escape),
                    ..
                }) => {
                    state.drag = None;
                    self.publish(shell, drag.before, true);
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
                _ => {}
            }
        }

        // A sheet lies over the first pane and hears about everything before
        // it does. Otherwise the panes do not touch and the order is that of
        // the eye.
        let sheet = matches!(self.way, Second::Over(_));
        let order = if sheet { [1, 0] } else { [0, 1] };
        let on_sheet = sheet && cursor.is_over(layout.child(1).bounds());
        for index in order {
            if index == 1 && self.way == Second::Absent {
                continue;
            }
            // Where the pointer is on the seam or on the sheet, it is not on
            // the pane below. That pane still hears about a press, to give
            // the keyboard up.
            let covered = over
                || state_of(&tree.state).drag.is_some()
                || (index == 0 && on_sheet);
            let inside = if covered { cursor.levitate() } else { cursor };
            let pane = layout.child(index);
            self.children[index].as_widget_mut().update(
                &mut tree.children[index],
                event,
                pane.child(0),
                inside,
                renderer,
                clipboard,
                shell,
                &pane.bounds().intersection(viewport).unwrap_or_default(),
            );
        }

        let state = tree.state.downcast_mut::<State>();
        let there = self.way != Second::Absent;
        let operate = |index: usize, operation: &mut dyn Operation| {
            self.children[index].as_widget_mut().operate(
                &mut tree.children[index],
                layout.child(index).child(0),
                renderer,
                operation,
            );
        };
        state.lent.follow(event, there, operate, shell);
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                let at = cursor
                    .position()
                    .filter(|_| over && !shell.is_event_captured());
                if state.focus.press(at.is_some()) {
                    shell.request_redraw();
                }
                let Some(at) = at else { return };
                let click =
                    mouse::Click::new(at, mouse::Button::Left, state.click);
                state.click = Some(click);
                shell.capture_event();
                shell.request_redraw();
                if click.kind() == mouse::click::Kind::Double {
                    self.publish(shell, None, true);
                    return;
                }
                let (from, scale) = (self.along(at), self.kit.scale());
                let (size, _) =
                    self.seam.fit(self.pane, self.room(size), scale);
                state.drag = Some(Drag {
                    from,
                    size,
                    before: self.pane,
                    now: None,
                });
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(key),
                modifiers,
                ..
            }) if !shell.is_event_captured() => {
                if *key == Named::Escape
                    && let Some(on_close) = &self.on_close
                {
                    shell.publish(on_close.clone());
                    shell.capture_event();
                    return;
                }
                if state.focus == Focus::None || !self.movable() {
                    return;
                }
                if state.focus.key() {
                    shell.request_redraw();
                }
                let other =
                    modifiers.control() || modifiers.alt() || modifiers.logo();
                let far = modifiers.shift();
                if !other && let Some(pane) = self.pressed(*key, far, size) {
                    self.publish(shell, Some(pane), true);
                    shell.capture_event();
                }
            }
            _ => {}
        }
        if matches!(event, Event::Keyboard(_)) {
            return;
        }
        // A seam inside that is being dragged takes the pointer for itself.
        let hovered =
            state.drag.is_some() || (over && !shell.is_event_captured());
        if state.hovered != hovered {
            state.hovered = hovered;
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
        let resizing = match self.lie {
            Lie::Across => mouse::Interaction::ResizingHorizontally,
            Lie::Down => mouse::Interaction::ResizingVertically,
        };
        if tree.state.downcast_ref::<State>().drag.is_some() {
            return resizing;
        }
        let over = self.holds(layout, cursor);
        let inside = if over { cursor.levitate() } else { cursor };
        let of = |index: usize| {
            self.children[index].as_widget().mouse_interaction(
                &tree.children[index],
                layout.child(index).child(0),
                inside,
                viewport,
                renderer,
            )
        };
        let interaction = match self.way {
            Second::Absent => of(0),
            Second::Over(_) => {
                of(usize::from(cursor.is_over(layout.child(1).bounds())))
            }
            Second::Beside => of(0).max(of(1)),
        };
        // A seam inside that is being dragged keeps its cursor while the
        // pointer crosses this one.
        if over && interaction == mouse::Interaction::None {
            resizing
        } else {
            interaction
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
        let state = tree.state.downcast_ref::<State>();
        let side = match self.lie {
            Lie::Across => Side::Left,
            Lie::Down => Side::Top,
        };
        let raised = self.raised && self.way != Second::Absent;
        for (index, (child, tree)) in
            self.children.iter().zip(&tree.children).enumerate()
        {
            let pane = layout.child(index);
            let Some(visible) = pane.bounds().intersection(viewport) else {
                continue;
            };
            let content = |renderer: &mut Renderer| {
                renderer.with_layer(visible, |renderer| {
                    child.as_widget().draw(
                        tree,
                        renderer,
                        theme,
                        style,
                        pane.child(0),
                        cursor,
                        &visible,
                    );
                });
            };
            if index == 1 || !raised {
                content(renderer);
                continue;
            }
            // The other pane casts a shadow on this one.
            let shadow = (layout.child(1).bounds(), side, *viewport);
            if self.way == Second::Beside {
                paint::beside_raised(renderer, shadow, content);
            } else {
                // A sheet lies above all of the page, and so does its shadow.
                content(renderer);
                renderer.with_layer(*viewport, |renderer| {
                    paint::cast(renderer, shadow.0, side);
                });
            }
        }
        if self.way == Second::Beside {
            renderer.with_layer(*viewport, |renderer| {
                let live = state.hovered || state.focus == Focus::Shown;
                self.draw_line(renderer, self.line(layout), live);
            });
        } else if matches!(self.way, Second::Over(_)) {
            renderer.with_layer(*viewport, |renderer| {
                let sheet = layout.child(1).bounds();
                let edge = Rectangle {
                    x: sheet.x - 1.0,
                    width: 1.0,
                    ..sheet
                };
                quad(renderer, edge, tone::seam_strong());
            });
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
        let present = if self.way == Second::Absent { 1 } else { 2 };
        let overlays: Vec<_> = self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .enumerate()
            .take(present)
            .filter_map(|(index, (child, tree))| {
                child.as_widget_mut().overlay(
                    tree,
                    layout.child(index).child(0),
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

fn state_of(state: &tree::State) -> &State {
    state.downcast_ref::<State>()
}

impl<Message> Split<'_, Message> {
    fn draw_line(&self, renderer: &mut Renderer, line: Rectangle, live: bool) {
        let mark = self.kit.mark();
        if self.slim {
            let wide = match self.lie {
                Lie::Across => line.expand([0.0, 1.0]),
                Lie::Down => line.expand([1.0, 0.0]),
            };
            if live {
                quad(renderer, wide, mark);
            } else {
                quad(renderer, line, tone::seam_strong());
            }
            return;
        }
        let (fill, edge, grip) = if live {
            (mix(tone::well(), mark, 0.2), mark, mark)
        } else {
            (tone::well(), tone::seam(), self.kit.ink(Ink::Dim))
        };
        let [near, far] = match self.lie {
            Lie::Across => [Side::Left, Side::Right],
            Lie::Down => [Side::Top, Side::Bottom],
        };
        Paint::fill(fill)
            .edge(near, edge)
            .edge(far, edge)
            .draw(renderer, line);
        let length = self.kit.px(26.0);
        let half = (self.thickness() / 2.0).floor();
        let grip_line = match self.lie {
            Lie::Across => Rectangle {
                x: line.x + half,
                y: (line.center_y() - length / 2.0).round(),
                width: 1.0,
                height: length.min(line.height),
            },
            Lie::Down => Rectangle {
                x: (line.center_x() - length / 2.0).round(),
                y: line.y + half,
                width: length.min(line.width),
                height: 1.0,
            },
        };
        quad(renderer, grip_line, grip);
    }
}

impl<'a, Message: Clone + 'a> From<Split<'a, Message>>
    for Element<'a, Message>
{
    fn from(split: Split<'a, Message>) -> Self {
        Self::new(split)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: Seam = Seam::units("list", 262.0)
        .min(200.0)
        .max(460.0)
        .rest(320.0)
        .collapses_to(0.0);
    const WALL: Seam = Seam::share("wall", 0.38).min(260.0).rest(300.0);

    fn units(size: f32) -> Option<Pane> {
        Some(Pane {
            size: Extent::Units(size),
            collapsed: false,
        })
    }

    #[test]
    fn a_pane_stays_between_its_limits_and_leaves_the_other_its_room() {
        assert_eq!(LIST.fit(None, 1000.0, 1.0), (262.0, false));
        assert_eq!(LIST.fit(units(50.0), 1000.0, 1.0), (200.0, false));
        assert_eq!(LIST.fit(units(900.0), 1000.0, 1.0), (460.0, false));
        // The room of the other pane counts more than the maximum.
        assert_eq!(LIST.fit(units(460.0), 700.0, 1.0), (380.0, false));
        // Units follow the text scale.
        assert_eq!(LIST.fit(None, 2000.0, 1.5), (393.0, false));
    }

    #[test]
    fn too_little_room_is_shared_instead_of_hiding_a_pane() {
        let (size, _) = LIST.fit(units(300.0), 260.0, 1.0);
        assert_eq!(size, 100.0);
        assert_eq!(LIST.fit(None, 0.0, 1.0), (0.0, false));
        assert_eq!(WALL.fit(None, -5.0, 1.0), (0.0, false));
    }

    #[test]
    fn a_size_from_a_larger_window_comes_back_with_it() {
        let mut panes = Panes::default();
        let pane = LIST.moved(None, 455.0, 1600.0, 1.0);
        panes.apply(Change {
            key: LIST.key(),
            pane: Some(pane),
            settled: true,
            shut: false,
        });
        let stored = serde_json::to_string(&panes).unwrap();
        let panes: Panes = serde_json::from_str(&stored).unwrap();
        // The small window shows less of it but does not forget the size.
        assert_eq!(LIST.fit(panes.get(&LIST), 640.0, 1.0).0, 320.0);
        assert_eq!(LIST.fit(panes.get(&LIST), 1600.0, 1.0).0, 455.0);
        // The same width in units on a device with larger text.
        assert_eq!(LIST.fit(panes.get(&LIST), 3200.0, 2.0).0, 910.0);
    }

    #[test]
    fn a_share_grows_with_the_window() {
        let pane = WALL.moved(None, 500.0, 1000.0, 1.0);
        assert_eq!(pane.size, Extent::Share(0.5));
        assert_eq!(WALL.fit(Some(pane), 2000.0, 1.0).0, 1000.0);
    }

    #[test]
    fn stored_nonsense_falls_back_to_the_start() {
        let stored = r#"{
            "list": {"size": {"units": -40.0}},
            "wall": {"size": {"units": 300.0}, "collapsed": true}
        }"#;
        let panes: Panes = serde_json::from_str(stored).unwrap();
        assert_eq!(LIST.fit(panes.get(&LIST), 1000.0, 1.0).0, 262.0);
        // Another kind of size, and a pane that cannot collapse.
        assert_eq!(WALL.fit(panes.get(&WALL), 1000.0, 1.0), (380.0, false));
        for size in [f32::NAN, f32::INFINITY, 0.0] {
            assert_eq!(LIST.fit(units(size), 1000.0, 1.0).0, 262.0);
        }
    }

    #[test]
    fn dragging_far_below_the_minimum_collapses_and_remembers_the_size() {
        let before = units(300.0);
        let near = LIST.moved(before, 120.0, 1000.0, 1.0);
        assert_eq!(near.size, Extent::Units(200.0));
        assert!(!near.collapsed);
        let far = LIST.moved(before, 90.0, 1000.0, 1.0);
        assert!(far.collapsed);
        assert_eq!(LIST.fit(Some(far), 1000.0, 1.0), (0.0, true));
        // Opening it brings the size from before the drag back.
        let mut panes = Panes::default();
        panes.apply(Change {
            key: LIST.key(),
            pane: Some(far),
            settled: true,
            shut: false,
        });
        panes.toggle(&LIST);
        assert_eq!(LIST.fit(panes.get(&LIST), 1000.0, 1.0), (300.0, false));
        // A seam without a collapsed size stops at its minimum.
        assert!(!WALL.moved(None, 10.0, 1000.0, 1.0).collapsed);
    }

    #[test]
    fn arrow_keys_stop_at_the_minimum_before_they_collapse() {
        let mut pane = units(210.0);
        pane = Some(LIST.stepped(pane, -STEP, 1000.0, 1.0));
        assert_eq!(LIST.fit(pane, 1000.0, 1.0), (200.0, false));
        pane = Some(LIST.stepped(pane, -STEP, 1000.0, 1.0));
        assert_eq!(LIST.fit(pane, 1000.0, 1.0), (0.0, true));
        pane = Some(LIST.stepped(pane, -STEP, 1000.0, 1.0));
        assert_eq!(LIST.fit(pane, 1000.0, 1.0), (0.0, true));
        pane = Some(LIST.stepped(pane, STEP, 1000.0, 1.0));
        assert_eq!(LIST.fit(pane, 1000.0, 1.0), (200.0, false));
        // At the other end nothing moves any more.
        let widest = Some(LIST.stepped(units(455.0), STRIDE, 1000.0, 1.0));
        assert_eq!(LIST.fit(widest, 1000.0, 1.0), (460.0, false));
    }

    #[test]
    fn a_pane_that_starts_collapsed_opens_to_its_start() {
        const STRIP: Seam = Seam::units("strip", 220.0)
            .collapses_to(34.0)
            .starts_collapsed();
        let mut panes = Panes::default();
        assert!(panes.is_collapsed(&STRIP));
        assert_eq!(STRIP.fit(None, 900.0, 1.0), (34.0, true));
        panes.toggle(&STRIP);
        assert_eq!(STRIP.fit(panes.get(&STRIP), 900.0, 1.0), (220.0, false));
        panes.reset();
        assert!(panes.is_collapsed(&STRIP));
    }
}
