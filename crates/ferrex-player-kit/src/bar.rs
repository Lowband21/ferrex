//! The bars that frame the work: cells along the top of the window, the bar
//! on a panel, tabs, and the strip along the bottom.

use crate::action::{Action, Setting};
use crate::arrange::{Arranged, Joined, Rule, ends, joined};
use crate::label::{icon, label, label_width};
use crate::paint::{Mark, Paint, Side};
use crate::press::press;
use crate::surface::{rule, surface};
use crate::tokens::{Ink, Kit, Type, height, space, tone};
use iced::advanced::text::IntoFragment;
use iced::advanced::widget::Id;
use iced::widget::{Column, Row, Space, row};
use iced::{Alignment, Element, Length, Point, Rectangle, Size};
use lucide_icons::Icon;
use std::borrow::Cow;

/// A square cell in the header, or a tab.
///
/// Without a message it only shows something.
pub fn cell<'a, Message: 'a>(
    kit: &Kit,
    name: impl IntoFragment<'a>,
) -> Cell<'a, Message> {
    Cell {
        kit: *kit,
        name: name.into_fragment(),
        width: Length::Shrink,
        note: None,
        icon: None,
        ink: None,
        strong: false,
        bare: false,
        tight: false,
        selected: false,
        on_press: None,
        id: None,
    }
}

/// See [`cell`].
pub struct Cell<'a, Message> {
    kit: Kit,
    name: Cow<'a, str>,
    width: Length,
    note: Option<(Cow<'a, str>, Ink)>,
    icon: Option<Icon>,
    ink: Option<Ink>,
    strong: bool,
    bare: bool,
    tight: bool,
    selected: bool,
    on_press: Option<Message>,
    id: Option<Id>,
}

crate::opaque_debug!(Cell);

impl<'a, Message> Cell<'a, Message> {
    /// Reserve the same space across updates to this cell, for example a count.
    #[must_use]
    pub fn width(self, width: impl Into<Length>) -> Self {
        Self {
            width: width.into(),
            ..self
        }
    }

    /// Adds a smaller remark, such as a version or a count.
    #[must_use]
    pub fn note(self, note: impl IntoFragment<'a>, ink: Ink) -> Self {
        Self {
            note: Some((note.into_fragment(), ink)),
            ..self
        }
    }

    /// Puts a sign before the name.
    #[must_use]
    pub fn icon(self, icon: Icon) -> Self {
        Self {
            icon: Some(icon),
            ..self
        }
    }

    /// Gives the name and the sign a meaning.
    #[must_use]
    pub fn ink(self, ink: Ink) -> Self {
        Self {
            ink: Some(ink),
            ..self
        }
    }

    /// Sets the name in a heavier weight.
    #[must_use]
    pub fn strong(self) -> Self {
        Self {
            strong: true,
            ..self
        }
    }

    /// Leaves out its ground, for one side of a switch. Its brighter word and
    /// the line below it already mark the choice.
    #[must_use]
    pub fn bare(self) -> Self {
        Self { bare: true, ..self }
    }

    /// Marks it as the place the user is in.
    #[must_use]
    pub fn selected(self, selected: bool) -> Self {
        Self { selected, ..self }
    }

