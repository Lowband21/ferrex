//! A setting: what it is, its control, and where its value comes from. And the
//! bar that holds changes back until they are applied.

use crate::action::{Action, Setting as Place, action};
use crate::arrange::{Arranged, ends, lines};
use crate::focus::Lent;
use crate::label::{icon, label, prose};
use crate::paint::{Edges, Mark, Paint, Side};
use crate::press::{Status, press};
use crate::surface::surface;
use crate::tokens::{Ink, Kit, Type, height, space, tone};
use iced::advanced::text::IntoFragment;
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
};
use iced::widget::{Column, Row, Space, row};
use iced::{
    Alignment, Color, Element, Event, Length, Padding, Point, Rectangle,
    Renderer, Size, Theme, Vector,
};
use lucide_icons::Icon;
use std::borrow::Cow;

/// Where the value of a setting comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source<'a> {
    /// Nobody set it.
    Default,
    /// It was set in this app.
    Here,
    /// A file or a system declares it, but it can be changed here. Its name
    /// follows, such as "NixOS".
    Declared(Cow<'a, str>),
    /// It cannot be changed here. The words say why, such as "Locked in
    /// NixOS".
    Locked(Cow<'a, str>),
    /// It was changed here and waits to be applied.
    Pending,
}

impl<'a> Source<'a> {
    fn words(self) -> Cow<'a, str> {
        match self {
            Self::Default => "Default".into(),
            Self::Here => "Set here".into(),
            Self::Declared(name) => format!("From {name}").into(),
            Self::Locked(words) => words,
            Self::Pending => "Not applied yet".into(),
        }
    }

    fn ink(&self) -> Ink {
        match self {
            Self::Here => Ink::Live,
            Self::Pending => Ink::Lead,
            _ => Ink::Dim,
        }
    }
}

/// Says where a value comes from, with a small square before the words. The
/// square is hollow for a default, and a lock when the value is fixed.
pub fn source<'a, Message: 'a>(
    kit: &Kit,
    source: Source<'a>,
) -> Element<'a, Message> {
    let words = source.clone().words();
    origin(kit, &source, words)
}

/// The same square with other words, for the list of all values a setting has.
pub fn origin<'a, Message: 'a>(
    kit: &Kit,
    source: &Source<'_>,
    words: impl IntoFragment<'a>,
) -> Element<'a, Message> {
    let ink = source.ink();
    let color = kit.ink(ink);
    let square: Element<'a, Message> = if let Source::Locked(_) = source {
        icon(kit, Icon::Lock).size(12.0).ink(ink).into()
    } else {
        let paint = if *source == Source::Default {
            Paint::none()
        } else {
            Paint::fill(color)
        };
        let side = kit.px(9.0);
        surface(paint.edges(Edges::all(color)), Space::new())
            .width(side)
            .height(side)
            .into()
    };
    row![square, label(kit, words).size(Type::Small).ink(ink)]
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center)
        .into()
}

/// One setting as a row: its name and help, its control, and where its value
/// comes from. When the row gets narrow the control moves below the words.
pub fn setting<'a, Message: 'a>(
    kit: &Kit,
    name: impl IntoFragment<'a>,
    control: impl Into<Element<'a, Message>>,
) -> Setting<'a, Message> {
    Setting {
        kit: *kit,
        name: name.into_fragment(),
        help: None,
        control: control.into(),
        source: Some(Source::Default),
        aside: None,
        undo: None,
        alone: false,
        selected: false,
        first: false,
        on_press: None,
        id: None,
    }
}

/// See [`setting`].
pub struct Setting<'a, Message> {
    kit: Kit,
    name: Cow<'a, str>,
    help: Option<Cow<'a, str>>,
    control: Element<'a, Message>,
    source: Option<Source<'a>>,
    aside: Option<Element<'a, Message>>,
    undo: Option<Message>,
    alone: bool,
    selected: bool,
    first: bool,
    on_press: Option<Message>,
    id: Option<Id>,
}

crate::opaque_debug!(Setting);

