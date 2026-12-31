//! A list of actions or choices, and the layer in which something like it
//! opens from a control.

use crate::focus::{complete, holder, next, step};
use crate::label::{icon, label, prose};
use crate::paint::{Edges, Mark, Paint, Side};
use crate::pinned::PinnedPanel;
use crate::press::press;
use crate::scroll::scroll;
use crate::surface::{rule, surface};
use crate::tip::{Place, beside};
use crate::tokens::{Ink, Kit, Type, space, tone};
use iced::advanced::text::IntoFragment;
use iced::advanced::widget::{Id, Operation, Tree, operation};
use iced::advanced::{
    Clipboard, Layout, Overlay, Shell, Widget, layout, mouse, overlay, renderer,
};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{Column, Row, Space};
use iced::{
    Alignment, Element, Event, Length, Rectangle, Renderer, Size, Theme,
    Vector, touch,
};
use lucide_icons::Icon;
use std::borrow::Cow;

/// The least height of a line in units.
pub const LINE: f32 = 36.0;
/// The most room a menu takes in units. A longer one scrolls, and so does one
/// that is longer than the window has room for.
const MOST: f32 = 620.0;

/// One line of a [`menu`].
pub fn item<'a, Message: 'a>(
    kit: &Kit,
    words: impl IntoFragment<'a>,
) -> Item<'a, Message> {
    Item {
        kit: *kit,
        words: words.into_fragment(),
        icon: None,
        detail: None,
        remark: None,
        selected: false,
        danger: false,
        on_press: None,
        id: None,
    }
}

/// See [`item`].
pub struct Item<'a, Message> {
    kit: Kit,
    words: Cow<'a, str>,
    icon: Option<Icon>,
    detail: Option<Cow<'a, str>>,
    remark: Option<Cow<'a, str>>,
    selected: bool,
    danger: bool,
    on_press: Option<Message>,
    id: Option<Id>,
}

crate::opaque_debug!(Item);

impl<'a, Message> Item<'a, Message> {
    /// Puts a sign before the words.
    #[must_use]
    pub fn icon(self, icon: Icon) -> Self {
        Self {
            icon: Some(icon),
            ..self
        }
    }

    /// Adds a few dim words at the right end, such as a shortcut or a number.
    #[must_use]
    pub fn detail(self, detail: impl IntoFragment<'a>) -> Self {
        Self {
            detail: Some(detail.into_fragment()),
            ..self
        }
    }

    /// Adds a sentence below the words, such as why it cannot be used now.
    #[must_use]
    pub fn remark(self, remark: impl IntoFragment<'a>) -> Self {
        Self {
            remark: Some(remark.into_fragment()),
            ..self
        }
    }

    /// Shows it as what is chosen now.
    #[must_use]
    pub fn selected(self, selected: bool) -> Self {
        Self { selected, ..self }
    }

    /// Stops or deletes something.
    #[must_use]
    pub fn danger(self) -> Self {
        Self {
            danger: true,
            ..self
        }
    }

    /// Sends a message when it is pressed. Without one it is disabled.
    #[must_use]
    pub fn on_press(self, message: Message) -> Self {
        self.on_press_maybe(Some(message))
    }

    /// Sends a message when it is pressed, or disables it.
    #[must_use]
    pub fn on_press_maybe(self, message: Option<Message>) -> Self {
        Self {
            on_press: message,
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

impl<'a, Message: Clone + 'static> From<Item<'a, Message>>
    for Element<'a, Message>
{
    fn from(item: Item<'a, Message>) -> Self {
        let kit = item.kit.lit(item.selected);
        let ink = match (&item.on_press, item.danger) {
            (None, _) => Ink::Dim,
            (_, true) => Ink::Danger,
            _ => Ink::Text,
        };
        let detail = item
            .detail
            .map(|detail| label(&kit, detail).size(Type::Small).ink(Ink::Dim));
        let check = item
            .selected
            .then(|| icon(&kit, Icon::Check).size(16.0).ink(Ink::Live));
        let remark = item.remark.map(|remark| {
            prose(&kit, remark, Type::Fine, Ink::Dim).width(Length::Fill)
        });
        let around = if remark.is_some() { 8.0 } else { 0.0 };
        let words = Column::new()
            .push(label(&kit, item.words.clone()).ink(ink).fill())
            .push(remark)
            .width(Length::Fill);
        let line = Row::new()
            .push(item.icon.map(|sign| icon(&kit, sign).ink(ink)))
            .push(words)
            .push(detail)
            .push(check)
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center);
        let selected = item.selected;
        let line = press(&kit, line, move |status| {
            let fill = match (status.pressed, status.hovered, selected) {
                (true, ..) => Some(tone::pressed()),
                (_, true, _) => Some(tone::hover()),
                (_, _, true) => Some(tone::selected()),
                _ => None,
            };
            let mark = Mark::new(Side::Left, kit.px(3.0), kit.mark());
            Paint {
                fill,
                mark: selected.then_some(mark),
                ..Paint::default()
            }
        })
        .named(item.words)
        .padding(kit.pad(around, space::EDGE))
        .width(Length::Fill)
        .at_least(kit.px(LINE))
        .on_press_maybe(item.on_press);
        match item.id {
            Some(id) => line.id(id).into(),
            None => line.into(),
        }
    }
}

/// Lines below each other on a surface of their own. Show them in a
/// [`popup`].
pub fn menu<'a, Message: Clone + 'static>(
    kit: &Kit,
    items: impl IntoIterator<Item = Item<'a, Message>>,
) -> Menu<'a, Message> {
    Menu {
        kit: *kit,
        header: None,
        lines: Vec::new(),
        width: 240.0,
        id: None,
    }
    .then(items)
}

/// See [`menu`].
pub struct Menu<'a, Message> {
    kit: Kit,
    header: Option<Element<'a, Message>>,
    lines: Vec<Element<'a, Message>>,
    width: f32,
    id: Option<Id>,
}

