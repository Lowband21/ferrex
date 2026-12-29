//! What needs attention, and what to show while there is nothing, not yet, or
//! no longer anything to show. All of them offer a next step.

use crate::action::{Action, Setting};
use crate::arrange::ends;
use crate::bar::ending;
use crate::label::{icon, label, prose};
use crate::paint::{Mark, Paint, Side};
use crate::pinned::PinnedPanel;
use crate::press::{Run, press};
use crate::scroll::scroll;
use crate::surface::surface;
use crate::tokens::{Ink, Kit, Type, height, space, tone};
use iced::advanced::text::IntoFragment;
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, mouse, renderer,
};
use iced::widget::{Column, Id, Row};
use iced::{
    Alignment, Element, Event, Length, Padding, Rectangle, Renderer, Size,
    Theme,
};
use lucide_icons::Icon;
use std::borrow::Cow;

/// Something that needs the user: what happened, what it means, and what to
/// do about it. The detail may be empty when the title says it all.
///
/// As an element it is a row, where such a title may be a whole sentence.
/// [`Attention::tile`] turns it into a tile.
pub fn attention<'a, Message: 'a>(
    kit: &Kit,
    title: impl IntoFragment<'a>,
    detail: impl IntoFragment<'a>,
) -> Attention<'a, Message> {
    Attention {
        kit: *kit,
        title: title.into_fragment(),
        detail: detail.into_fragment(),
        actions: Vec::new(),
        icon: Icon::TriangleAlert,
    }
}

/// See [`attention`].
pub struct Attention<'a, Message> {
    kit: Kit,
    title: Cow<'a, str>,
    detail: Cow<'a, str>,
    actions: Vec<Action<'a, Message>>,
    icon: Icon,
}

crate::opaque_debug!(Attention);

impl<'a, Message> Attention<'a, Message> {
    /// Adds a next step. The most useful one comes first.
    #[must_use]
    pub fn action(
        mut self,
        action: impl Into<Option<Action<'a, Message>>>,
    ) -> Self {
        self.actions.extend(action.into());
        self
    }

    /// Shows another sign.
    #[must_use]
    pub fn icon(self, icon: Icon) -> Self {
        Self { icon, ..self }
    }
}

impl<'a, Message: Clone + 'static> Attention<'a, Message> {
    /// The same as a tile. The panel around it brings the warm tone, see
    /// [`tone::warm`].
    pub fn tile(self) -> Element<'a, Message> {
        let kit = self.kit;
        let detail = (!self.detail.is_empty())
            .then(|| prose(&kit, self.detail, Type::Body, Ink::Soft));
        let words = Column::new()
            .push(
                iced::widget::text(self.title)
                    .size(kit.type_size(Type::Heading).0)
                    .line_height(iced::advanced::text::LineHeight::Absolute(
                        kit.type_size(Type::Heading).1.into(),
                    ))
                    .font(Kit::font(iced::font::Weight::Semibold))
                    .shaping(iced::advanced::text::Shaping::Advanced)
                    .color(kit.ink(Ink::Text)),
            )
            .push(detail)
            .spacing(kit.px(5.0));
        let actions =
            (!self.actions.is_empty()).then(|| steps(&kit, self.actions));
        surface(
            Paint::none(),
            Column::new()
                .push(words)
                .push(actions)
                .spacing(kit.px(space::GAP)),
        )
        .padding(kit.pad(16.0, space::EDGE))
        .width(Length::Fill)
        .into()
    }
}

/// The next steps below the words, as buttons of their own.
fn steps<'a, Message: Clone + 'static>(
    kit: &Kit,
    actions: Vec<Action<'a, Message>>,
) -> Element<'a, Message> {
    let actions = actions.into_iter().map(Element::from);
    Row::with_children(actions)
        .spacing(kit.px(space::SMALL))
        .wrap()
        .into()
}

