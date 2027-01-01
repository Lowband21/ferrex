//! Where the keyboard is, and how it moves.
//!
//! [`next`] and [`previous`] are operations for Tab and Shift+Tab. They wrap
//! around, and they scroll what they reach into view, which Iced's own ones do
//! not. [`arrows`] lets the arrow keys walk through a list or a rail.

use iced::advanced::widget::operation::{
    Focusable, Outcome, Scrollable, TextInput, scrollable::AbsoluteOffset,
};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
};
use iced::keyboard::{self, Key, key::Named};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, touch,
    window,
};
use std::any::Any;

/// Moves the keyboard to the next control and scrolls it into view. After the
/// last one comes the first.
pub fn next<T: Send + 'static>() -> impl Operation<T> {
    Look {
        by: 1,
        wrap: true,
        ..Look::default()
    }
}

/// Moves the keyboard to the control before and scrolls it into view. Before
/// the first one comes the last.
pub fn previous<T: Send + 'static>() -> impl Operation<T> {
    Look {
        by: -1,
        wrap: true,
        ..Look::default()
    }
}

/// Moves the keyboard to a control and scrolls it into view.
pub fn on<T: Send + 'static>(target: impl Into<Id>) -> impl Operation<T> {
    Look {
        target: Some(target.into()),
        ..Look::default()
    }
}

/// Moves the keyboard to the first control inside a container and scrolls it
/// into view. A row that takes the keyboard itself gets it if there is none.
pub fn inside<T: Send + 'static>(outer: impl Into<Id>) -> impl Operation<T> {
    Look {
        target: Some(outer.into()),
        inside: true,
        ..Look::default()
    }
}

/// Moves the keyboard by so many controls and scrolls it into view. Beyond the
/// last one it starts over with the first, or it stays there.
pub(crate) fn step(by: isize, wrap: bool) -> impl Operation {
    Look {
        by,
        wrap,
        ..Look::default()
    }
}

/// Moves the keyboard to a control, counted from the first one, and scrolls it
/// into view.
fn nth(at: usize) -> impl Operation {
    Go { goal: at, at: 0 }
}

/// Scrolls the control that holds the keyboard into view.
pub fn reveal<T: Send + 'static>() -> impl Operation<T> {
    Find::default()
}

/// Scrolls a container or a control into view, wherever the keyboard is. That
/// stays there.
pub fn show<T: Send + 'static>(target: impl Into<Id>) -> impl Operation<T> {
    Find {
        target: Some(target.into()),
        ..Find::default()
    }
}

/// Counts the controls and notes where the keyboard is.
#[derive(Debug, Default)]
struct Look {
    by: isize,
    wrap: bool,
    /// How many controls a line has, for a step to another line.
    line: Option<usize>,
    target: Option<Id>,
    /// Whether to go on into the target.
    inside: bool,
    /// Where the target is, until a control inside it was met.
    outer: Option<Rectangle>,
    seen: usize,
    focused: Option<usize>,
    named: Option<usize>,
}

impl Look {
    /// The control the keyboard should go to.
    fn goal(&self) -> Option<usize> {
        if self.target.is_some() {
            return self.named;
        }
        let last = self.seen.checked_sub(1)?;
        let goal = match self.focused {
            None if self.by < 0 => return Some(last),
            None => return Some(0),
            Some(at) => at as isize + self.by,
        };
        if let (Some(at), Some(line)) = (self.focused, self.line) {
            let is_last = at / line == last / line;
            return Some(match usize::try_from(goal) {
                Ok(goal) if goal <= last => goal,
                // The last line may be shorter than the others.
                Ok(_) if !is_last => last,
                _ => at,
            });
        }
        let goal = if self.wrap {
            goal.rem_euclid(self.seen as isize)
        } else {
            goal.clamp(0, last as isize)
        };
        Some(goal as usize)
    }
}