impl<'a, Message> Setting<'a, Message> {
    /// Says in a few words what it does.
    #[must_use]
    pub fn help(self, help: impl IntoFragment<'a>) -> Self {
        Self {
            help: Some(help.into_fragment()),
            ..self
        }
    }

    /// Says where its value comes from.
    #[must_use]
    pub fn source(self, source: Source<'a>) -> Self {
        Self {
            source: Some(source),
            ..self
        }
    }

    /// Leaves out where its value comes from, for what has no default, such
    /// as a name.
    #[must_use]
    pub fn plain(self) -> Self {
        Self {
            source: None,
            ..self
        }
    }

    /// Leaves out the room for that as well, for a form where nothing ever has
    /// a default. The control gets it.
    #[must_use]
    pub fn alone(self) -> Self {
        Self {
            alone: true,
            ..self.plain()
        }
    }

    /// Shows something else instead of where its value comes from, such as the
    /// value as other programs write it.
    #[must_use]
    pub fn aside(self, content: impl Into<Element<'a, Message>>) -> Self {
        Self {
            aside: Some(content.into()),
            ..self.plain()
        }
    }

    /// Adds a way back to the default beside where the value comes from, for
    /// a setting that applies at once.
    #[must_use]
    pub fn undo(self, message: Message) -> Self {
        Self {
            undo: Some(message),
            ..self
        }
    }

    /// Marks it as the one the inspector explains.
    #[must_use]
    pub fn selected(self, selected: bool) -> Self {
        Self { selected, ..self }
    }

    /// Leaves the line above it out, for the first row below a bar.
    #[must_use]
    pub fn first(self) -> Self {
        Self {
            first: true,
            ..self
        }
    }

    /// Sends a message when the row is pressed, to explain the setting. The
    /// control keeps its own presses.
    #[must_use]
    pub fn on_press(self, message: Message) -> Self {
        Self {
            on_press: Some(message),
            ..self
        }
    }

    /// Names the row, so that the keyboard can be sent here.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            id: Some(id.into()),
            ..self
        }
    }
}

impl<'a, Message: Clone + 'static> From<Setting<'a, Message>>
    for Element<'a, Message>
{
    fn from(setting: Setting<'a, Message>) -> Self {
        let kit = setting.kit.lit(setting.selected);
        let help = setting
            .help
            .map(|help| prose(&kit, help, Type::Small, Ink::Dim));
        let words = Column::new()
            .push(label(&kit, setting.name).strong().fill())
            .push(help)
            .width(Length::Fill);
        let has_undo = setting.undo.is_some();
        let undo = setting.undo.map(|undo| {
            action(&kit, "Back to the default")
                .only_icon(Icon::RotateCcw)
                .quiet()
                .on_press(undo)
        });
        let origin = Row::new()
            .push(setting.source.map(|from| source(&kit, from)))
            .push(setting.aside)
            .push(undo)
            .spacing(kit.px(space::TINY))
            .align_y(Alignment::Center);
        let cells = Cells {
            kit,
            children: [words.into(), setting.control, origin.into()],
            undo: has_undo,
            alone: setting.alone,
        };
        let (selected, first) = (setting.selected, setting.first);
        let paint = move |status: Status| Paint {
            fill: match (selected, status.hovered) {
                (true, _) => Some(tone::selected()),
                (_, true) => Some(mix_hover()),
                _ => None,
            },
            edges: if first {
                Edges::NONE
            } else {
                Edges::on(Side::Top, tone::seam())
            },
            mark: selected
                .then(|| Mark::new(Side::Left, kit.px(3.0), kit.mark())),
            text: Some(kit.ink(Ink::Text)),
            ..Paint::default()
        };
        let right = if setting.alone {
            space::EDGE
        } else {
            space::GAP
        };
        let padding = Padding {
            top: kit.px(13.0),
            right: kit.px(right),
            bottom: kit.px(13.0),
            left: kit.px(space::EDGE),
        };
        let Some(message) = setting.on_press else {
            return surface(paint(Status::default()), cells)
                .measured(&kit)
                .padding(padding)
                .width(Length::Fill)
                .into();
        };
        let row = press(&kit, cells, paint)
            .measured()
            .padding(padding)
            .width(Length::Fill)
            .on_press(message);
        match setting.id {
            Some(id) => row.id(id).into(),
            None => row.into(),
        }
    }
}