crate::opaque_debug!(Menu);

impl<'a, Message: Clone + 'static> Menu<'a, Message> {
    /// Adds more lines, parted from those before by a line.
    #[must_use]
    pub fn then(
        mut self,
        items: impl IntoIterator<Item = Item<'a, Message>>,
    ) -> Self {
        let mut items = items.into_iter().map(Element::from).peekable();
        if items.peek().is_some() && !self.lines.is_empty() {
            let line = surface(Paint::none(), rule(tone::seam()))
                .padding(self.kit.pad(4.0, 0.0));
            self.lines.push(line.into());
        }
        self.lines.extend(items);
        self
    }

    /// Adds something else than a line, such as an input or a remark.
    #[must_use]
    pub fn push(mut self, content: impl Into<Element<'a, Message>>) -> Self {
        let content = surface(Paint::none(), content)
            .width(Length::Fill)
            .padding(self.kit.pad(space::SMALL, space::EDGE));
        self.lines.push(content.into());
        self
    }

    /// Puts something above the lines that stays there while they scroll,
    /// such as the [`bar`](crate::bar()) of a menu that opens others.
    #[must_use]
    pub fn header(self, header: impl Into<Element<'a, Message>>) -> Self {
        Self {
            header: Some(header.into()),
            ..self
        }
    }

    /// Its width in units. The default is 240.
    #[must_use]
    pub fn width(self, units: f32) -> Self {
        Self {
            width: units,
            ..self
        }
    }

    /// Names the part that scrolls.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            id: Some(id.into()),
            ..self
        }
    }
}

impl<'a, Message: Clone + 'static> From<Menu<'a, Message>>
    for Element<'a, Message>
{
    fn from(menu: Menu<'a, Message>) -> Self {
        let kit = menu.kit;
        let lines = scroll(&kit, Column::with_children(menu.lines))
            .height(Length::Shrink);
        let lines = match menu.id {
            Some(id) => lines.id(id),
            None => lines,
        };
        let content: Element<'a, Message> = match menu.header {
            Some(header) => PinnedPanel::new(lines, Space::new().height(0.0))
                .header(header)
                .into(),
            None => lines.into(),
        };
        panel(&kit, menu.width, content)
    }
}

/// The same frame and size limits as a menu for a popup with its own body.
pub fn panel<'a, Message: 'a>(
    kit: &Kit,
    width: f32,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let content = iced::widget::container(content).max_height(kit.px(MOST));
    let paint =
        Paint::fill(tone::raised()).edges(Edges::all(tone::seam_strong()));
    surface(paint, content)
        .width(kit.px(width))
        .padding(1.0)
        .floats(kit.px(12.0))
        .into()
}

/// Opens something below a control, such as a [`menu`].
///
/// While it is open it has the pointer and the keyboard to itself: Tab and the
/// arrow keys walk through it, and Escape or a press beside it asks to close
/// it. The caller keeps whether it is open, and puts the keyboard back on the
/// control when it closes.
pub fn popup<'a, Message: 'a>(
    kit: &Kit,
    control: impl Into<Element<'a, Message>>,
    open: Option<Element<'a, Message>>,
    on_close: Message,
) -> Popup<'a, Message> {
    Popup {
        kit: *kit,
        open: open.is_some(),
        children: [control.into(), open.unwrap_or_else(|| Space::new().into())],
        on_close,
        below: Vec::new(),
        least: 3.0 * LINE,
        initial: None,
    }
}