impl<'a, Message: Clone + 'static> From<Attention<'a, Message>>
    for Element<'a, Message>
{
    fn from(attention: Attention<'a, Message>) -> Self {
        let kit = attention.kit;
        let words: Element<'a, Message> = if attention.detail.is_empty() {
            prose(&kit, attention.title, Type::Body, Ink::Text)
                .width(Length::Fill)
                .into()
        } else {
            Column::new()
                .push(label(&kit, attention.title).strong().fill())
                .push(prose(&kit, attention.detail, Type::Small, Ink::Soft))
                .width(Length::Fill)
                .into()
        };
        let lead = Row::new()
            .push(icon(&kit, attention.icon).ink(Ink::Attention))
            .push(words)
            .spacing(kit.px(14.0))
            .align_y(Alignment::Center);
        let lead = surface(Paint::none(), lead)
            .padding(Padding {
                top: kit.px(7.0),
                right: kit.px(space::GAP),
                bottom: kit.px(7.0),
                left: kit.px(22.0),
            })
            .width(Length::Fill)
            .at_least(kit.px(height::CHANGES) - 1.0)
            .align_y(Alignment::Center);
        // With little room the actions move below the words, where they start.
        let below = attention.actions.first().map(|first| {
            let start = kit.px(22.0) + kit.px(17.0) + kit.px(14.0);
            surface(Paint::none(), steps(&kit, attention.actions.clone()))
                .padding(Padding {
                    top: kit.px(space::TINY),
                    right: kit.px(space::GAP),
                    bottom: kit.px(space::GAP),
                    left: start - kit.px(first.inset()),
                })
        });
        let trail = ending(attention.actions, Setting::WarmBar);
        let line = ends(lead, trail).keep(kit.px(240.0));
        let line = match below {
            Some(below) => line.folds(kit.px(520.0), below),
            None => line,
        };
        let mark = Mark::new(Side::Left, kit.px(3.0), kit.ink(Ink::Attention));
        surface(Paint::fill(tone::warm()).mark(Some(mark)), line)
            .measured(&kit)
            .width(Length::Fill)
            .padding(Padding::ZERO.top(1.0))
            .edge(Side::Top, tone::warm_seam())
            .into()
    }
}

/// Says above a page that something worked. It needs no answer, but it can
/// lead to what came of it.
pub fn done<'a, Message: 'a>(
    kit: &Kit,
    words: impl IntoFragment<'a>,
) -> Done<'a, Message> {
    Done {
        kit: *kit,
        words: words.into_fragment(),
        action: None,
    }
}

/// See [`done`].
pub struct Done<'a, Message> {
    kit: Kit,
    words: Cow<'a, str>,
    action: Option<Action<'a, Message>>,
}

crate::opaque_debug!(Done);

impl<'a, Message> Done<'a, Message> {
    /// Leads to what came of it.
    #[must_use]
    pub fn action(
        self,
        action: impl Into<Option<Action<'a, Message>>>,
    ) -> Self {
        Self {
            action: action.into(),
            ..self
        }
    }
}

impl<'a, Message: Clone + 'static> From<Done<'a, Message>>
    for Element<'a, Message>
{
    fn from(done: Done<'a, Message>) -> Self {
        let kit = done.kit;
        let words = Row::new()
            .push(icon(&kit, Icon::Check).ink(Ink::Good))
            .push(label(&kit, done.words).ink(Ink::Soft).fill())
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center);
        let words = surface(Paint::none(), words)
            .padding(kit.pad(0.0, space::EDGE))
            .width(Length::Fill)
            .at_least(kit.px(height::CONTROL) - 1.0)
            .align_y(Alignment::Center);
        let action = done.action.into_iter().collect();
        let line = ends(words, ending(action, Setting::Bar));
        surface(Paint::fill(tone::raised()), line.keep(kit.px(120.0)))
            .width(Length::Fill)
            .padding(Padding::ZERO.bottom(1.0))
            .edge(Side::Bottom, tone::seam())
            .into()
    }
}

/// What a [`toast`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    /// Something happened.
    Plain,
    /// Something worked.
    Good,
    /// Something needs attention.
    Attention,
    /// Something did not work.
    Failure,
}

/// Float messages inside one window without changing the size or position
/// of the page. Keep this layer mounted, including when it is empty.
pub fn with_toasts<'a, Message: 'a>(
    kit: &Kit,
    page: impl Into<Element<'a, Message>>,
    items: Column<'a, Message>,
) -> Element<'a, Message> {
    use iced::widget::{Stack, container};
    let above = kit.px(height::HEADER + space::WIDE);
    let items = items.align_x(Alignment::End).spacing(kit.px(space::SMALL));
    let corner = container(items)
        .align_right(Length::Fill)
        .padding(Padding::new(kit.px(space::WIDE)).top(above));
    Stack::new()
        .push(page)
        .push(corner)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// Something that happened elsewhere, shown for a moment above the page.