    /// Sends a message when it is pressed.
    #[must_use]
    pub fn on_press(self, message: Message) -> Self {
        Self {
            on_press: Some(message),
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
}

impl<Message> Cell<'_, Message> {
    /// The air at its sides and between its parts, in units.
    fn air(&self) -> (f32, f32) {
        if self.tight {
            (10.0, 6.0)
        } else {
            (space::EDGE, 10.0)
        }
    }

    /// How wide it is as long as nothing of it is cut, in logical pixels.
    fn whole(&self) -> f32 {
        let kit = &self.kit;
        let (side, gap) = self.air();
        let sign = self.icon.map_or(0.0, |_| kit.px(17.0 + gap));
        let note = self.note.as_ref().map_or(0.0, |(note, _)| {
            label_width(kit, note, Type::Small) + kit.px(gap)
        });
        let name = label_width(kit, &self.name, Type::Body);
        (sign + name + note + 2.0 * kit.px(side)).ceil()
    }
}

impl<'a, Message: Clone + 'static> Cell<'a, Message> {
    fn view(self) -> Element<'a, Message> {
        let kit = self.kit.lit(self.selected);
        let (side, gap) = self.air();
        let (bare, selected) = (self.bare, self.selected);
        let paint = move |hovered: bool, pressed: bool| {
            let fill = if pressed {
                tone::pressed()
            } else if selected {
                tone::selected()
            } else if hovered {
                tone::hover()
            } else {
                tone::track()
            };
            let answers = !selected && (hovered || pressed);
            let ink = if bare && !selected && !answers {
                Ink::Soft
            } else {
                Ink::Text
            };
            let mark = Mark::new(Side::Bottom, kit.px(2.0), kit.mark());
            Paint {
                fill: (!bare || answers).then_some(fill),
                ..Paint::none()
            }
            .text(kit.ink(ink))
            .mark(selected.then_some(mark))
        };
        let sign = self.icon.map(|sign| {
            let sign = icon(&kit, sign);
            match self.ink {
                Some(ink) => sign.ink(ink),
                None => sign,
            }
        });
        let name = label(&kit, self.name.clone());
        let name = match self.ink {
            Some(ink) => name.ink(ink),
            None => name,
        };
        let name = if self.strong { name.strong() } else { name };
        let note = self
            .note
            .map(|(note, ink)| label(&kit, note).size(Type::Small).ink(ink));
        let content = Row::new()
            .push(sign)
            .push(name)
            .push(note)
            .spacing(kit.px(gap))
            .align_y(Alignment::Center);
        let padding = kit.pad(0.0, side);
        let Some(message) = self.on_press else {
            return surface(paint(false, false), content)
                .width(self.width)
                .padding(padding)
                .height(Length::Fill)
                .align_y(Alignment::Center)
                .into();
        };
        let control = press(&kit, content, move |status| {
            paint(status.hovered, status.pressed)
        })
        .padding(padding)
        .height(Length::Fill)
        .width(self.width)
        .named(self.name)
        .on_press(message);
        match self.id {
            Some(id) => control.id(id).into(),
            None => control.into(),
        }
    }
}

impl<'a, Message: Clone + 'static> From<Cell<'a, Message>>
    for Element<'a, Message>
{
    fn from(cell: Cell<'a, Message>) -> Self {
        cell.view()
    }
}

/// The header of the window: cells at both ends, and something between them
/// that takes the rest, such as a search.
pub fn header<'a, Message: Clone + 'static>(
    kit: &Kit,
    lead: impl IntoIterator<Item = Cell<'a, Message>>,
    middle: impl Into<Element<'a, Message>>,
    trail: impl IntoIterator<Item = Cell<'a, Message>>,
) -> Element<'a, Message> {
    let lead = joined(lead.into_iter().map(Element::from))
        .line(tone::seam_strong())
        .after()
        .height(Length::Fill);
    let trail = joined(trail.into_iter().map(Element::from))
        .line(tone::seam_strong())
        .before()
        .height(Length::Fill);
    let middle: Element<'a, Message> = middle.into();
    let cells = row![lead, middle, trail].height(Length::Fill);
    surface(Paint::fill(tone::track()), cells)
        .width(Length::Fill)
        .height(kit.px(height::HEADER))
        .padding(iced::Padding::ZERO.bottom(1.0))
        .edge(Side::Bottom, tone::seam_strong())
        .into()
}

/// A row of tabs. When it gets narrow, long names are shortened first.
pub fn tabs<'a, Message: 'a>(
    kit: &Kit,
    tabs: impl IntoIterator<Item = Cell<'a, Message>>,
) -> Tabs<'a, Message> {
    Tabs {
        kit: *kit,
        cells: tabs.into_iter().collect(),
        trail: None,
        room: f32::INFINITY,
    }
}

/// See [`tabs`].
pub struct Tabs<'a, Message> {
    kit: Kit,
    cells: Vec<Cell<'a, Message>>,
    trail: Option<Element<'a, Message>>,
    room: f32,
}

crate::opaque_debug!(Tabs);

impl<'a, Message> Tabs<'a, Message> {
    /// Puts something at the right end, such as how much of it is shown. It
    /// may come and go without the tabs losing the keyboard.
    #[must_use]
    pub fn trail(self, trail: impl Into<Option<Element<'a, Message>>>) -> Self {
        Self {
            trail: trail.into(),
            ..self
        }
    }

    /// Says how wide they can get, in logical pixels. Names that do not fit
    /// move closer together then, and go on on a second line before any of
    /// them is shortened.
    #[must_use]
    pub fn within(self, room: f32) -> Self {
        Self { room, ..self }
    }