/// Settings are large. The usual tone under the pointer would flash across the
/// whole page, so this one is half as strong.
fn mix_hover() -> Color {
    crate::color::mix(tone::panel(), tone::hover(), 0.5)
}

/// The parts of a setting in their places. The way back to the default goes
/// away with its own press, and gives the keyboard to the control.
struct Cells<'a, Message> {
    kit: Kit,
    children: [Element<'a, Message>; 3],
    undo: bool,
    /// Whether there is no source, nor any room for it.
    alone: bool,
}

/// The widths of words, control and source side by side, or nothing if there
/// is too little room for that. All in units.
///
/// They follow from the room alone, so that the columns of all rows line up.
fn columns(room: f32, alone: bool) -> Option<[f32; 3]> {
    const GAPS: f32 = 2.0 * space::EDGE;
    let (words, control) = (186.0, 236.0);
    if alone {
        let rest = room - space::EDGE;
        // Their part begins at the edge, which the words keep clear of.
        let share = (room / 2.4 - space::EDGE).max(words);
        let fits = rest >= words + control;
        return fits.then_some([share, rest - share, 0.0]);
    }
    let source = if room >= 700.0 { 176.0 } else { 122.0 };
    let rest = room - GAPS - source;
    if rest < words + control {
        return None;
    }
    let share = (rest * 1.1 / 2.1).clamp(words, rest - control);
    Some([share, rest - share, source])
}

impl<Message> Widget<Message, Theme, Renderer> for Cells<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Lent>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Lent::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let kit = self.kit;
        let room = limits.max().width;
        let mut place = |index: usize, width: f32| {
            let size = Size::new(width.max(0.0), f32::INFINITY);
            self.children[index].as_widget_mut().layout(
                &mut tree.children[index],
                renderer,
                &layout::Limits::with_compression(
                    Size::ZERO,
                    size,
                    Size::new(false, true),
                ),
            )
        };
        let gap = kit.px(space::EDGE);
        if let Some(widths) = columns(room / kit.scale(), self.alone) {
            let mut x = 0.0;
            let mut nodes = Vec::with_capacity(3);
            for (index, units) in widths.into_iter().enumerate() {
                let width = (units * kit.scale()).round();
                nodes.push(place(index, width).move_to(Point::new(x, 0.0)));
                x += width + gap;
            }
            let tall = nodes
                .iter()
                .map(|node| node.size().height)
                .fold(0.0, f32::max);
            let nodes = nodes
                .into_iter()
                .map(|node| {
                    let bounds = node.bounds();
                    let y = ((tall - bounds.height) / 2.0).round();
                    node.move_to(Point::new(bounds.x, y))
                })
                .collect();
            return layout::Node::with_children(Size::new(room, tall), nodes);
        }
        // Words above, the control below them. The source stays beside the
        // words while there is room and goes last when there is not. It ends
        // where everything else in a panel does.
        let room = match self.alone {
            true => room,
            false => room - kit.px(space::EDGE - space::GAP),
        };
        let source = place(2, room);
        let beside =
            !self.alone && source.size().width + gap + kit.px(170.0) <= room;
        let wide = if beside {
            room - source.size().width - gap
        } else {
            room
        };
        let words = place(0, wide);
        let below = words.size().height + kit.px(10.0);
        let most = if self.alone { room } else { kit.px(340.0) };
        let control = place(1, room.min(most));
        let control = control.move_to(Point::new(0.0, below));
        let mut tall = below + control.size().height;
        let source = if beside {
            let x = room - source.size().width;
            source.move_to(Point::new(x, 0.0))
        } else if self.alone {
            source
        } else {
            let y = tall + kit.px(space::SMALL);
            tall = y + source.size().height;
            source.move_to(Point::new(0.0, y))
        };
        layout::Node::with_children(
            Size::new(room, tall),
            vec![words, control, source],
        )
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
        let operate = |part: usize, operation: &mut dyn Operation| {
            // The words come before the control and take no key.
            let index = part + 1;
            self.children[index].as_widget_mut().operate(
                &mut tree.children[index],
                layout.child(index),
                renderer,
                operation,
            );
        };
        let lent = tree.state.downcast_mut::<Lent>();
        lent.follow(event, self.undo, operate, shell);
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
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        crate::arrange::draw(
            &self.children,
            tree,
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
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

impl<'a, Message: 'a> From<Cells<'a, Message>> for Element<'a, Message> {
    fn from(cells: Cells<'a, Message>) -> Self {
        Self::new(cells)
    }
}

/// What the words of a bar at least get beside its actions.
const SUMMARY: f32 = 224.0;
/// What lies above and below words that share such a bar.
const AIR: f32 = 9.0;

/// The bar for changes that wait to be applied, at the bottom of a page.
///
/// `summary` counts them and `effect` says what applying them does, such as
/// what restarts. Keep it disabled until the first edit. In a narrow page the
/// effect leaves first, and then the bar takes more lines.
pub fn changes<'a, Message: 'a>(
    kit: &Kit,
    summary: impl IntoFragment<'a>,
    effect: impl IntoFragment<'a>,
    on_discard: Message,
    on_apply: Option<Message>,
) -> Changes<'a, Message> {
    Changes {
        kit: *kit,
        actions: vec![
            action(kit, "Discard")
                .id("changes:discard")
                .on_press(on_discard),
            action(kit, "Apply")
                .id("changes:apply")
                .lead()
                .on_press_maybe(on_apply),
        ],
        words: summary.into_fragment(),
        also: Vec::new(),
        effect: effect.into_fragment(),
        ink: Ink::Soft,
        line: Ink::Lead,
        whole: false,
    }
}