pub fn toast<'a, Message: 'a>(
    kit: &Kit,
    news: News,
    words: impl IntoFragment<'a>,
) -> Toast<'a, Message> {
    Toast {
        kit: *kit,
        news,
        words: words.into_fragment(),
        id: None,
        close_id: None,
        on_press: None,
        on_close: None,
    }
}

/// See [`toast`].
pub struct Toast<'a, Message> {
    kit: Kit,
    news: News,
    words: Cow<'a, str>,
    id: Option<Id>,
    close_id: Option<Id>,
    on_press: Option<Message>,
    on_close: Option<Message>,
}

crate::opaque_debug!(Toast);

impl<Message> Toast<'_, Message> {
    /// A stable keyboard and controller target for an actionable toast.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            id: Some(id.into()),
            ..self
        }
    }

    /// Leads to what it is about when it is pressed.
    #[must_use]
    pub fn on_press_maybe(self, message: Option<Message>) -> Self {
        Self {
            on_press: message,
            ..self
        }
    }

    /// Identify the close button separately from the toast's action.
    #[must_use]
    pub fn close_id(self, id: impl Into<Id>) -> Self {
        Self {
            close_id: Some(id.into()),
            ..self
        }
    }

    /// Lets it be closed before its time is over.
    #[must_use]
    pub fn on_close(self, message: Message) -> Self {
        Self {
            on_close: Some(message),
            ..self
        }
    }
}

impl<'a, Message: Clone + 'static> From<Toast<'a, Message>>
    for Element<'a, Message>
{
    fn from(toast: Toast<'a, Message>) -> Self {
        let kit = toast.kit;
        let (sign, ink) = match toast.news {
            News::Plain => (Icon::Info, Ink::Live),
            News::Good => (Icon::Check, Ink::Good),
            News::Attention => (Icon::TriangleAlert, Ink::Attention),
            News::Failure => (Icon::CircleX, Ink::Danger),
        };
        let name = toast.words.clone().into_owned();
        let words = Row::new()
            .push(
                // In the middle of the first line.
                surface(Paint::none(), icon(&kit, sign).ink(ink))
                    .padding(Padding::ZERO.top(kit.px(1.5))),
            )
            .push(
                prose(&kit, toast.words, Type::Small, Ink::Text)
                    .width(Length::Fill),
            )
            .spacing(kit.px(space::GAP));
        let around = kit.pad(10.0, 14.0);
        let words: Element<'a, Message> = match toast.on_press {
            Some(message) => {
                let link = press(&kit, words, |status| Paint {
                    fill: status.hovered.then_some(tone::hover()),
                    ..Paint::default()
                })
                .named(name)
                .padding(around)
                .width(Length::Fill)
                .on_press(message);
                match toast.id {
                    Some(id) => link.id(id).into(),
                    None => link.into(),
                }
            }
            None => surface(Paint::none(), words)
                .padding(around)
                .width(Length::Fill)
                .into(),
        };
        let close = toast.on_close.map(|message| {
            let sign = icon(&kit, Icon::X).size(14.0);
            let close = press(&kit, sign, move |status| {
                let ink = if status.hovered { Ink::Text } else { Ink::Dim };
                Paint::none().text(kit.ink(ink))
            })
            .named("Close")
            .padding(kit.pad(12.0, 12.0))
            .on_press(message);
            match toast.close_id {
                Some(id) => close.id(id),
                None => close,
            }
        });
        let line = Row::new().push(words).push(close);
        let mark = Mark::new(Side::Left, kit.px(3.0), kit.ink(ink));
        let paint = Paint::fill(tone::raised()).mark(Some(mark));
        surface(paint, line)
            .width(kit.px(360.0))
            .outline(tone::seam_strong())
            .padding(1.0)
            .floats(kit.px(12.0))
            .into()
    }
}

/// What a page shows instead of its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Empty,
    Loading,
    Failed,
}

/// Nothing is here. Say why, and what puts something here. The detail may be
/// empty when the next step says it all.
pub fn empty<'a, Message: 'a>(
    kit: &Kit,
    icon: Icon,
    title: impl IntoFragment<'a>,
    detail: impl IntoFragment<'a>,
) -> State<'a, Message> {
    State {
        kit: *kit,
        kind: Kind::Empty,
        icon,
        title: title.into_fragment(),
        detail: detail.into_fragment(),
        actions: Vec::new(),
    }
}