    /// Takes what air is needed from the cells, and returns how many of them
    /// stand on a line.
    fn settle(&mut self) -> usize {
        let fit = |all: &[Cell<'a, Message>], room: f32| {
            all.iter().map(|one| one.whole() + 1.0).sum::<f32>() <= room
        };
        let many = self.cells.len();
        if many < 2 || fit(&self.cells, self.room) {
            return many;
        }
        for one in &mut self.cells {
            one.tight = true;
        }
        if fit(&self.cells, self.room) {
            return many;
        }
        for one in &mut self.cells {
            (one.tight, one.width) = (false, Length::Fill);
        }
        many.div_ceil(2)
    }
}

impl<'a, Message: Clone + 'static> From<Tabs<'a, Message>>
    for Element<'a, Message>
{
    fn from(mut tabs: Tabs<'a, Message>) -> Self {
        let kit = tabs.kit;
        let all = tabs.cells.len();
        let many = tabs.settle().max(1);
        let lines = all.div_ceil(many).max(1);
        let tall = kit.px(height::BAR);
        let mut cells = tabs.cells.into_iter();
        let rows = (0..lines).map(|at| {
            let row = joined(cells.by_ref().take(many).map(Element::from))
                .line(tone::seam_strong());
            let row = if lines > 1 { row.even() } else { row.after() };
            let above = (at > 0).then(|| rule(tone::seam_strong()));
            Column::new().push(above).push(row.height(tall)).into()
        });
        let cells = Column::with_children(rows);
        let walk = match lines {
            1 => crate::focus::Walk::Across,
            _ => crate::focus::Walk::Around(many),
        };
        let cells = crate::focus::arrows(walk, cells);
        let trail: Element<'a, Message> = match tabs.trail {
            Some(trail) => surface(Paint::none(), trail)
                .padding(iced::Padding::ZERO.right(kit.px(space::EDGE)))
                .into(),
            None => Space::new().into(),
        };
        let line = ends(cells, trail)
            .gap(kit.px(space::GAP))
            .keep(kit.px(220.0))
            .height(Length::Fill);
        surface(Paint::fill(tone::track()), line)
            .width(Length::Fill)
            .height((tall + 1.0) * lines as f32 + 1.0)
            .padding([1.0, 0.0])
            .edge(Side::Top, tone::seam_strong())
            .edge(Side::Bottom, tone::seam_strong())
            .into()
    }
}

/// The bar on top of a panel: a name, a remark and actions that are joined to
/// it at full height.
pub fn bar<'a, Message: 'a>(
    kit: &Kit,
    name: impl IntoFragment<'a>,
) -> Bar<'a, Message> {
    Bar {
        kit: *kit,
        name: name.into_fragment(),
        note: None,
        ink: Ink::Text,
        warm: false,
        tall: false,
        whole: false,
        back: None,
        input: None,
        actions: Vec::new(),
        trail: None,
    }
}

/// See [`bar`].
pub struct Bar<'a, Message> {
    kit: Kit,
    name: Cow<'a, str>,
    note: Option<Cow<'a, str>>,
    ink: Ink,
    warm: bool,
    tall: bool,
    whole: bool,
    back: Option<Action<'a, Message>>,
    input: Option<Element<'a, Message>>,
    actions: Vec<Action<'a, Message>>,
    trail: Option<Element<'a, Message>>,
}

crate::opaque_debug!(Bar);

impl<'a, Message> Bar<'a, Message> {
    /// Adds a remark after the name. It gives way before the name does.
    #[must_use]
    pub fn note(self, note: impl IntoFragment<'a>) -> Self {
        Self {
            note: Some(note.into_fragment()),
            ..self
        }
    }

    /// Shows all of its remark: below the name where there is too little room
    /// beside it. For one that somebody has to read, in a bar without a way
    /// back or an input.
    #[must_use]
    pub fn whole(self) -> Self {
        Self {
            whole: true,
            ..self
        }
    }

    /// Joins an action to the left end: the way back to where the panel was
    /// opened.
    #[must_use]
    pub fn back(self, action: impl Into<Option<Action<'a, Message>>>) -> Self {
        Self {
            back: action.into(),
            ..self
        }
    }