impl<T: Send + 'static> Operation<T> for Look {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if self.inside && id.is_some() && id == self.target.as_ref() {
            self.outer = Some(bounds);
        }
    }

    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn Focusable,
    ) {
        if state.is_focused() {
            self.focused = Some(self.seen);
        }
        let within = |outer: Rectangle| outer.contains(bounds.center());
        if id.is_some() && id == self.target.as_ref() {
            self.named = Some(self.seen);
            self.outer = self.inside.then_some(bounds);
        } else if self.outer.is_some_and(within) {
            self.named = Some(self.seen);
            self.outer = None;
        }
        self.seen += 1;
    }

    fn finish(&self) -> Outcome<T> {
        match self.goal() {
            Some(goal) => Outcome::Chain(Box::new(Go { goal, at: 0 })),
            None => Outcome::None,
        }
    }
}

/// Hands the keyboard over.
#[derive(Debug)]
struct Go {
    goal: usize,
    at: usize,
}

impl<T: Send + 'static> Operation<T> for Go {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn focusable(
        &mut self,
        _id: Option<&Id>,
        _bounds: Rectangle,
        state: &mut dyn Focusable,
    ) {
        // Focusing an input again would move its cursor.
        match (self.at == self.goal, state.is_focused()) {
            (true, false) => state.focus(),
            (false, true) => state.unfocus(),
            _ => {}
        }
        self.at += 1;
    }

    fn finish(&self) -> Outcome<T> {
        Outcome::Chain(Box::new(Find::default()))
    }
}

/// A scrolling area, as it was laid out.
#[derive(Debug, Clone, Copy)]
struct Area {
    bounds: Rectangle,
    content: Rectangle,
    offset: Vector,
}

/// Looks for the control that holds the keyboard, or for what has a name, and
/// the areas around it.
#[derive(Debug, Default)]
struct Find {
    target: Option<Id>,
    areas: Vec<Area>,
    around: Vec<usize>,
    entering: Option<usize>,
    found: Option<(Rectangle, Vec<usize>)>,
}

impl<T: Send + 'static> Operation<T> for Find {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        // An area announces itself right before it lets us into its content.
        let entered = self.entering.take();
        self.around.extend(entered);
        operate(self);
        if entered.is_some() {
            self.around.pop();
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id.is_some() && id == self.target.as_ref() {
            self.found = Some((bounds, self.around.clone()));
        }
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        offset: Vector,
        _state: &mut dyn Scrollable,
    ) {
        self.entering = Some(self.areas.len());
        self.areas.push(Area {
            bounds,
            content,
            offset,
        });
    }

    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn Focusable,
    ) {
        let is_it = match &self.target {
            Some(target) => id == Some(target),
            None => state.is_focused(),
        };
        if is_it {
            self.found = Some((bounds, self.around.clone()));
        }
    }

    fn finish(&self) -> Outcome<T> {
        let Some((target, around)) = &self.found else {
            return Outcome::None;
        };
        let mut target = *target;
        let mut moves = Vec::new();
        for index in around.iter().rev() {
            let area = self.areas[*index];
            let offset = revealed(area, target);
            if offset != area.offset {
                moves.push((*index, offset));
            }
            // What the area around this one has to show is where the target
            // appears on screen now.
            target = (target - offset)
                .intersection(&area.bounds)
                .unwrap_or(area.bounds);
        }
        if moves.is_empty() {
            Outcome::None
        } else {
            Outcome::Chain(Box::new(Scroll { moves, at: 0 }))
        }
    }
}