/// A bar at the bottom of a page with other actions, of which the last one
/// leads. In a narrow page the words leave first, and then the bar takes more
/// lines.
pub fn decision<'a, Message: 'a>(
    kit: &Kit,
    words: impl IntoFragment<'a>,
    actions: impl IntoIterator<Item = Action<'a, Message>>,
) -> Changes<'a, Message> {
    Changes {
        kit: *kit,
        actions: actions.into_iter().collect(),
        words: Cow::Borrowed(""),
        also: Vec::new(),
        effect: words.into_fragment(),
        ink: Ink::Soft,
        line: Ink::Dim,
        whole: false,
    }
}

/// See [`changes`] and [`decision`].
pub struct Changes<'a, Message> {
    kit: Kit,
    actions: Vec<Action<'a, Message>>,
    words: Cow<'a, str>,
    also: Vec<Element<'a, Message>>,
    effect: Cow<'a, str>,
    ink: Ink,
    line: Ink,
    whole: bool,
}

crate::opaque_debug!(Changes);

impl<'a, Message> Changes<'a, Message> {
    /// Says in a few words what it is about, such as how many are chosen. They
    /// stay when everything else has to give way.
    #[must_use]
    pub fn summary(self, words: impl IntoFragment<'a>) -> Self {
        Self {
            words: words.into_fragment(),
            ..self
        }
    }

    /// Puts something small beside that, such as a word that chooses all, and
    /// after what is there already.
    #[must_use]
    pub fn also(mut self, content: impl Into<Element<'a, Message>>) -> Self {
        self.also.push(content.into());
        self
    }

    /// What the words mean that say what follows from it, such as that
    /// something is missing.
    #[must_use]
    pub fn ink(self, ink: Ink) -> Self {
        Self { ink, ..self }
    }

    /// Shows all of its words, on several lines if they need them. In a narrow
    /// page they lie above the actions. For words that nobody may miss.
    #[must_use]
    pub fn whole(self) -> Self {
        Self {
            whole: true,
            ..self
        }
    }

    /// Marks it in the second color, for something that is not saved yet.
    #[must_use]
    pub fn unsaved(self) -> Self {
        Self {
            line: Ink::Lead,
            ..self
        }
    }

