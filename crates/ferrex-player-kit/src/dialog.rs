//! A square dialog over everything else.

use crate::action::{Action, footer};
use crate::bar::bar;
use crate::focus::{
    Walk, arrows, complete, holder, next, on, previous, reveal,
};
use crate::label::{icon, prose};
use crate::modal_scope::optional_modal_scope;
use crate::notice::working;
use crate::paint::{self, Edges, Paint, Side};
use crate::scroll::scroll;
use crate::surface::surface;
use crate::tokens::{Ink, Kit, Type, space, tone};
use iced::advanced::text::IntoFragment;
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, input_method, layout,
    mouse, overlay, renderer,
};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{Column, Row, Space};
use iced::{
    Alignment, Color, Element, Event, Length, Padding, Point, Rectangle,
    Renderer, Size, Theme, Vector, touch, window,
};
use lucide_icons::Icon;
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
        on_cancel: Some(on_cancel),
        veil: true,
        ..alone(kit, title)
    }
}

/// A dialog that stands on its own, such as the one for signing in. There is
/// no page behind it, and Escape does nothing.
pub fn alone<'a, Message: 'a>(
    kit: &Kit,
    title: impl IntoFragment<'a>,
) -> Dialog<'a, Message> {
    Dialog {
        kit: *kit,
        title: title.into_fragment(),
        note: None,
        corner: None,
        aside: None,
        above: None,
        body: Vec::new(),
        problem: None,
        validates: false,
        actions: Vec::new(),
        on_cancel: None,
        beside: false,
        veil: false,
        centered: false,
        first: None,
        scrolls: None,
        flush: false,
        width: 460.0,
        least: 0.0,
    }
}

/// See [`dialog`] and [`alone`].
pub struct Dialog<'a, Message> {
    kit: Kit,
    title: Cow<'a, str>,
    note: Option<Cow<'a, str>>,
    corner: Option<Action<'a, Message>>,
    aside: Option<Element<'a, Message>>,
    above: Option<Element<'a, Message>>,
    body: Vec<Part<'a, Message>>,
    problem: Option<Cow<'a, str>>,
    validates: bool,
    actions: Vec<Action<'a, Message>>,
    on_cancel: Option<Message>,
    beside: bool,
    veil: bool,
    centered: bool,
    first: Option<Id>,
    scrolls: Option<Id>,
    flush: bool,
    width: f32,
    least: f32,
}

crate::opaque_debug!(Dialog);

/// What a dialog says or asks between its title and its actions.
struct Part<'a, Message> {
    content: Element<'a, Message>,
    /// Whether it reaches the edges of the dialog.
    reaches: bool,
}