/// The nearest offset at which an area shows a part of its content.
fn revealed(area: Area, target: Rectangle) -> Vector {
    let along = |offset: f32,
                 (start, length): (f32, f32),
                 content: f32,
                 (from, size): (f32, f32)| {
        let end = (content - length).max(0.0);
        // Leave a little air, so that the neighbour shows there is more. What
        // barely fits has the same room above and below, and shows whole.
        let spare = (length - size).max(0.0) / 2.0;
        let air = (length / 8.0).min(24.0).min(spare);
        let lowest = from + size - start - length + air;
        let highest = from - start - air;
        if size > length {
            from - start
        } else if offset > highest {
            highest
        } else if offset < lowest {
            lowest
        } else {
            offset
        }
        .clamp(0.0, end)
    };
    Vector::new(
        along(
            area.offset.x,
            (area.bounds.x, area.bounds.width),
            area.content.width,
            (target.x, target.width),
        ),
        along(
            area.offset.y,
            (area.bounds.y, area.bounds.height),
            area.content.height,
            (target.y, target.height),
        ),
    )
}

/// Scrolls the areas that were found.
#[derive(Debug)]
struct Scroll {
    moves: Vec<(usize, Vector)>,
    at: usize,
}

impl<T: Send + 'static> Operation<T> for Scroll {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        _bounds: Rectangle,
        _content: Rectangle,
        _offset: Vector,
        state: &mut dyn Scrollable,
    ) {
        let offset = self.moves.iter().find(|(index, _)| *index == self.at);
        if let Some((_, offset)) = offset {
            state.scroll_to(AbsoluteOffset {
                x: Some(offset.x),
                y: Some(offset.y),
            });
        }
        self.at += 1;
    }
}

/// Lets an operation into a pane without the controls that nobody can see
/// there, because the pane is folded away or something lies over it.
///
/// What can be scrolled into view counts as seen. A control that already has
/// the keyboard is let through, so that Tab goes on from there.
pub(crate) struct Seen<'a> {
    operation: &'a mut dyn Operation,
    /// What shows, in the measures of the content it is asked about.
    part: Rectangle,
    /// The same for the area that announced itself last.
    entering: Option<Rectangle>,
}

impl<'a> Seen<'a> {
    pub(crate) fn new(
        operation: &'a mut dyn Operation,
        part: Rectangle,
    ) -> Self {
        Self {
            operation,
            part,
            entering: None,
        }
    }
}

impl Operation for Seen<'_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        // An area announces itself right before it lets us into its content.
        let part = self.entering.take().unwrap_or(self.part);
        self.operation.traverse(&mut |operation| {
            operate(&mut Seen::new(operation, part));
        });
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        self.operation.container(id, bounds);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        offset: Vector,
        state: &mut dyn Scrollable,
    ) {
        self.entering = Some(shown(self.part, bounds, content));
        self.operation
            .scrollable(id, bounds, content, offset, state);
    }

    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn Focusable,
    ) {
        if state.is_focused() || self.part.intersects(&bounds) {
            self.operation.focusable(id, bounds, state);
        }
    }

    fn text_input(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn TextInput,
    ) {
        // An input announces itself here first and as focusable second. Both
        // belong together.
        if self.part.intersects(&bounds) {
            self.operation.text_input(id, bounds, state);
        }
    }

    fn text(&mut self, id: Option<&Id>, bounds: Rectangle, text: &str) {
        self.operation.text(id, bounds, text);
    }

    fn custom(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn Any,
    ) {
        self.operation.custom(id, bounds, state);
    }
}

/// What an area can show of its content, while only a part of everything
/// around it shows.
fn shown(part: Rectangle, area: Rectangle, content: Rectangle) -> Rectangle {
    let Some(part) = part.intersection(&area) else {
        return Rectangle::with_size(Size::ZERO);
    };
    // Along the way it scrolls, all of the content can come into view.
    let (x, width) = if content.width > area.width {
        (content.x, content.width)
    } else {
        (part.x, part.width)
    };
    let (y, height) = if content.height > area.height {
        (content.y, content.height)
    } else {
        (part.y, part.height)
    };
    Rectangle {
        x,
        y,
        width,
        height,
    }
}

/// Runs an operation and everything that follows from it on one element.
pub(crate) fn run<Message>(
    element: &mut Element<'_, Message>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
    operation: impl Operation + 'static,
) {
    let widget = element.as_widget_mut();
    complete(operation, |operation| {
        widget.operate(tree, layout, renderer, operation);
    });
}