    /// Joins an action to the right end.
    #[must_use]
    pub fn action(
        mut self,
        action: impl Into<Option<Action<'a, Message>>>,
    ) -> Self {
        self.actions.extend(action.into());
        self
    }

    /// Puts something else at the right end, before the actions.
    #[must_use]
    pub fn trail(self, trail: impl Into<Element<'a, Message>>) -> Self {
        Self {
            trail: Some(trail.into()),
            ..self
        }
    }

    /// Turns it into the bar of a panel that asks for attention.
    #[must_use]
    pub fn attention(self) -> Self {
        Self {
            ink: Ink::Attention,
            warm: true,
            ..self
        }
    }

    /// Makes it as high as the header, for the one on top of a whole page.
    #[must_use]
    pub fn tall(self) -> Self {
        Self { tall: true, ..self }
    }

    /// Puts an input in the place of the remark, for a page that starts with
    /// what is typed here. The bar is tall then. In a narrow window the name
    /// may be empty; the input keeps the keyboard when it comes and goes.
    #[must_use]
    pub fn asks(self, input: impl Into<Element<'a, Message>>) -> Self {
        Self {
            input: Some(input.into()),
            ..self.tall()
        }
    }
}

/// Joins actions to the right end of a bar.
pub(crate) fn ending<'a, Message: Clone + 'static>(
    actions: Vec<Action<'a, Message>>,
    setting: Setting,
) -> Joined<'a, Message> {
    let line = match setting {
        Setting::WarmBar => tone::warm_seam(),
        Setting::Head => tone::seam_strong(),
        _ => tone::seam(),
    };
    joined(actions.into_iter().map(|one| one.view(setting)))
        .line(line)
        .before()
        .height(Length::Fill)
}

impl<'a, Message: Clone + 'static> From<Bar<'a, Message>>
    for Element<'a, Message>
{
    fn from(bar: Bar<'a, Message>) -> Self {
        let kit = bar.kit;
        let (seam, setting) = match (bar.warm, bar.tall) {
            (true, _) => (tone::warm_seam(), Setting::WarmBar),
            (_, true) => (tone::seam_strong(), Setting::Head),
            _ => (tone::seam(), Setting::Bar),
        };
        let (high, size, paint) = if bar.tall {
            (height::HEADER, Type::Heading, Paint::fill(tone::track()))
        } else {
            (height::BAR, Type::Body, Paint::none())
        };
        let asks = bar.input.is_some();
        let note = bar.note.filter(|_| !asks);
        let note =
            note.map(|note| label(&kit, note).size(Type::Small).ink(Ink::Dim));
        // The input has a margin of its own.
        let edge = match (bar.back.is_some(), bar.name.is_empty()) {
            (_, true) if asks => 0.0,
            (true, _) => space::GAP,
            _ => space::EDGE,
        };
        let name = label(&kit, bar.name).size(size).strong().ink(bar.ink);
        let none = bar.actions.is_empty();
        let gap = if none || bar.trail.is_none() {
            0.0
        } else {
            kit.px(space::GAP)
        };
        let before = Row::new().push(bar.trail);
        // The actions keep the keyboard when something comes before them.
        let mut trail = Row::new()
            .push(before.padding(iced::Padding::ZERO.right(gap)))
            .align_y(Alignment::Center);
        if none {
            trail =
                trail.push(Space::new().width(kit.px(space::EDGE)).height(1.0));
        } else {
            trail = trail.push(ending(bar.actions, setting));
        }
        let trail = trail.height(Length::Fill);
        if bar.whole {
            let note = note.unwrap_or_else(|| label(&kit, "")).lines(3);
            let line = Arranged {
                kit,
                children: vec![name.into(), note.into(), trail.into()],
                rule: named,
                cells: None,
            };
            return surface(paint, line)
                .width(Length::Fill)
                .padding(iced::Padding::ZERO.left(kit.px(edge)).bottom(1.0))
                .edge(Side::Bottom, seam)
                .into();
        }
        let words = surface(
            Paint::none(),
            Row::new()
                .push(name)
                .push(note.map(|note| note.fill().yields()))
                .spacing(kit.px(space::GAP))
                .align_y(Alignment::Center),
        )
        .padding(iced::Padding::ZERO.left(kit.px(edge)))
        .width(if asks { Length::Shrink } else { Length::Fill })
        .height(Length::Fill)
        .align_y(Alignment::Center);
        let back = bar.back.map(|back| {
            joined([back.view(setting)])
                .line(seam)
                .after()
                .height(Length::Fill)
        });
        // Each has its place also when it is not there, so that an input keeps
        // the keyboard.
        let lead = Row::new()
            .push(Row::new().push(back))
            .push(words)
            .push(bar.input)
            .height(Length::Fill);
        let line = ends(lead, trail).height(Length::Fill);
        let line = if asks {
            line.keep(kit.px(140.0))
        } else {
            line.gap(kit.px(space::GAP))
        };
        surface(paint, line)
            .width(Length::Fill)
            .height(kit.px(high))
            .padding(iced::Padding::ZERO.bottom(1.0))
            .edge(Side::Bottom, seam)
            .into()
    }
}