    /// Keep the footer at its usual size when no changes are pending.
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.actions = self
            .actions
            .into_iter()
            .map(|one| one.disabled(disabled))
            .collect();
        self
    }

    /// Shows that the changes are being applied. Neither action can be
    /// pressed until that is over.
    #[must_use]
    pub fn busy(mut self, busy: bool) -> Self {
        self.actions = self
            .actions
            .into_iter()
            .map(|one| {
                if one.is_lead() {
                    one.busy(busy)
                } else if busy {
                    one.on_press_maybe(None)
                } else {
                    one
                }
            })
            .collect();
        self
    }
}

impl<'a, Message: Clone + 'static> From<Changes<'a, Message>>
    for Element<'a, Message>
{
    fn from(changes: Changes<'a, Message>) -> Self {
        let kit = changes.kit;
        let (few, several) = if changes.whole { (2, 5) } else { (1, 1) };
        let summary = label(&kit, changes.words).lines(few).strong();
        let summary: Element<'a, Message> = if changes.also.is_empty() {
            summary.into()
        } else {
            let all = Row::new()
                .push(summary)
                .extend(changes.also)
                .spacing(kit.px(space::GAP))
                .align_y(Alignment::Center);
            if changes.whole {
                all.wrap().into()
            } else {
                all.into()
            }
        };
        let effect = label(&kit, changes.effect)
            .size(Type::Small)
            .lines(several)
            .ink(changes.ink);
        let actions = changes.actions.into_iter();
        let actions = actions.map(|one| one.view(Place::Bar));
        let mut children: Vec<Element<'a, Message>> =
            vec![summary, effect.into()];
        children.extend(actions);
        let line = Arranged {
            kit,
            children,
            rule: match (changes.whole, changes.line) {
                (false, Ink::Lead) => settle_settings,
                (false, _) => settle,
                (true, Ink::Lead) => settle_whole_settings,
                (true, _) => settle_whole,
            },
            cells: Some((2, tone::seam())),
        };
        let edge = match changes.line {
            Ink::Lead => kit.ink(Ink::Lead),
            _ => tone::seam_strong(),
        };
        surface(Paint::fill(tone::raised()), line)
            .width(Length::Fill)
            .at_least(kit.px(height::CHANGES))
            .padding(Padding::ZERO.top(1.0))
            .edge(Side::Top, edge)
            .into()
    }
}

/// Where the summary, what follows from it and the actions of a bar go.
///
/// The words give way first, all but the summary. Actions that still have too
/// little room go below it, on as many lines as they need, and fill them.
fn settle(kit: &Kit, sizes: &[Size], room: f32) -> Vec<Rectangle> {
    settle_bar(kit, sizes, room, None)
}

fn settle_settings(kit: &Kit, sizes: &[Size], room: f32) -> Vec<Rectangle> {
    // A new count or validation message must not move the buttons to another line.
    settle_bar(kit, sizes, room, Some(kit.px(SUMMARY)))
}

/// The same for words that nobody may miss. They go on on another line, and
/// above the actions where too little room is left beside those. What counts
/// them stays on one line as long as it can, with the choices beside it.
fn settle_whole(kit: &Kit, sizes: &[Size], room: f32) -> Vec<Rectangle> {
    let wide = |at: usize| sizes.get(at).map_or(0.0, |one| one.width);
    let least = wide(1).min(kit.px(SUMMARY)).max(wide(0));
    settle_words(kit, sizes, room, least)
}

fn settle_whole_settings(
    kit: &Kit,
    sizes: &[Size],
    room: f32,
) -> Vec<Rectangle> {
    settle_words(kit, sizes, room, kit.px(SUMMARY))
}