/// Hands an operation and everything that follows from it to `operate`, for a
/// widget that moves the keyboard in its own content.
pub fn complete(
    operation: impl Operation + 'static,
    mut operate: impl FnMut(&mut dyn Operation),
) {
    let mut operation: Box<dyn Operation> = Box::new(operation);
    loop {
        operate(operation.as_mut());
        match operation.finish() {
            Outcome::Chain(next) => operation = next,
            Outcome::None | Outcome::Some(()) => break,
        }
    }
}

/// Which control holds the keyboard, counted from the first one.
pub(crate) fn holder(
    mut operate: impl FnMut(&mut dyn Operation),
) -> Option<usize> {
    let mut look = Look::default();
    operate(&mut look);
    look.focused
}

/// Whether anything inside an element holds the keyboard.
pub(crate) fn holds_focus<Message>(
    element: &mut Element<'_, Message>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
) -> bool {
    struct Held(bool);
    impl Operation for Held {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn focusable(
            &mut self,
            _id: Option<&Id>,
            _bounds: Rectangle,
            state: &mut dyn Focusable,
        ) {
            self.0 |= state.is_focused();
        }
    }
    let mut held = Held(false);
    element
        .as_widget_mut()
        .operate(tree, layout, renderer, &mut held);
    held.0
}

/// Whether a text input inside an element is being edited. A button beside the
/// input shows its own focus and does not count.
pub(crate) fn holds_input<Message>(
    element: &mut Element<'_, Message>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
) -> bool {
    #[derive(Default)]
    struct Held {
        input: bool,
        held: bool,
    }
    impl Operation for Held {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn text_input(
            &mut self,
            _id: Option<&Id>,
            _bounds: Rectangle,
            _state: &mut dyn iced::advanced::widget::operation::TextInput,
        ) {
            // Iced announces an input as text first and as focusable second.
            self.input = true;
        }
        fn focusable(
            &mut self,
            _id: Option<&Id>,
            _bounds: Rectangle,
            state: &mut dyn Focusable,
        ) {
            self.held |= self.input && state.is_focused();
            self.input = false;
        }
    }
    let mut held = Held::default();
    element
        .as_widget_mut()
        .operate(tree, layout, renderer, &mut held);
    held.held
}

/// Follows the keyboard in something whose second part comes and goes, such as
/// details beside a list.
///
/// What goes away takes the keyboard along, and Tab would start at the top of
/// the window again. So it goes back to where it was in the first part.
/// Whoever uses the pointer needs none of this.
#[derive(Debug, Default)]
pub(crate) struct Lent {
    /// The control of the first part that last held the keyboard, counted from
    /// the first one.
    from: usize,
    /// Whether the second part had it when it was last drawn.
    away: bool,
    /// Whether it is on its way back. A control that waits for an answer
    /// cannot take it yet.
    back: bool,
    /// Whether a key was pressed last, and not the pointer.
    by_key: bool,
}

impl Lent {
    /// `there` says whether the second part is there. `operate` hands an
    /// operation to the first part or to the second one.
    pub(crate) fn follow<Message>(
        &mut self,
        event: &Event,
        there: bool,
        mut operate: impl FnMut(usize, &mut dyn Operation),
        shell: &mut Shell<'_, Message>,
    ) {
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed { .. }) => {
                self.by_key = true;
                self.back = false;
            }
            Event::Mouse(mouse::Event::ButtonPressed(_))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                self.by_key = false;
                self.back = false;
            }
            Event::Window(window::Event::RedrawRequested(_)) => {
                let first = holder(|operation| operate(0, operation));
                let second = there
                    && holder(|operation| operate(1, operation)).is_some();
                let lost = self.away && !there && self.by_key;
                self.from = first.unwrap_or(self.from);
                self.away = second;
                self.back = (self.back || lost) && first.is_none();
                if self.back {
                    let back = nth(self.from);
                    complete(back, |operation| operate(0, operation));
                    if holder(|operation| operate(0, operation)).is_some() {
                        self.back = false;
                        shell.request_redraw();
                    }
                }
            }
            _ => {}
        }
    }
}