impl<'a, Message: 'a> Dialog<'a, Message> {
    /// Adds a paragraph.
    #[must_use]
    pub fn say(self, words: impl IntoFragment<'a>) -> Self {
        let words = prose(&self.kit, words, Type::Body, Ink::Soft);
        self.push(words)
    }

    /// Says what is going on right now, beside a sign that moves.
    #[must_use]
    pub fn waits(self, words: impl IntoFragment<'a>) -> Self {
        let sign = working(&self.kit);
        self.tell(sign, words, Ink::Soft)
    }

    /// A warning in the scrollable body. Even a long explanation leaves
    /// the actions reachable.
    #[must_use]
    pub fn warning(self, words: impl IntoFragment<'a>) -> Self {
        let sign = icon(&self.kit, Icon::TriangleAlert).ink(Ink::Attention);
        self.tell(sign.into(), words, Ink::Text)
    }

    /// Centers a short notice on the window, including its actions.
    #[must_use]
    pub fn centered(self) -> Self {
        Self {
            centered: true,
            ..self
        }
    }

    /// Says that something worked, beside a check.
    #[must_use]
    pub fn done(self, words: impl IntoFragment<'a>) -> Self {
        let sign = icon(&self.kit, Icon::Check).ink(Ink::Good);
        self.tell(sign.into(), words, Ink::Text)
    }

    fn tell(
        self,
        sign: Element<'a, Message>,
        words: impl IntoFragment<'a>,
        ink: Ink,
    ) -> Self {
        let kit = self.kit;
        let words = prose(&kit, words, Type::Body, ink).width(Length::Fill);
        let line = Row::new()
            .push(sign)
            .push(words)
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center);
        self.push(line)
    }

    /// Adds anything else, such as an input.
    #[must_use]
    pub fn push(mut self, part: impl Into<Element<'a, Message>>) -> Self {
        self.body.push(Part {
            content: part.into(),
            reaches: false,
        });
        self
    }

    /// Adds rows that reach the edges of the dialog, such as a list to choose
    /// from. A line parts them from what stands above and below.
    #[must_use]
    pub fn rows(mut self, rows: impl Into<Element<'a, Message>>) -> Self {
        self.body.push(Part {
            content: rows.into(),
            reaches: true,
        });
        self
    }

    /// Adds an action. They share the width of the dialog, and the last one
    /// should be the one that goes ahead.
    #[must_use]
    pub fn action(mut self, action: Action<'a, Message>) -> Self {
        self.actions.push(action);
        self
    }

    /// Adds a remark after the title.
    #[must_use]
    pub fn note(self, note: impl IntoFragment<'a>) -> Self {
        Self {
            note: Some(note.into_fragment()),
            ..self
        }
    }

    /// Puts an action beside the title that leads somewhere else.
    #[must_use]
    pub fn corner(
        self,
        action: impl Into<Option<Action<'a, Message>>>,
    ) -> Self {
        Self {
            corner: action.into(),
            ..self
        }
    }

    /// Puts a picture or a list at the left, [`ASIDE`] units wide and as tall
    /// as the dialog. A window that is too narrow leaves it out, so nothing
    /// may depend on it.
    #[must_use]
    pub fn aside(self, aside: impl Into<Element<'a, Message>>) -> Self {
        Self {
            aside: Some(aside.into()),
            ..self
        }
    }

    /// Puts a part right below the title that stays in view while the rest
    /// scrolls, such as tabs or a search. It reaches the edges.
    #[must_use]
    pub fn above(self, above: impl Into<Element<'a, Message>>) -> Self {
        Self {
            above: Some(above.into()),
            ..self
        }
    }

    /// Says right above the actions why the last one did not work.
    #[must_use]
    pub fn problem(self, words: Option<impl IntoFragment<'a>>) -> Self {
        Self {
            problem: words.map(IntoFragment::into_fragment),
            validates: true,
            ..self
        }
    }

    /// Puts the keyboard on the control with this ID when the dialog opens.
    /// For anything that cannot be undone, take the harmless one.
    ///
    /// The next question in the same place has to name its controls anew. One
    /// that it shares with the question before keeps the keyboard.
    #[must_use]
    pub fn starts_on(self, id: impl Into<Id>) -> Self {
        Self {
            first: Some(id.into()),
            ..self
        }
    }

    /// Lets a press beside the dialog cancel it, as Escape does. Only for a
    /// question that loses nothing when it is gone.
    #[must_use]
    pub fn cancels_beside(self) -> Self {
        Self {
            beside: true,
            ..self
        }
    }

    /// Names the part that scrolls.
    #[must_use]
    pub fn scrolls(self, id: impl Into<Id>) -> Self {
        Self {
            scrolls: Some(id.into()),
            ..self
        }
    }

    /// Lets the parts reach its edges and touch each other, for rows that
    /// bring their own margins.
    #[must_use]
    pub fn flush(self) -> Self {
        Self {
            flush: true,
            ..self
        }
    }

    /// Its width in units, without what stands aside. The default is 460.
    #[must_use]
    pub fn width(self, units: f32) -> Self {
        Self {
            width: units,
            ..self
        }
    }

    /// The least height in units. Steps that follow each other then keep
    /// their actions in one place.
    #[must_use]
    pub fn at_least(self, units: f32) -> Self {
        Self {
            least: units,
            ..self
        }
    }
}

/// The width in units of what stands beside a dialog.
pub const ASIDE: f32 = 232.0;

/// Shows a dialog over a page, or only the page.
///
/// While there is a dialog the page neither feels the pointer nor the
/// keyboard. Tab goes around inside the dialog, left and right walk between
/// its actions, and Escape cancels. The page keeps its state when a dialog
/// opens and closes.
pub fn over<'a, Message: Clone + 'static>(
    page: impl Into<Element<'a, Message>>,
    dialog: Option<Dialog<'a, Message>>,
) -> Element<'a, Message> {
    let cancel = dialog.as_ref().and_then(|dialog| dialog.on_cancel.clone());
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
        let title = bar(&kit, dialog.title);
        let title = match dialog.note {
            Some(note) => title.note(note),
            None => title,
        };
        let title = title.action(dialog.corner);
        let title = Column::new().push(title).push(dialog.above);
        let body = if dialog.flush {
            let parts = dialog.body.into_iter().map(|part| part.content);
            Column::with_children(parts).width(Length::Fill)
        } else {
            blocks(&kit, dialog.body)
        };
        let body = scroll(&kit, body).height(Length::Shrink);
        let body = match dialog.scrolls {
            Some(id) => body.id(id),
            None => body,
        };
        let problem = dialog.validates.then(|| {
            let guidance = crate::field::guidance(&kit, dialog.problem);
            surface(Paint::none(), guidance)
                .padding(kit.pad(space::TINY, space::EDGE))
                .width(Length::Fill)
                .into()
        });
        let actions = (!dialog.actions.is_empty())
            .then(|| arrows(Walk::Across, footer(&kit, dialog.actions)).into());
        let or_nothing = |part: Option<Element<'a, Message>>| {
            part.unwrap_or_else(|| Space::new().into())
        };
        Element::new(Window {
            kit,
            aside: dialog.aside.is_some(),
            children: [
                title.into(),
                body.into(),
                or_nothing(problem),
                or_nothing(actions),
                or_nothing(dialog.aside),
            ],
            beside: dialog.on_cancel.filter(|_| dialog.beside),
            veil: dialog.veil,
            centered: dialog.centered,
            first: dialog.first,
            width: dialog.width,
            least: dialog.least,
        })
    }
}