/// Puts them beside the actions if they have at least this much room there.
fn settle_words(
    kit: &Kit,
    sizes: &[Size],
    room: f32,
    least: f32,
) -> Vec<Rectangle> {
    let [summary, effect, actions @ ..] = sizes else {
        return Vec::new();
    };
    let (edge, gap) = (kit.px(space::EDGE), kit.px(space::GAP));
    // Every action has a line before it.
    let wide: f32 = actions.iter().map(|one| one.width + 1.0).sum();
    let aside = room - wide - edge - gap;
    let beside = aside >= least;
    let words = if beside { aside } else { room - 2.0 * edge };
    let shown = |size: &Size| {
        if size.width > 0.0 && words > 0.0 {
            Size::new(size.width.min(words), size.height)
        } else {
            Size::ZERO
        }
    };
    let (first, second) = (shown(summary), shown(effect));
    let tall = first.height + second.height;
    let row = match (beside, tall > 0.0) {
        (false, false) => 0.0,
        (true, false) => kit.px(height::CHANGES) - 1.0,
        (false, true) => tall + 2.0 * kit.px(AIR),
        (true, true) => {
            let least = kit.px(height::CHANGES) - 1.0;
            least.max(tall + 2.0 * kit.px(AIR))
        }
    };
    let top = ((row - tall) / 2.0).round();
    let mut places = vec![
        Rectangle::new(Point::new(edge, top), first),
        Rectangle::new(Point::new(edge, top + first.height), second),
    ];
    if beside {
        places.extend(aligned(actions, room - wide, row));
    } else {
        let top = if row > 0.0 { row + 1.0 } else { 0.0 };
        places.extend(lines(kit, actions, room, top));
    }
    places
}

/// Actions on one line, from `x` on, each with a line before it.
fn aligned(actions: &[Size], mut x: f32, height: f32) -> Vec<Rectangle> {
    let places = actions.iter().map(|one| {
        let at = Point::new(x + 1.0, 0.0);
        x += one.width + 1.0;
        Rectangle::new(at, Size::new(one.width, height))
    });
    places.collect()
}

fn settle_bar(
    kit: &Kit,
    sizes: &[Size],
    room: f32,
    summary_space: Option<f32>,
) -> Vec<Rectangle> {
    let [summary, effect, actions @ ..] = sizes else {
        return Vec::new();
    };
    let (edge, gap) = (kit.px(space::EDGE), kit.px(space::GAP));
    // Every action has a line before it.
    let wide: f32 = actions.iter().map(|one| one.width + 1.0).sum();
    let summed_up = summary.width > 0.0;
    let least = if summed_up {
        edge + summary_space.unwrap_or(summary.width) + gap
    } else {
        0.0
    };
    let beside = least + wide <= room;
    let words = match (beside, summed_up) {
        (true, _) => room - wide - edge - gap,
        (false, true) => room - 2.0 * edge,
        (false, false) => 0.0,
    };
    let shown = |size: &Size, least: f32| {
        if size.width > 0.0 && words >= size.width.min(least) {
            Size::new(size.width.min(words), size.height)
        } else {
            Size::ZERO
        }
    };
    // A few letters of the effect would say nothing.
    let (first, second) = (shown(summary, 0.0), shown(effect, kit.px(60.0)));
    let row = kit.px(height::CHANGES) - 1.0;
    let top = ((row - first.height - second.height) / 2.0).round();
    let mut places = vec![
        Rectangle::new(Point::new(edge, top), first),
        Rectangle::new(Point::new(edge, top + first.height), second),
    ];
    if beside {
        places.extend(aligned(actions, room - wide, row));
        return places;
    }
    let top = if summed_up { row + 1.0 } else { 0.0 };
    places.extend(lines(kit, actions, room, top));
    places
}

/// Puts a page above something raised, such as the bar for unapplied changes,
/// which casts its shadow on the page.
///
/// Call it without a bar as well. The page then keeps the keyboard and its
/// place when the bar comes and goes, which happens at the first letter.
pub fn above<'a, Message: 'a>(
    page: impl Into<Element<'a, Message>>,
    raised: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let bar = raised.unwrap_or_else(|| Space::new().into());
    crate::raise::Raised::new(page.into(), bar).into()
}