/// The strip along the bottom of the window: the newest line of the log, and
/// what is going on.
pub fn foot<'a, Message: Clone + 'static>(
    kit: &Kit,
    time: impl IntoFragment<'a>,
    line: impl IntoFragment<'a>,
    actions: impl IntoIterator<Item = Action<'a, Message>>,
) -> Element<'a, Message> {
    let words = row![
        icon(kit, Icon::AlignLeft).ink(Ink::Dim),
        label(kit, time).size(Type::Small).ink(Ink::Dim),
        label(kit, line).size(Type::Small).ink(Ink::Soft).fill(),
    ]
    .spacing(kit.px(space::GAP))
    .align_y(Alignment::Center);
    let lead = surface(Paint::none(), words)
        .padding(iced::Padding::ZERO.left(kit.px(space::EDGE)))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(Alignment::Center);
    let trail = ending(actions.into_iter().collect(), Setting::Foot);
    let line = ends(lead, trail)
        .gap(kit.px(space::GAP))
        .height(Length::Fill);
    surface(Paint::fill(tone::track()), line)
        .width(Length::Fill)
        .height(kit.px(height::FOOT))
        .into()
}

/// Where the name of a part of a page, its remark and its right end go.
///
/// The remark has a line of its own below the name, or several, where there is
/// too little room beside it. The right end is as high as both, and goes below
/// them where the name needs its room.
fn named(kit: &Kit, sizes: &[Size], room: f32) -> Vec<Rectangle> {
    let &[name, note, trail] = sizes else {
        return Vec::new();
    };
    let (gap, edge) = (kit.px(space::GAP), kit.px(space::EDGE));
    // Without anything at the right end, only the edge of the page is there.
    let aside = trail.width <= edge || name.width + gap + trail.width <= room;
    let words = if aside {
        (room - trail.width - gap).max(0.0)
    } else {
        (room - edge).max(0.0)
    };
    let beside = note.width <= 0.0 || name.width + gap + note.width <= words;
    let under = if beside { 0.0 } else { note.height };
    let tall = name.height + under;
    let least = kit.px(height::BAR) - 1.0;
    let high = if beside {
        least
    } else {
        least.max(tall + 2.0 * kit.px(9.0))
    };
    let top = ((high - tall) / 2.0).round();
    let at = |x: f32, y: f32, size: Size| {
        let size = Size::new(size.width.min(words - x), size.height);
        Rectangle::new(Point::new(x, y), size)
    };
    let remark = if beside {
        let y = ((high - note.height) / 2.0).round();
        at(name.width + gap, y, note)
    } else {
        at(0.0, top + name.height, note)
    };
    let wide = trail.width.min(room);
    let (y, height) = if aside { (0.0, high) } else { (high, least) };
    let end = Rectangle {
        x: room - wide,
        y,
        width: wide,
        height,
    };
    vec![at(0.0, top, name), remark, end]
}

/// Where a sentence, a remark and what belongs to the right end go.
///
/// They share a line if they can. If not, the remark gets a line of its own
/// below the sentence. The right end moves below both when the sentence needs
/// its room.
fn heading(kit: &Kit, sizes: &[Size], room: f32) -> Vec<Rectangle> {
    let &[sentence, note, trail] = sizes else {
        return Vec::new();
    };
    let (between, gap) = (kit.px(16.0), kit.px(space::GAP));
    let mut end = 0.0;
    let mut tall = sentence.height;
    let aside = trail.width > 0.0 && sentence.width + gap + trail.width <= room;
    if aside {
        end = gap + trail.width;
        tall = tall.max(trail.height);
    }
    let at = |x: f32, y: f32, size: Size| {
        let size = Size::new(size.width.min(room - x), size.height);
        Rectangle::new(Point::new(x, y), size)
    };
    let middle = |size: Size| ((tall - size.height) / 2.0).round();
    let first = at(0.0, middle(sentence), sentence);
    let mut last = at(room - trail.width, middle(trail), trail);
    let remark = if note.width <= 0.0
        || sentence.width + between + note.width + end <= room
    {
        // Both stand on the same line of writing, and the remark is smaller.
        at(sentence.width + between, first.y + kit.px(6.0), note)
    } else {
        let below = at(0.0, tall + kit.px(2.0), note);
        tall = below.y + below.height;
        below
    };
    if !aside {
        last = at(0.0, tall + gap, trail);
    }
    vec![first, remark, last]
}