/// The parts of a dialog below each other. What belongs together keeps off
/// the edges as one block.
fn blocks<'a, Message: 'a>(
    kit: &Kit,
    parts: Vec<Part<'a, Message>>,
) -> Column<'a, Message> {
    let mut blocks: Vec<(bool, Vec<Element<'a, Message>>)> = Vec::new();
    for part in parts {
        match blocks.last_mut() {
            Some((false, block)) if !part.reaches => block.push(part.content),
            _ => blocks.push((part.reaches, vec![part.content])),
        }
    }
    let mut body = Column::new().width(Length::Fill);
    for (at, (reaches, block)) in blocks.into_iter().enumerate() {
        let (gap, around) = if reaches {
            (0.0, Padding::ZERO)
        } else {
            (kit.px(space::GAP), kit.pad(16.0, space::EDGE))
        };
        let block = Column::with_children(block)
            .spacing(gap)
            .width(Length::Fill);
        let block = surface(Paint::none(), block)
            .padding(around)
            .width(Length::Fill);
        body = body.push(if at > 0 {
            block.edge(Side::Top, tone::seam())
        } else {
            block
        });
    }
    body
}

/// The frame of a dialog in the middle of the window, perhaps with a veil
/// behind it.
struct Window<'a, Message> {
    kit: Kit,
    /// The parts in the order of these constants. What a dialog does not have
    /// takes no room.
    children: [Element<'a, Message>; 5],
    aside: bool,
    /// What a press beside it sends.
    beside: Option<Message>,
    veil: bool,
    centered: bool,
    first: Option<Id>,
    width: f32,
    least: f32,
}

const TITLE: usize = 0;
const BODY: usize = 1;
const PROBLEM: usize = 2;
const ACTIONS: usize = 3;
const BESIDE: usize = 4;

#[derive(Default)]
struct State {
    /// The control it started on.
    first: Option<Id>,
    /// Whether the keyboard was placed when the dialog opened.
    placed: bool,
    /// Whether a letter is being put together from several keys.
    composing: bool,
    /// Whether the pointer holds something down.
    held: bool,
    /// The control that had the keyboard, and the room there was for the
    /// body, when it was last brought into view.
    seen: Option<(usize, Size)>,
}