/// The way the arrow keys walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Walk {
    /// Up and down.
    Down,
    /// Left and right.
    Across,
    /// Every way, through lines of this many controls.
    Around(usize),
}

/// Lets the arrow keys walk between the controls inside, once one of them
/// holds the keyboard. Home and End go to the first and the last. Tab still
/// visits every control, unless they are [`Arrows::one_stop`].
pub fn arrows<'a, Message: 'a>(
    walk: Walk,
    content: impl Into<Element<'a, Message>>,
) -> Arrows<'a, Message> {
    Arrows {
        walk,
        one_stop: false,
        content: content.into(),
    }
}

/// A group the arrow keys walk through, see [`arrows`].
pub struct Arrows<'a, Message> {
    walk: Walk,
    one_stop: bool,
    content: Element<'a, Message>,
}

crate::opaque_debug!(Arrows);

impl<Message> Arrows<'_, Message> {
    /// Makes all of them one stop for Tab, for a drawing with many values. Tab
    /// goes to the first one, and from any of them to what comes after them.
    #[must_use]
    pub fn one_stop(self) -> Self {
        Self {
            one_stop: true,
            ..self
        }
    }
}

/// Finds the control that holds the keyboard, or else the first one.
#[derive(Default)]
struct Entrance(Option<Rectangle>);