/// The same for a remark that always lies below the sentence. The right end
/// goes beside both of them as long as the sentence can be read there.
fn beneath(kit: &Kit, sizes: &[Size], room: f32) -> Vec<Rectangle> {
    let &[sentence, note, trail] = sizes else {
        return Vec::new();
    };
    let (gap, air) = (kit.px(space::EDGE), kit.px(2.0));
    let under = if note.width > 0.0 {
        air + note.height
    } else {
        0.0
    };
    let tall = sentence.height + under;
    let least = sentence.width.min(kit.px(200.0));
    let aside = trail.width > 0.0 && least + gap + trail.width <= room;
    let (words, high) = if aside {
        (room - gap - trail.width, tall.max(trail.height))
    } else {
        (room, tall)
    };
    let top = ((high - tall) / 2.0).round();
    let line = |y: f32, size: Size| {
        let size = Size::new(size.width.min(words), size.height);
        Rectangle::new(Point::new(0.0, y), size)
    };
    let last = if aside {
        let y = ((high - trail.height) / 2.0).round();
        Rectangle::new(Point::new(room - trail.width, y), trail)
    } else {
        let size = Size::new(trail.width.min(room), trail.height);
        Rectangle::new(Point::new(0.0, high + kit.px(space::GAP)), size)
    };
    let below = top + sentence.height + air;
    vec![line(top, sentence), line(below, note), last]
}

/// The one sentence on top of a page: its name, or how things are.
pub fn statement<'a, Message: 'a>(
    kit: &Kit,
    sentence: impl IntoFragment<'a>,
) -> Statement<'a, Message> {
    Statement {
        kit: *kit,
        sentence: sentence.into_fragment(),
        note: None,
        trail: None,
        wide: false,
        below: false,
    }
}

/// See [`statement`].
pub struct Statement<'a, Message> {
    kit: Kit,
    sentence: Cow<'a, str>,
    note: Option<(Cow<'a, str>, Ink)>,
    trail: Option<Element<'a, Message>>,
    wide: bool,
    below: bool,
}

crate::opaque_debug!(Statement);

impl<'a, Message> Statement<'a, Message> {
    /// Adds a remark after it, or below it when there is too little room.
    #[must_use]
    pub fn note(self, note: impl IntoFragment<'a>, ink: Ink) -> Self {
        Self {
            note: Some((note.into_fragment(), ink)),
            ..self
        }
    }

    /// Puts something at the right end, such as actions for the whole page.
    #[must_use]
    pub fn trail(self, trail: impl Into<Element<'a, Message>>) -> Self {
        Self {
            trail: Some(trail.into()),
            ..self
        }
    }

    /// Puts the remark below the sentence, however much room there is beside
    /// it. For the name of one thing with a line about it.
    #[must_use]
    pub fn below(self) -> Self {
        Self {
            below: true,
            ..self
        }
    }

    /// Lets the right end lie at the edge of the page however wide it is, for
    /// a page whose content fills all of it, such as a wall of cards.
    #[must_use]
    pub fn wide(self) -> Self {
        Self { wide: true, ..self }
    }
}