/// Something is on its way. Say what, and offer a way out if it can take long.
pub fn loading<'a, Message: 'a>(
    kit: &Kit,
    title: impl IntoFragment<'a>,
    detail: impl IntoFragment<'a>,
) -> State<'a, Message> {
    State {
        kind: Kind::Loading,
        ..empty(kit, Icon::Hourglass, title, detail)
    }
}

/// It could not be shown. Say what happened and what to do next.
pub fn failed<'a, Message: 'a>(
    kit: &Kit,
    title: impl IntoFragment<'a>,
    detail: impl IntoFragment<'a>,
) -> State<'a, Message> {
    State {
        kind: Kind::Failed,
        ..empty(kit, Icon::TriangleAlert, title, detail)
    }
}

/// See [`empty`], [`loading`] and [`failed`].
pub struct State<'a, Message> {
    kit: Kit,
    kind: Kind,
    icon: Icon,
    title: Cow<'a, str>,
    detail: Cow<'a, str>,
    actions: Vec<Action<'a, Message>>,
}

crate::opaque_debug!(State);

impl<'a, Message> State<'a, Message> {
    /// Adds a next step.
    #[must_use]
    pub fn action(
        mut self,
        action: impl Into<Option<Action<'a, Message>>>,
    ) -> Self {
        self.actions.extend(action.into());
        self
    }
}

impl<'a, Message: Clone + 'static> From<State<'a, Message>>
    for Element<'a, Message>
{
    fn from(state: State<'a, Message>) -> Self {
        let kit = state.kit;
        let sign: Element<'a, Message> = match state.kind {
            Kind::Loading => working(&kit),
            Kind::Failed => {
                icon(&kit, state.icon).size(26.0).ink(Ink::Attention).into()
            }
            Kind::Empty => {
                icon(&kit, state.icon).size(26.0).ink(Ink::Dim).into()
            }
        };
        let title = label(&kit, state.title).size(Type::Heading).strong();
        let detail = (!state.detail.is_empty())
            .then(|| prose(&kit, state.detail, Type::Body, Ink::Soft).center());
        let words = Column::new()
            .push(sign)
            .push(title)
            .push(detail)
            .spacing(kit.px(space::SMALL))
            .width(Length::Fill)
            .align_x(Alignment::Center);
        // In a low window the words scroll and the next step stays in view.
        let words = scroll(&kit, words).height(Length::Shrink);
        let content: Element<'a, Message> = if state.actions.is_empty() {
            words.into()
        } else {
            let actions = surface(Paint::none(), steps(&kit, state.actions))
                .width(Length::Fill)
                .align_x(Alignment::Center);
            PinnedPanel::new(words, actions)
                .spacing(kit.px(space::EDGE))
                .into()
        };
        let content = iced::widget::container(content).max_width(kit.px(420.0));
        surface(Paint::none(), content)
            .padding(kit.px(space::WIDE))
            .fill()
            .center()
            .into()
    }
}

/// Three blocks that light up one after the other: something is going on. Put
/// words beside them that say what.
pub fn working<'a, Message: 'a>(kit: &Kit) -> Element<'a, Message> {
    Element::new(Working { kit: *kit })
}

/// See [`working`].
struct Working {
    kit: Kit,
}

impl<Message> Widget<Message, Theme, Renderer> for Working {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Run>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Run::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let (width, height) = (self.kit.px(42.0), self.kit.px(26.0));
        layout::atomic(&limits.loose(), width, height)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let run = tree.state.downcast_mut::<Run>();
        run.tick(event, !self.kit.is_still(), shell);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let run = tree.state.downcast_ref::<Run>();
        let side = self.kit.px(10.0);
        let step = (bounds.width - side) / 2.0;
        for index in 0..3_u8 {
            let at = f32::from(index);
            // Each block follows a third of a round behind the one before.
            let phase = (run.share(1.2) - at / 3.0).rem_euclid(1.0);
            let light = if self.kit.is_still() {
                0.5
            } else {
                (1.0 - phase * 1.6).max(0.0)
            };
            let color =
                crate::color::mix(tone::seam_strong(), self.kit.mark(), light);
            let block = Rectangle {
                x: (bounds.x + at * step).round(),
                y: (bounds.y + (bounds.height - side) / 2.0).round(),
                width: side,
                height: side,
            };
            crate::paint::quad(renderer, block, color);
        }
    }
}