/// See [`popup`].
pub struct Popup<'a, Message> {
    kit: Kit,
    /// The control and what opens from it.
    children: [Element<'a, Message>; 2],
    open: bool,
    on_close: Message,
    below: Vec<Id>,
    least: f32,
    initial: Option<Id>,
}

crate::opaque_debug!(Popup);

impl<Message> Popup<'_, Message> {
    /// Opens it below one control among several, the one with this ID.
    ///
    /// A bar that got too narrow for all of its controls may have hidden that
    /// one. So more can be named, and the first that is there counts.
    #[must_use]
    pub fn below(mut self, id: impl Into<Id>) -> Self {
        self.below.push(id.into());
        self
    }

    /// Allow the popup to overlap its control when less than this many
    /// units remain. A fixed header and footer need room in addition to
    /// the part that scrolls.
    #[must_use]
    pub fn min_room(mut self, units: f32) -> Self {
        self.least = units;
        self
    }

    /// Give the keyboard to this control on opening, if it is available.
    #[must_use]
    pub fn initial_focus(mut self, id: impl Into<Id>) -> Self {
        self.initial = Some(id.into());
        self
    }
}

/// Looks for the first of some controls that is there, and where it appears
/// in the areas that scroll it.
struct Seek<'a> {
    ids: &'a [Id],
    moved: Vector,
    entering: Option<Vector>,
    found: Option<(usize, Rectangle)>,
}

impl Operation for Seek<'_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        // An area announces itself right before it lets us into its content.
        let entered = self.entering.take().unwrap_or(Vector::ZERO);
        self.moved += entered;
        operate(self);
        self.moved -= entered;
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        _bounds: Rectangle,
        _content: Rectangle,
        offset: Vector,
        _state: &mut dyn operation::Scrollable,
    ) {
        self.entering = Some(offset);
    }

    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _state: &mut dyn operation::Focusable,
    ) {
        let first = self.found.map_or(self.ids.len(), |(first, _)| first);
        let sooner = self.ids[..first].iter().position(|one| Some(one) == id);
        if let Some(place) = sooner {
            self.found = Some((place, bounds - self.moved));
        }
    }
}