/// Some code or a command, and an action that copies it unless there is
/// another one for that elsewhere.
pub fn code<'a, Message: Clone + 'static>(
    kit: &Kit,
    title: impl IntoFragment<'a>,
    lines: impl IntoFragment<'a>,
    on_copy: impl Into<Option<Message>>,
) -> Element<'a, Message> {
    let copy = on_copy.into().map(|on_copy| {
        let word = label(kit, "Copy").size(Type::Small);
        let sign = icon(kit, Icon::Copy);
        let words = Row::new()
            .push(sign)
            .push(word)
            .spacing(kit.px(6.0))
            .align_y(Alignment::Center);
        let copied = *kit;
        press(kit, words, move |status| {
            let ink = if status.hovered { Ink::Text } else { Ink::Live };
            Paint::none().text(copied.ink(ink))
        })
        .named("Copy")
        .padding(kit.pad(2.0, 2.0))
        .on_press(on_copy)
    });
    let title = label(kit, title).size(Type::Small).strong();
    let head: Element<'a, Message> = match copy {
        Some(copy) => ends(title, copy).into(),
        None => title.into(),
    };
    let (size, line) = kit.type_size(Type::Fine);
    let text = iced::widget::text(lines.into_fragment())
        .font(iced::Font::MONOSPACE)
        .size(size)
        .line_height(iced::advanced::text::LineHeight::Absolute(
            (line + kit.px(3.0)).into(),
        ))
        .wrapping(iced::advanced::text::Wrapping::WordOrGlyph)
        .color(kit.ink(Ink::Soft));
    let block = surface(Paint::well().edges(Edges::all(tone::seam())), text)
        .padding(kit.pad(10.0, 12.0))
        .width(Length::Fill);
    Column::new()
        .push(head)
        .push(block)
        .spacing(kit.px(6.0))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arrange::Rule;

    #[test]
    fn the_parts_of_a_setting_fill_the_row_and_stack_when_it_is_narrow() {
        for room in [580.0, 640.0, 700.0, 1400.0] {
            let [words, control, source] = columns(room, false).unwrap();
            assert_eq!(words + control + source + 36.0, room);
            assert!(words >= 186.0 && control >= 236.0, "{room}");
        }
        assert!(columns(579.0, false).is_none());
        assert!(columns(0.0, false).is_none());
    }

    #[test]
    fn a_setting_without_a_source_gives_its_room_to_the_control() {
        for room in [440.0, 591.0, 1400.0] {
            let [words, control, source] = columns(room, true).unwrap();
            assert_eq!((words + control + 18.0, source), (room, 0.0));
            assert!(words >= 186.0 && control >= 236.0, "{room}");
        }
        // That is where the fields of a form begin.
        assert_eq!(columns(591.0, true).unwrap()[0].round(), 228.0);
        assert!(columns(439.0, true).is_none());
    }

    #[test]
    fn the_words_of_a_bar_give_way_before_its_actions() {
        for scale in [1.0, 1.5] {
            let kit = Kit::new(scale);
            let size = |width: f32| Size::new(width * scale, 20.0 * scale);
            // The widths of what is shown at this room, and on which line
            // each action lies.
            let at = |words: [f32; 2], room: f32| {
                let actions = [134.0, 76.0, 160.0];
                let sizes = words.into_iter().chain(actions).map(size);
                let sizes: Vec<_> = sizes.collect();
                let places = settle(&kit, &sizes, room * scale);
                let mut lines: Vec<f32> = Vec::new();
                let mut end = 0.0;
                let mut line = Vec::new();
                for one in &places[2..] {
                    if lines.last() != Some(&one.y) {
                        assert!(lines.last().is_none_or(|last| *last < one.y));
                        lines.push(one.y);
                    } else {
                        assert_eq!(one.x, end + 1.0, "they touch");
                    }
                    end = one.x + one.width;
                    assert!(end <= room * scale + 0.01);
                    line.push(lines.len());
                }
                assert!((end - room * scale).abs() < 0.01, "at the end");
                let widths = places.iter().map(|one| one.width / scale);
                (widths.collect::<Vec<_>>(), line)
            };
            let whole = [134.0, 76.0, 160.0];
            let is = |found: &[f32], wanted: &[f32]| {
                let mut pairs = found.iter().zip(wanted);
                pairs.all(|(one, two)| (one - two).abs() < 0.01)
            };
            // Words are whole, get shorter, and leave.
            let (widths, line) = at([0.0, 200.0], 900.0);
            assert!(is(&widths, &[0.0, 200.0, 134.0, 76.0, 160.0]));
            assert_eq!(line, [1, 1, 1]);
            let (widths, line) = at([0.0, 200.0], 520.0);
            assert!((60.0..200.0).contains(&widths[1]), "{widths:?}");
            assert!(is(&widths[2..], &whole));
            assert_eq!(line, [1, 1, 1]);
            for words in [0.0, 200.0] {
                let (widths, line) = at([0.0, words], 428.0);
                assert!(is(&widths, &[0.0, 0.0, 134.0, 76.0, 160.0]));
                assert_eq!(line, [1, 1, 1]);
            }
            // Two lines, of which the leading action has the last.
            let (widths, line) = at([0.0, 200.0], 300.0);
            assert_eq!(line, [1, 1, 2]);
            assert!(widths[2] >= 134.0 && widths[3] >= 76.0, "{widths:?}");
            assert!(is(&widths[4..], &[300.0]));
            // Only what is wider than the bar gets shorter.
            let (widths, line) = at([0.0, 0.0], 140.0);
            assert_eq!(line, [1, 2, 3]);
            assert!(is(&widths[2..], &[140.0; 3]));
            // A summary stays, and what follows from it has room below it.
            let (widths, line) = at([70.0, 200.0], 428.0);
            assert!(is(&widths, &[70.0, 200.0]));
            assert_eq!(line, [1, 1, 1]);
        }
    }

    #[test]
    fn words_that_nobody_may_miss_go_above_the_actions() {
        for scale in [1.0, 1.5] {
            let kit = Kit::new(scale);
            let size = |width: f32| Size::new(width * scale, 20.0 * scale);
            let at = |rule: Rule, words: [f32; 2], room: f32| {
                let all = words.into_iter().chain([76.0, 134.0]).map(size);
                let all: Vec<_> = all.collect();
                let places = rule(&kit, &all, room * scale);
                <[Rectangle; 4]>::try_from(places).expect("four places")
            };
            let end = |one: &Rectangle| one.y + one.height;
            // Beside them as long as they can be read there.
            for room in [900.0, 466.0] {
                let [_, words, first, last] =
                    at(settle_whole, [0.0, 600.0], room);
                assert!(words.width >= 224.0 * scale && words.x < first.x);
                assert!(words.x + words.width <= first.x, "{room}");
                assert_eq!((first.y, last.y), (0.0, 0.0));
                assert!(end(&words) < end(&first));
            }
            // Or else above them, with the whole width.
            let [_, words, first, last] = at(settle_whole, [0.0, 600.0], 464.0);
            assert_eq!(words.width, kit.px(428.0));
            assert!(words.y > 0.0 && end(&words) < first.y);
            assert_eq!(first.y, last.y);
            assert!((last.x + last.width - 464.0 * scale).abs() < 0.01);
            // A few words need less room, unless they change while somebody
            // types: the actions must not move then.
            let few = [50.0, 80.0];
            let [count, words, first, _] = at(settle_whole, few, 330.0);
            assert_eq!((first.y, count.width), (0.0, 50.0 * scale));
            assert_eq!(end(&count), words.y);
            // The choices beside them are not squeezed either.
            for (room, is_beside) in [(672.0, true), (671.0, false)] {
                let [count, _, first, _] =
                    at(settle_whole, [430.0, 200.0], room);
                assert_eq!(count.width, 430.0 * scale);
                assert_eq!(first.y == 0.0, is_beside, "{room}");
            }
            let [count, words, first, _] =
                at(settle_whole_settings, few, 330.0);
            assert_eq!(end(&count), words.y);
            assert!(first.y > end(&words));
            // Without words, nothing lies above them.
            let [count, words, first, _] = at(settle_whole, [0.0, 0.0], 180.0);
            assert_eq!((count.width, words.width, first.y), (0.0, 0.0, 0.0));
        }
    }
}