impl<'a, Message: 'a> From<Statement<'a, Message>> for Element<'a, Message> {
    fn from(statement: Statement<'a, Message>) -> Self {
        let kit = statement.kit;
        let sentence = label(&kit, statement.sentence)
            .size(Type::Statement)
            .ink(Ink::Text)
            .lines(2)
            .strong();
        let none = (Cow::Borrowed(""), Ink::Dim);
        let (note, ink) = statement.note.unwrap_or(none);
        let note = label(&kit, note).ink(ink);
        let (rule, note): (Rule, _) = if statement.below {
            (beneath, note.lines(6))
        } else {
            (heading, note)
        };
        let trail = statement.trail.unwrap_or_else(|| Space::new().into());
        let line = Arranged {
            kit,
            children: vec![sentence.into(), note.into(), trail],
            rule,
            cells: None,
        };
        let line = surface(Paint::none(), line);
        let line = if statement.wide {
            line
        } else {
            line.measured(&kit)
        };
        line.width(Length::Fill)
            .padding(iced::Padding {
                top: kit.px(20.0),
                right: kit.px(space::EDGE),
                bottom: kit.px(16.0),
                left: kit.px(space::EDGE),
            })
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_remark_of_a_part_is_read_beside_or_below_its_name() {
        for scale in [1.0, 1.5] {
            let kit = Kit::new(scale);
            let sizes = [(110.0, 20.0), (300.0, 20.0), (150.0, 32.0)]
                .map(|(wide, tall)| Size::new(wide * scale, tall * scale));
            let whole = sizes.map(|size| size.width);
            let at = |room: f32| {
                let places = named(&kit, &sizes, room * scale);
                let all: [Rectangle; 3] = places.try_into().unwrap();
                assert_eq!(all[2].x + all[2].width, room * scale);
                all
            };
            let [name, note, trail] = at(584.0);
            assert_eq!([name, note, trail].map(|one| one.width), whole);
            assert!(note.x > name.x + name.width && note.y == name.y);
            assert!(note.x + note.width < trail.x);
            assert_eq!(trail.height, kit.px(height::BAR) - 1.0);

            let [name, note, trail] = at(583.0);
            assert_eq!([name, note, trail].map(|one| one.width), whole);
            assert_eq!((note.x, note.y), (0.0, name.y + name.height));
            assert!(trail.height > note.y + note.height);
            assert!(trail.y == 0.0 && trail.height > kit.px(height::BAR));
            // What is wider than that goes on on another line.
            let [_, note, trail] = at(410.0);
            assert_eq!(note.width, kit.px(248.0));
            assert!(note.width < trail.x);
            // A name is never cut for what belongs to the right end.
            let [name, note, trail] = at(270.0);
            assert_eq!([name.width, trail.width], [whole[0], whole[2]]);
            assert_eq!(note.width, kit.px(252.0));
            assert!(trail.y >= note.y + note.height);
        }
    }

    #[test]
    fn a_remark_gets_a_line_of_its_own_before_it_is_cut() {
        for scale in [1.0, 1.5] {
            let kit = Kit::new(scale);
            let sizes = [(448.0, 30.0), (200.0, 20.0), (234.0, 36.0)]
                .map(|(wide, tall)| Size::new(wide * scale, tall * scale));
            let whole = sizes.map(|size| size.width);
            let at = |room: f32| {
                let places = heading(&kit, &sizes, room * scale);
                let [sentence, note, trail] = places[..] else {
                    panic!("three places")
                };
                assert!((trail.x + trail.width) <= room * scale + 0.01);
                (sentence, note, trail)
            };
            let widths = |(sentence, note, trail): (_, _, _)| {
                [sentence, note, trail].map(|one: Rectangle| one.width)
            };
            // All of it on one line, then the remark on one of its own.
            let (sentence, note, trail) = at(910.0);
            assert_eq!(widths((sentence, note, trail)), whole);
            assert!(note.x >= sentence.x + sentence.width);
            assert!(note.x + note.width <= trail.x);
            for room in [909.0, 848.0, 694.0] {
                let (sentence, note, trail) = at(room);
                assert_eq!(widths((sentence, note, trail)), whole, "{room}");
                assert_eq!(note.x, 0.0);
                assert!(note.y >= sentence.y + sentence.height);
                assert!(note.y >= trail.y + trail.height);
                assert_eq!(trail.x + trail.width, room * scale);
            }
            // The actions leave the line before the sentence is cut.
            let (sentence, note, trail) = at(693.0);
            assert_eq!(widths((sentence, note, trail)), whole);
            assert_eq!(trail.x, 0.0);
            assert!(trail.y >= note.y + note.height);
            // What has a line of its own and still does not fit gets all of
            // it.
            let (sentence, note, _) = at(150.0);
            assert_eq!(sentence.width, 150.0 * scale);
            assert_eq!(note.width, 150.0 * scale);
        }
    }
}