impl Operation for Entrance {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn Focusable,
    ) {
        if state.is_focused() || self.0.is_none() {
            self.0 = Some(bounds);
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Arrows<'_, Message> {
    fn tag(&self) -> tree::Tag {
        struct Tag;
        tree::Tag::of::<Tag>()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(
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
        let content = self.content.as_widget_mut();
        let tree = &mut tree.children[0];
        if !self.one_stop {
            content.operate(tree, layout, renderer, operation);
            return;
        }
        let mut entrance = Entrance::default();
        content.operate(tree, layout, renderer, &mut entrance);
        // All others count as out of sight.
        let middle = entrance.0.unwrap_or_default().center();
        let part = Rectangle::new(middle, Size::UNIT);
        let mut only = Seen::new(operation, part);
        content.operate(tree, layout, renderer, &mut only);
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
        let tree = &mut tree.children[0];
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
        let Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(key),
            modifiers,
            ..
        }) = event
        else {
            return;
        };
        if shell.is_event_captured() || !modifiers.is_empty() {
            return;
        }
        let line = match (self.walk, key) {
            (Walk::Around(line), Named::ArrowDown | Named::ArrowUp) => {
                Some(line.max(1))
            }
            _ => None,
        };
        let whole = line.map_or(1, |line| line as isize);
        let by = match (self.walk, key) {
            (Walk::Down | Walk::Around(_), Named::ArrowDown) => whole,
            (Walk::Down | Walk::Around(_), Named::ArrowUp) => -whole,
            (Walk::Across | Walk::Around(_), Named::ArrowRight) => 1,
            (Walk::Across | Walk::Around(_), Named::ArrowLeft) => -1,
            (_, Named::Home) => isize::MIN / 2,
            (_, Named::End) => isize::MAX / 2,
            _ => return,
        };
        if !holds_focus(&mut self.content, tree, layout, renderer) {
            return;
        }
        let step = Look {
            by,
            line,
            ..Look::default()
        };
        run(&mut self.content, tree, layout, renderer, step);
        shell.capture_event();
        shell.request_redraw();
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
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
        self.content.as_widget().draw(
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
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Arrows<'a, Message>> for Element<'a, Message> {
    fn from(arrows: Arrows<'a, Message>) -> Self {
        Self::new(arrows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::Point;

    fn look(by: isize, wrap: bool, focused: Option<usize>) -> Option<usize> {
        Look {
            by,
            wrap,
            seen: 4,
            focused,
            ..Look::default()
        }
        .goal()
    }

    #[test]
    fn a_step_to_another_line_stays_where_there_is_none() {
        let look = |by: isize, at| {
            let focused = Some(at);
            let line = Some(3);
            Look {
                by,
                line,
                seen: 8,
                focused,
                ..Look::default()
            }
            .goal()
        };
        // Three lines, of which the last one has two.
        assert_eq!(look(3, 1), Some(4));
        assert_eq!(look(-3, 4), Some(1));
        assert_eq!(look(3, 5), Some(7), "the line below is shorter");
        assert_eq!(look(-3, 2), Some(2));
        assert_eq!(look(3, 6), Some(6));
    }

    #[test]
    fn tab_wraps_around_and_arrows_stop_at_the_ends() {
        assert_eq!(look(1, true, None), Some(0));
        assert_eq!(look(-1, true, None), Some(3));
        assert_eq!(look(1, true, Some(3)), Some(0));
        assert_eq!(look(-1, true, Some(0)), Some(3));
        assert_eq!(look(1, false, Some(3)), Some(3));
        assert_eq!(look(-1, false, Some(0)), Some(0));
        // Home and End.
        assert_eq!(look(isize::MIN / 2, false, Some(2)), Some(0));
        assert_eq!(look(isize::MAX / 2, false, Some(2)), Some(3));
    }

    #[test]
    fn a_control_below_the_fold_is_scrolled_into_view_and_no_further() {
        let area = |y| Area {
            bounds: Rectangle::new(
                Point::new(0.0, 100.0),
                Size::new(200.0, 200.0),
            ),
            content: Rectangle::new(
                Point::new(0.0, 100.0),
                Size::new(200.0, 1000.0),
            ),
            offset: Vector::new(0.0, y),
        };
        let row = |index: f32| {
            Rectangle::new(
                Point::new(0.0, 100.0 + index * 40.0),
                Size::new(200.0, 40.0),
            )
        };
        // Already visible: nothing moves.
        assert_eq!(revealed(area(0.0), row(1.0)).y, 0.0);
        // Row 9 ends at 400, so its area shows up to there and a little more.
        assert_eq!(revealed(area(0.0), row(9.0)).y, 224.0);
        // From below, it stops above the row.
        assert_eq!(revealed(area(800.0), row(9.0)).y, 336.0);
        // The last row is at the very end, never beyond it.
        assert_eq!(revealed(area(0.0), row(24.0)).y, 800.0);
        assert_eq!(revealed(area(800.0), row(0.0)).y, 0.0);
        // One that barely fits shows whole, from below and from above.
        let tall =
            Rectangle::new(Point::new(0.0, 500.0), Size::new(200.0, 190.0));
        assert_eq!(revealed(area(0.0), tall).y, 395.0);
        assert_eq!(revealed(area(800.0), tall).y, 395.0);
    }

    #[test]
    fn what_can_be_scrolled_into_view_counts_as_seen() {
        let place = |x, y, width, height| {
            Rectangle::new(Point::new(x, y), Size::new(width, height))
        };
        // A sheet covers all but the left 300 pixels of the pane.
        let pane = place(0.0, 0.0, 300.0, 600.0);
        let area = place(0.0, 100.0, 800.0, 500.0);
        let long = place(0.0, 100.0, 800.0, 3000.0);
        assert_eq!(shown(pane, area, long), place(0.0, 100.0, 300.0, 3000.0));
        // It is short enough and stands still.
        assert_eq!(shown(pane, area, area), place(0.0, 100.0, 300.0, 500.0));
        // Nothing of the area shows, so nothing in it can.
        let folded = place(0.0, 0.0, 0.0, 600.0);
        assert_eq!(shown(folded, area, long).size(), Size::ZERO);
    }
}
