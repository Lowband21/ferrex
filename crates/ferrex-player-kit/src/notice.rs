//! What needs attention, and what to show while there is nothing, not yet, or
//! no longer anything to show. All of them offer a next step.

use crate::action::{Action, Setting};
use crate::arrange::ends;
use crate::bar::ending;
use crate::label::{icon, label, prose};
use crate::paint::{Mark, Paint, Side};
use crate::press::Run;
use crate::surface::surface;
use crate::tokens::{Ink, Kit, Type, height, space, tone};
use iced::advanced::text::IntoFragment;
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, mouse, renderer,
};
use iced::widget::{Column, Row};
use iced::{
    Alignment, Element, Event, Length, Padding, Rectangle, Renderer, Size,
    Theme,
};
use lucide_icons::Icon;
use std::borrow::Cow;

/// Something that needs the user: what happened, what it means, and what to
/// do about it.
///
/// As an element it is a row. [`Attention::tile`] turns it into a tile.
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
    /// [`tone::WARM`].
    pub fn tile(self) -> Element<'a, Message> {
        let kit = self.kit;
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
            .push(prose(&kit, self.detail, Type::Body, Ink::Soft))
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
        let words = Column::new()
            .push(label(&kit, attention.title).strong().fill())
            .push(prose(&kit, attention.detail, Type::Small, Ink::Soft))
            .width(Length::Fill);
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
        let below = (!attention.actions.is_empty()).then(|| {
            surface(Paint::none(), steps(&kit, attention.actions.clone()))
                .padding(Padding {
                    top: kit.px(space::TINY),
                    right: kit.px(space::GAP),
                    bottom: kit.px(space::GAP),
                    left: kit.px(22.0) + kit.px(17.0) + kit.px(14.0),
                })
        });
        let trail = ending(attention.actions, Setting::WarmBar);
        let line = ends(lead, trail).keep(kit.px(240.0));
        let line = match below {
            Some(below) => line.folds(kit.px(520.0), below),
            None => line,
        };
        let mark = Mark::new(Side::Left, kit.px(3.0), kit.ink(Ink::Attention));
        surface(Paint::fill(tone::WARM).mark(Some(mark)), line)
            .measured(&kit)
            .width(Length::Fill)
            .padding(Padding::ZERO.top(1.0))
            .edge(Side::Top, tone::WARM_SEAM)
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

/// Nothing is here. Say why, and what puts something here.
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
            Kind::Loading => Element::new(Working { kit }),
            Kind::Failed => {
                icon(&kit, state.icon).size(26.0).ink(Ink::Attention).into()
            }
            Kind::Empty => {
                icon(&kit, state.icon).size(26.0).ink(Ink::Dim).into()
            }
        };
        let title = label(&kit, state.title).size(Type::Heading).strong();
        let detail = prose(&kit, state.detail, Type::Body, Ink::Soft).center();
        let actions = (!state.actions.is_empty()).then(|| {
            let actions = state.actions.into_iter().map(Element::from);
            surface(
                Paint::none(),
                Row::with_children(actions).spacing(kit.px(space::SMALL)),
            )
            .padding(Padding::ZERO.top(kit.px(space::SMALL)))
        });
        let words = Column::new()
            .push(sign)
            .push(title)
            .push(detail)
            .push(actions)
            .spacing(kit.px(space::SMALL))
            .align_x(Alignment::Center)
            .max_width(kit.px(420.0));
        surface(Paint::none(), words)
            .padding(kit.px(space::WIDE))
            .fill()
            .center()
            .into()
    }
}

/// Three blocks that light up one after the other.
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
                crate::color::mix(tone::SEAM_STRONG, self.kit.mark(), light);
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