impl<Message: Clone> Window<'_, Message> {
    fn frame(layout: Layout<'_>) -> Rectangle {
        let parts = layout.children().map(|part| part.bounds());
        let parts = parts.filter(|part| part.width > 0.0);
        let whole = parts.reduce(|one, other| one.union(&other));
        whole.unwrap_or_default().expand(1.0)
    }

    /// Hands the keyboard over when the dialog opens. Afterwards it keeps the
    /// control that has it in view when the window gets smaller or something
    /// else moves the keyboard.
    fn look_after_focus(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
    ) {
        let mut focused = holder(|operation| {
            self.operate(tree, layout, renderer, operation);
        });
        let state = tree.state.downcast_mut::<State>();
        // The next question of the same dialog has other controls. The one
        // that had the keyboard is gone then.
        if state.first != self.first {
            state.first = self.first.clone();
            state.placed = false;
        }
        // What it starts on may still be busy. Then it gets the keyboard as
        // soon as it can take it.
        let first = self.first.clone().filter(|_| !state.placed);
        if let Some(first) = first.filter(|_| focused.is_none()) {
            let mut walk = |operation: &mut dyn Operation| {
                self.operate(tree, layout, renderer, operation);
            };
            complete(on::<()>(first), &mut walk);
            focused = holder(walk);
        }
        let seen = focused.map(|at| (at, layout.child(BODY).bounds().size()));
        let state = tree.state.downcast_mut::<State>();
        state.placed |= seen.is_some();
        // What is pressed stays below the pointer until it is let go.
        if seen == state.seen || (seen.is_some() && state.held) {
            return;
        }
        state.seen = seen;
        complete(reveal::<()>(), |operation| {
            self.operate(tree, layout, renderer, operation);
        });
        shell.request_redraw();
    }
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for Window<'_, Message> {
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
        let kit = self.kit;
        let size = limits.max();
        // A small window has nothing to give away around it.
        let margin = (size.width.min(size.height) * 0.05).floor();
        let margin = kit.px(space::WIDE).min(margin);
        let room = Size::new(
            (size.width - 2.0 * margin).max(0.0),
            (size.height - 2.0 * margin).max(0.0),
        );
        let width = kit.px(self.width).min(room.width);
        let beside = kit.px(ASIDE);
        let beside = if self.aside && beside + width <= room.width {
            beside
        } else {
            0.0
        };
        let mut place = |index: usize, least: Size, most: Size| {
            self.children[index].as_widget_mut().layout(
                &mut tree.children[index],
                renderer,
                &layout::Limits::with_compression(
                    least,
                    most,
                    Size::new(false, true),
                ),
            )
        };
        // The body gets the room that the other parts leave.
        let mut left = room.height;
        let mut around = |index: usize| {
            let least = Size::new(width, 0.0);
            let part = place(index, least, Size::new(width, left.max(0.0)));
            left -= part.size().height;
            part
        };
        let actions = around(ACTIONS);
        let title = around(TITLE);
        let problem = around(PROBLEM);
        let left = left.max(0.0);
        let taken = room.height - left;
        let least = (kit.px(self.least) - taken).clamp(0.0, left);
        let body = place(BODY, Size::new(width, least), Size::new(width, left));
        let tall = taken + body.size().height;
        // A little above the middle looks like the middle.
        let x = ((size.width - beside - width) / 2.0).round();
        let position = if self.centered { 0.5 } else { 0.44 };
        let y = ((size.height - tall) * position)
            .max(margin.min(((size.height - tall) / 2.0).max(0.0)))
            .round();
        let aside = if beside > 0.0 {
            // A line parts it from the rest.
            let whole = Size::new(beside - 1.0, tall);
            place(BESIDE, whole, whole).move_to(Point::new(x, y))
        } else {
            layout::Node::new(Size::ZERO)
        };
        let mut down = y;
        let mut below = |part: layout::Node| {
            let height = part.size().height;
            let part = part.move_to(Point::new(x + beside, down));
            down += height;
            part
        };
        let nodes = vec![
            below(title),
            below(body),
            below(problem),
            below(actions),
            aside,
        ];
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
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(_))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                let inside = cursor.is_over(Self::frame(layout));
                if !inside && cursor.is_over(layout.bounds()) {
                    // A press beside the dialog never reaches it. The control
                    // that has the keyboard would take it as a reason to give
                    // it up.
                    let presses = matches!(
                        event,
                        Event::Touch(_)
                            | Event::Mouse(mouse::Event::ButtonPressed(
                                mouse::Button::Left
                            ))
                    );
                    if presses && let Some(cancel) = &self.beside {
                        shell.publish(cancel.clone());
                    }
                    shell.capture_event();
                    return;
                }
                // What lies outside its room, such as a row of actions below
                // it, has presses of its own.
                state.held = inside;
            }
            Event::Mouse(mouse::Event::ButtonReleased(_))
            | Event::Touch(
                touch::Event::FingerLifted { .. }
                | touch::Event::FingerLost { .. },
            ) => state.held = false,
            Event::InputMethod(event) => {
                state.composing = matches!(
                    event,
                    input_method::Event::Preedit(text, _) if !text.is_empty()
                );
            }
            _ => {}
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
        match event {
            // The page behind never hears of a key. So the dialog moves the
            // keyboard itself, among its own controls.
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(Named::Tab),
                modifiers,
                ..
            }) if !shell.is_event_captured() => {
                let composing = tree.state.downcast_ref::<State>().composing;
                let walks = !composing
                    && (*modifiers - keyboard::Modifiers::SHIFT).is_empty();
                let walk = |operation: &mut dyn Operation| {
                    self.operate(tree, layout, renderer, operation);
                };
                if walks && modifiers.shift() {
                    complete(previous::<()>(), walk);
                } else if walks {
                    complete(next::<()>(), walk);
                }
                shell.capture_event();
                shell.request_redraw();
            }
            Event::Window(window::Event::RedrawRequested(_)) => {
                self.look_after_focus(tree, layout, renderer, shell);
            }
            _ => {}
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
        if self.veil {
            // The page stays recognizable behind the veil.
            let veil = crate::color::veil(tone::panel(), Color::BLACK, 0.55);
            paint::quad(renderer, layout.bounds(), veil);
        }
        let frame = Self::frame(layout);
        paint::float(renderer, frame, kit.px(20.0));
        Paint::fill(tone::raised())
            .edges(Edges::all(tone::seam_strong()))
            .draw(renderer, frame);
        let aside = layout.child(BESIDE).bounds();
        if aside.width > 0.0 {
            paint::quad(renderer, aside, tone::track());
            let line = Rectangle {
                x: aside.x + aside.width,
                width: 1.0,
                ..aside
            };
            paint::quad(renderer, line, tone::seam_strong());
        }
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
        crate::arrange::overlays(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