impl<'a, Message: Clone + 'a> Widget<Message, Theme, Renderer>
    for Popup<'a, Message>
{
    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        self.children[0].as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.children[0].as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.children[0].as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        // The keyboard stays in what is open.
        if !self.open {
            self.children[0].as_widget_mut().operate(
                &mut tree.children[0],
                layout,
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
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.children[0].as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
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
        self.children[0].as_widget().draw(
            &tree.children[0],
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
        let [control, content] = &mut self.children;
        let [control_tree, content_tree] = tree.children.as_mut_slice() else {
            return None;
        };
        if !self.open {
            return control.as_widget_mut().overlay(
                control_tree,
                layout,
                renderer,
                viewport,
                translation,
            );
        }
        let mut seek = Seek {
            ids: &self.below,
            moved: Vector::ZERO,
            entering: None,
            found: None,
        };
        if !self.below.is_empty() {
            control.as_widget_mut().operate(
                control_tree,
                layout,
                renderer,
                &mut seek,
            );
        }
        let anchor = seek.found.map_or(layout.bounds(), |(_, bounds)| bounds);
        Some(overlay::Element::new(Box::new(Open {
            anchor: anchor + translation,
            gap: self.kit.px(space::TINY),
            least: self.kit.px(self.least),
            initial: self.initial.as_ref(),
            content,
            tree: content_tree,
            on_close: self.on_close.clone(),
        })))
    }
}

impl<'a, Message: Clone + 'a> From<Popup<'a, Message>>
    for Element<'a, Message>
{
    fn from(popup: Popup<'a, Message>) -> Self {
        Self::new(popup)
    }
}

/// What is open. It covers the whole window, so that a press beside it closes
/// it and does nothing else.
struct Open<'a, 'b, Message> {
    anchor: Rectangle,
    gap: f32,
    /// How little room above or below its control is still enough for it.
    least: f32,
    initial: Option<&'b Id>,
    content: &'b mut Element<'a, Message>,
    tree: &'b mut Tree,
    on_close: Message,
}

impl<Message> Open<'_, '_, Message> {
    fn walk(
        &mut self,
        layout: Layout<'_>,
        renderer: &Renderer,
    ) -> impl FnMut(&mut dyn Operation) {
        let content = layout.child(0);
        move |operation: &mut dyn Operation| {
            self.content
                .as_widget_mut()
                .operate(self.tree, content, renderer, operation);
        }
    }
}

impl<Message: Clone> Overlay<Message, Theme, Renderer>
    for Open<'_, '_, Message>
{
    fn layout(&mut self, renderer: &Renderer, window: Size) -> layout::Node {
        let gaps = 2.0 * self.gap;
        let above = self.anchor.y - gaps;
        let below = window.height - self.anchor.y - self.anchor.height - gaps;
        let mut tall = above.max(below);
        if tall < self.least {
            // Beside its control it would have no room, so it lies over it.
            tall = window.height - gaps;
        }
        let room = Size::new((window.width - gaps).max(0.0), tall.max(0.0));
        let content = self.content.as_widget_mut().layout(
            self.tree,
            renderer,
            &layout::Limits::new(Size::ZERO, room),
        );
        let size = content.size();
        let at = beside(self.anchor, size, Place::Below, self.gap, window);
        let content = vec![content.move_to(at)];
        let node = layout::Node::with_children(window, content);
        // The first line has the keyboard from the start, unless the caller
        // chose another one.
        let layout = Layout::new(&node);
        if holder(self.walk(layout, renderer)).is_none() {
            if let Some(id) = self.initial {
                complete(
                    crate::focus::on::<()>(id.clone()),
                    self.walk(layout, renderer),
                );
            }
            if self.initial.is_none()
                || holder(self.walk(layout, renderer)).is_none()
            {
                complete(next::<()>(), self.walk(layout, renderer));
            }
        }
        node
    }

    fn operate(
        &mut self,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.walk(layout, renderer)(operation);
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        let content = layout.child(0);
        let pressed = matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(_))
                | Event::Touch(touch::Event::FingerPressed { .. })
        );
        if pressed && !cursor.is_over(content.bounds()) {
            shell.publish(self.on_close.clone());
            shell.capture_event();
            return;
        }
        let key = match event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(key),
                modifiers,
                ..
            }) => Some((key, modifiers)),
            _ => None,
        };
        // How far a key goes, and whether the first line follows the last.
        let far = match key {
            // Here and not in the content, because a dialog around it takes
            // Escape for itself before the content hears of it.
            Some((Named::Escape, _)) => {
                shell.publish(self.on_close.clone());
                shell.capture_event();
                return;
            }
            Some((Named::Tab, modifiers)) if modifiers.shift() => {
                Some((-1, true))
            }
            Some((Named::Tab | Named::ArrowDown, _)) => Some((1, true)),
            Some((Named::ArrowUp, _)) => Some((-1, true)),
            Some((Named::Home, _)) => Some((isize::MIN / 2, false)),
            Some((Named::End, _)) => Some((isize::MAX / 2, false)),
            _ => None,
        };
        // A scope around the content may want to move the keyboard by Tab
        // itself, and an input moves its cursor with the other two.
        let own =
            matches!(key, Some((Named::Tab | Named::Home | Named::End, _)));
        if far.is_none() || own {
            self.content.as_widget_mut().update(
                self.tree,
                event,
                content,
                cursor,
                renderer,
                clipboard,
                shell,
                &layout.bounds(),
            );
        }
        if let Some((by, wrap)) = far.filter(|_| !shell.is_event_captured()) {
            complete(step(by, wrap), self.walk(layout, renderer));
            shell.request_redraw();
        }
        // Nothing below it may hear of a key or feel the wheel.
        if matches!(
            event,
            Event::Keyboard(_)
                | Event::Mouse(mouse::Event::WheelScrolled { .. })
        ) || pressed
        {
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let interaction = self.content.as_widget().mouse_interaction(
            self.tree,
            layout.child(0),
            cursor,
            &layout.bounds(),
            renderer,
        );
        // What lies below it cannot be pressed.
        interaction.max(mouse::Interaction::Idle)
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        self.content.as_widget().draw(
            self.tree,
            renderer,
            theme,
            style,
            layout.child(0),
            cursor,
            &layout.bounds(),
        );
    }

    fn overlay<'c>(
        &'c mut self,
        layout: Layout<'c>,
        renderer: &Renderer,
    ) -> Option<overlay::Element<'c, Message, Theme, Renderer>> {
        // A choice inside opens its own list above this one.
        self.content.as_widget_mut().overlay(
            self.tree,
            layout.child(0),
            renderer,
            &layout.bounds(),
            Vector::ZERO,
        )
    }
}
