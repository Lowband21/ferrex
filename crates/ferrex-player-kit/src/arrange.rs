//! Arrangements that Iced's rows and columns do not offer: a line whose right
//! end keeps its room, cells that touch and give way evenly, words that run
//! over several lines with an input after the last one, things whose places
//! follow from how wide they are, and a page that reaches the end of the
//! window.

use crate::paint::{Side, quad, strip};
use crate::tokens::{Kit, height};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
};
use iced::{
    Color, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme,
    Vector,
};

/// Puts one thing at the left end of a line and one at the right.
///
/// The right one takes its room first, because it holds actions and values.
/// The left one gets what remains and shortens its text.
pub fn ends<'a, Message: 'a>(
    lead: impl Into<Element<'a, Message>>,
    trail: impl Into<Element<'a, Message>>,
) -> Ends<'a, Message> {
    Ends {
        children: vec![lead.into(), trail.into()],
        gap: 0.0,
        keep: 72.0,
        height: Length::Shrink,
        folds: None,
        wraps: false,
        leads: false,
    }
}

/// See [`ends`].
pub struct Ends<'a, Message> {
    /// The left one, the right one, and what replaces the right one when the
    /// line folds.
    children: Vec<Element<'a, Message>>,
    gap: f32,
    keep: f32,
    height: Length,
    folds: Option<f32>,
    wraps: bool,
    leads: bool,
}

crate::opaque_debug!(Ends);

impl<'a, Message> Ends<'a, Message> {
    /// The least gap between the two, in logical pixels.
    #[must_use]
    pub fn gap(self, gap: f32) -> Self {
        Self { gap, ..self }
    }

    /// What the one that gives way keeps even when the other one wants more.
    #[must_use]
    pub fn keep(self, keep: f32) -> Self {
        Self { keep, ..self }
    }

    /// Lets the left one take its room first, for a picture with words beside
    /// it. The right one gets what remains.
    #[must_use]
    pub fn leads(self) -> Self {
        Self {
            leads: true,
            ..self
        }
    }

    /// The height of the line. By default it is as high as its content.
    #[must_use]
    pub fn height(self, height: impl Into<Length>) -> Self {
        Self {
            height: height.into(),
            ..self
        }
    }

    /// Shows this below the left one, in place of the right one, when the
    /// line is narrower than `below` logical pixels.
    #[must_use]
    pub fn folds(
        mut self,
        below: f32,
        instead: impl Into<Element<'a, Message>>,
    ) -> Self {
        self.children.truncate(2);
        self.children.push(instead.into());
        Self {
            folds: Some(below),
            ..self
        }
    }

    /// Puts the right one below the left one where the one that gives way
    /// would keep too little room, see [`Ends::keep`].
    #[must_use]
    pub fn wraps(self) -> Self {
        Self {
            wraps: true,
            ..self
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Ends<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, self.height)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let limits = limits.width(Length::Fill).height(self.height);
        let room = limits.max();
        // Without a height of its own the line is as high as its words. What
        // wants to fill it must not take the whole window.
        let hugs = limits.compression().height;
        let mut place = |index: usize, size: Size, hugs: bool| {
            self.children[index].as_widget_mut().layout(
                &mut tree.children[index],
                renderer,
                &layout::Limits::with_compression(
                    Size::ZERO,
                    Size::new(size.width.max(0.0), size.height),
                    Size::new(false, hugs),
                ),
            )
        };
        let nothing = || layout::Node::new(Size::ZERO);
        if self.folds.is_some_and(|below| room.width < below) {
            let left = place(0, room, hugs);
            let below = place(2, room, true);
            let tall = left.size().height;
            return layout::Node::with_children(
                Size::new(room.width, tall + below.size().height),
                vec![left, nothing(), below.move_to(Point::new(0.0, tall))],
            );
        }
        let keep = self.keep.min(room.width);
        // The one that takes its room first, and the one that gives way.
        let [first, second] = if self.leads { [0, 1] } else { [1, 0] };
        let in_order = |first: layout::Node, second: layout::Node| {
            if self.leads {
                (first, second)
            } else {
                (second, first)
            }
        };
        if self.wraps {
            // As wide as it would be with the line for itself.
            let whole = place(first, room, true);
            if room.width - whole.size().width - self.gap < keep {
                let (left, right) = in_order(whole, place(second, room, true));
                let down = left.size().height + self.gap;
                let size = Size::new(room.width, down + right.size().height);
                let below = right.move_to(Point::new(0.0, down));
                let mut nodes = vec![left, below];
                nodes.resize_with(self.children.len(), nothing);
                return layout::Node::with_children(size, nodes);
            }
        }
        let size = Size::new(room.width - keep, room.height);
        let mut own = place(first, size, hugs);
        let wide = own.size().width;
        let gap = if wide > 0.0 { self.gap } else { 0.0 };
        let size = Size::new(room.width - wide - gap, room.height);
        let rest = place(second, size, hugs);
        if hugs {
            let tall = rest.size().height.max(own.size().height);
            own = place(first, Size::new(wide, tall), false);
        }
        let (left, right) = in_order(own, rest);
        let height = left.size().height.max(right.size().height);
        let size = limits.resolve(
            Length::Fill,
            self.height,
            Size::new(left.size().width + gap + right.size().width, height),
        );
        let middle = |node: &layout::Node| {
            ((size.height - node.size().height) / 2.0).round()
        };
        let at = Point::new(size.width - right.size().width, middle(&right));
        let down = middle(&left);
        let mut nodes =
            vec![left.move_to(Point::new(0.0, down)), right.move_to(at)];
        nodes.resize_with(self.children.len(), nothing);
        layout::Node::with_children(size, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operate(&mut self.children, tree, layout, renderer, operation);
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
        update(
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
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        interaction(&self.children, tree, layout, cursor, viewport, renderer)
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
        draw(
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
        overlays(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Ends<'a, Message>> for Element<'a, Message> {
    fn from(ends: Ends<'a, Message>) -> Self {
        Self::new(ends)
    }
}

/// Puts cells side by side so that they share one line between them.
///
/// When they do not fit, the widest give way first, so that every cell stays
/// in reach and shortens its text instead of leaving the window.
pub fn joined<'a, Message: 'a>(
    cells: impl IntoIterator<Item = Element<'a, Message>>,
) -> Joined<'a, Message> {
    Joined {
        children: cells.into_iter().collect(),
        line: None,
        before: false,
        after: false,
        around: false,
        even: false,
        width: Length::Shrink,
        height: Length::Shrink,
    }
}

/// See [`joined`].
pub struct Joined<'a, Message> {
    children: Vec<Element<'a, Message>>,
    line: Option<Color>,
    before: bool,
    after: bool,
    around: bool,
    even: bool,
    width: Length,
    height: Length,
}

crate::opaque_debug!(Joined);

impl<Message> Joined<'_, Message> {
    /// Draws a line of this color between the cells.
    #[must_use]
    pub fn line(self, color: Color) -> Self {
        Self {
            line: Some(color),
            ..self
        }
    }

    /// Also draws the line before the first cell.
    #[must_use]
    pub fn before(self) -> Self {
        Self {
            before: true,
            ..self
        }
    }

    /// Also draws the line after the last cell.
    #[must_use]
    pub fn after(self) -> Self {
        Self {
            after: true,
            ..self
        }
    }

    /// Also draws the line around the whole group.
    #[must_use]
    pub fn around(self) -> Self {
        Self {
            around: true,
            before: true,
            after: true,
            ..self
        }
    }

    /// Fills its room and gives every cell the same width.
    #[must_use]
    pub fn even(self) -> Self {
        Self {
            even: true,
            width: Length::Fill,
            ..self
        }
    }

    /// The height of the cells.
    #[must_use]
    pub fn height(self, height: impl Into<Length>) -> Self {
        Self {
            height: height.into(),
            ..self
        }
    }
}

/// Fits widths into a room by cutting down the widest first.
pub(crate) fn give_way(natural: &[f32], room: f32) -> Vec<f32> {
    let mut narrow = natural.to_vec();
    if natural.iter().sum::<f32>() <= room || natural.is_empty() {
        return narrow;
    }
    let mut sorted = narrow.clone();
    sorted.sort_by(f32::total_cmp);
    let (mut left, mut cap) = (room.max(0.0), 0.0);
    for (index, width) in sorted.iter().enumerate() {
        cap = left / (sorted.len() - index) as f32;
        if *width > cap {
            break;
        }
        left -= width;
    }
    for width in &mut narrow {
        *width = width.min(cap);
    }
    narrow
}

/// Turns widths into whole pixels without changing their sum.
pub(crate) fn on_pixels(widths: &mut [f32]) {
    let (mut exact, mut whole) = (0.0_f32, 0.0_f32);
    for width in widths {
        exact += *width;
        let end = exact.round();
        *width = end - whole;
        whole = end;
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Joined<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let count = self.children.len();
        let limits = limits.width(self.width).height(self.height);
        let hugs = limits.compression().height;
        let hair = |on: bool| if on { 1.0 } else { 0.0 };
        let lined = self.line.is_some();
        let (before, after) =
            (hair(lined && self.before), hair(lined && self.after));
        let lid = hair(lined && self.around);
        let between = hair(lined) * count.saturating_sub(1) as f32;
        let room = Size::new(
            (limits.max().width - before - after - between).max(0.0),
            (limits.max().height - 2.0 * lid).max(0.0),
        );
        let mut widths = if self.even && count > 0 {
            vec![room.width / count as f32; count]
        } else {
            // How wide each cell would like to be.
            let free = layout::Limits::with_compression(
                Size::ZERO,
                Size::new(f32::INFINITY, room.height),
                Size::new(true, hugs),
            );
            let natural: Vec<f32> = self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .map(|(child, tree)| {
                    let node =
                        child.as_widget_mut().layout(tree, renderer, &free);
                    node.size().width.ceil()
                })
                .collect();
            give_way(&natural, room.width)
        };
        on_pixels(&mut widths);
        let mut place = |height: f32, hugs: bool| -> Vec<layout::Node> {
            self.children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(&widths)
                .map(|((child, tree), width)| {
                    let limits = layout::Limits::with_compression(
                        Size::new(*width, 0.0),
                        Size::new(*width, height),
                        Size::new(false, hugs),
                    );
                    child.as_widget_mut().layout(tree, renderer, &limits)
                })
                .collect()
        };
        let highest = |nodes: &[layout::Node]| {
            let heights = nodes.iter().map(|node| node.size().height);
            heights.fold(0.0, f32::max)
        };
        let mut nodes = place(room.height, hugs);
        if hugs {
            // All cells are as high as the highest one, or as what has to be
            // filled.
            let least = limits.min().height - 2.0 * lid;
            nodes = place(highest(&nodes).max(least), false);
        }
        let height = highest(&nodes);
        let mut x = before;
        for (node, width) in nodes.iter_mut().zip(&widths) {
            node.move_to_mut(Point::new(x, lid));
            x += width + hair(lined);
        }
        let width = (x - hair(lined) * hair(count > 0)).max(before) + after;
        let size = limits.resolve(
            self.width,
            self.height,
            Size::new(width, height + 2.0 * lid),
        );
        layout::Node::with_children(size, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operate(&mut self.children, tree, layout, renderer, operation);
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
        update(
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
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        interaction(&self.children, tree, layout, cursor, viewport, renderer)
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
        draw(
            &self.children,
            tree,
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let Some(color) = self.line else { return };
        let bounds = layout.bounds();
        let last = self.children.len().saturating_sub(1);
        for (index, cell) in layout.children().enumerate() {
            let cell = cell.bounds();
            let line = |x: f32| Rectangle {
                x,
                width: 1.0,
                ..bounds
            };
            if index > 0 || self.before {
                quad(renderer, line(cell.x - 1.0), color);
            }
            if index == last && self.after {
                quad(renderer, line(cell.x + cell.width), color);
            }
        }
        if self.around {
            for side in [Side::Top, Side::Bottom] {
                quad(renderer, strip(bounds, side, 1.0), color);
            }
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

impl<'a, Message: 'a> From<Joined<'a, Message>> for Element<'a, Message> {
    fn from(joined: Joined<'a, Message>) -> Self {
        Self::new(joined)
    }
}

/// Short things one after the other, on as many lines as they need.
///
/// With `rest` the last one, such as an input, takes what is left of its line.
/// It moves to a line of its own when that is less than this many logical
/// pixels.
pub(crate) struct Flow<'a, Message> {
    pub children: Vec<Element<'a, Message>>,
    pub gap: f32,
    pub rest: Option<f32>,
}

/// Where things of some widths go: on which line, how far in and how wide.
fn in_lines(
    widths: &[f32],
    gap: f32,
    room: f32,
    rest: bool,
) -> Vec<(usize, f32, f32)> {
    let (mut line, mut x) = (0, 0.0);
    let last = widths.len().saturating_sub(1);
    widths
        .iter()
        .enumerate()
        .map(|(index, width)| {
            let width = width.min(room);
            if x > 0.0 && x + width > room {
                line += 1;
                x = 0.0;
            }
            let from = x;
            x += width + gap;
            let fills = rest && index == last;
            (line, from, if fills { room - from } else { width })
        })
        .collect()
}

impl<Message> Widget<Message, Theme, Renderer> for Flow<'_, Message> {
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
        let room = limits.max().width;
        let count = self.children.len();
        let least = self.rest.filter(|_| count > 0);
        let mut place = |index: usize, width: f32| {
            self.children[index].as_widget_mut().layout(
                &mut tree.children[index],
                renderer,
                &layout::Limits::new(
                    Size::ZERO,
                    Size::new(width, f32::INFINITY),
                ),
            )
        };
        let mut nodes: Vec<layout::Node> = Vec::with_capacity(count);
        let mut widths = Vec::with_capacity(count);
        for index in 0..count - usize::from(least.is_some()) {
            let node = place(index, room);
            widths.push(node.size().width);
            nodes.push(node);
        }
        widths.extend(least);
        let places = in_lines(&widths, self.gap, room, least.is_some());
        if let (Some(_), Some((_, _, width))) = (least, places.last()) {
            nodes.push(place(count - 1, *width));
        }

        let lines = places.last().map_or(0, |(line, _, _)| line + 1);
        let mut heights = vec![0.0_f32; lines];
        for (node, (line, _, _)) in nodes.iter().zip(&places) {
            heights[*line] = heights[*line].max(node.size().height);
        }
        let mut end = 0.0;
        let tops: Vec<f32> = heights
            .iter()
            .map(|height| {
                let top = end;
                end += height + self.gap;
                top
            })
            .collect();
        let nodes = nodes
            .into_iter()
            .zip(places)
            .map(|(node, (line, x, _))| {
                let down = (heights[line] - node.size().height) / 2.0;
                node.move_to(Point::new(x, (tops[line] + down).round()))
            })
            .collect();
        let size = Size::new(room, (end - self.gap).max(0.0));
        layout::Node::with_children(size, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operate(&mut self.children, tree, layout, renderer, operation);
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
        update(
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
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        interaction(&self.children, tree, layout, cursor, viewport, renderer)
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
        draw(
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

impl<'a, Message: 'a> From<Flow<'a, Message>> for Element<'a, Message> {
    fn from(flow: Flow<'a, Message>) -> Self {
        Self::new(flow)
    }
}

/// Takes the sizes that some things would like to have and the width there is,
/// and says where each goes. What gets no width is not there.
pub(crate) type Rule = fn(&Kit, &[Size], f32) -> Vec<Rectangle>;

/// Things whose places follow from how wide each would like to be and from
/// how much room there is.
pub(crate) struct Arranged<'a, Message> {
    pub kit: Kit,
    pub children: Vec<Element<'a, Message>>,
    pub rule: Rule,
    /// The first of the cells at the end. Lines in this color part them from
    /// each other and from what lies above them.
    pub cells: Option<(usize, Color)>,
}

impl<Message> Widget<Message, Theme, Renderer> for Arranged<'_, Message> {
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
        let room = limits.max().width;
        let count = self.children.len();
        let mut place = |index: usize, limits: &layout::Limits| {
            self.children[index].as_widget_mut().layout(
                &mut tree.children[index],
                renderer,
                limits,
            )
        };
        let free = layout::Limits::with_compression(
            Size::ZERO,
            Size::INFINITE,
            Size::new(true, true),
        );
        let mut sizes: Vec<Size> = (0..count)
            .map(|index| {
                let size = place(index, &free).size();
                Size::new(size.width.ceil(), size.height)
            })
            .collect();
        let mut places = (self.rule)(&self.kit, &sizes, room);
        // What gets less than it would like may need more lines for it.
        let mut taller = false;
        for (index, at) in places.iter().enumerate() {
            if at.width > 0.0 && at.width < sizes[index].width {
                let limits = layout::Limits::with_compression(
                    Size::ZERO,
                    Size::new(at.width, f32::INFINITY),
                    Size::new(false, true),
                );
                let height = place(index, &limits).size().height;
                taller |= height > sizes[index].height;
                sizes[index].height = sizes[index].height.max(height);
            }
        }
        if taller {
            places = (self.rule)(&self.kit, &sizes, room);
        }
        let nodes = places
            .iter()
            .enumerate()
            .map(|(index, at)| {
                if at.width <= 0.0 {
                    return layout::Node::new(Size::ZERO);
                }
                let least = Size::new(at.width, 0.0);
                let limits = layout::Limits::new(least, at.size());
                place(index, &limits).move_to(at.position())
            })
            .collect();
        let shown = places.iter().filter(|at| at.width > 0.0);
        let ends = shown.map(|at| at.y + at.height);
        let size = Size::new(room, ends.fold(0.0, f32::max));
        layout::Node::with_children(size, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operate(&mut self.children, tree, layout, renderer, operation);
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
        update(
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
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        interaction(&self.children, tree, layout, cursor, viewport, renderer)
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
        draw(
            &self.children,
            tree,
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let Some((first, color)) = self.cells else {
            return;
        };
        let whole = layout.bounds();
        for cell in layout.children().skip(first).map(|cell| cell.bounds()) {
            let line = if cell.x > whole.x {
                Rectangle {
                    x: cell.x - 1.0,
                    width: 1.0,
                    ..cell
                }
            } else if cell.y > whole.y {
                Rectangle {
                    y: cell.y - 1.0,
                    height: 1.0,
                    ..whole
                }
            } else {
                continue;
            };
            quad(renderer, line, color);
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
        overlays(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Arranged<'a, Message>> for Element<'a, Message> {
    fn from(arranged: Arranged<'a, Message>) -> Self {
        Self::new(arranged)
    }
}

/// Where actions go that share the room there is: on as many lines as they
/// need, each of them filled. Only one that is wider than the room gets
/// narrower.
pub(crate) fn lines(
    kit: &Kit,
    sizes: &[Size],
    room: f32,
    top: f32,
) -> Vec<Rectangle> {
    let height = kit.px(height::ACTIONS);
    let mut places = Vec::with_capacity(sizes.len());
    let mut y = top;
    let mut rest = sizes;
    while let Some((first, more)) = rest.split_first() {
        let mut widths = vec![first.width];
        let mut used = first.width;
        for one in more {
            // Equal parts of the room can add up to a little more than it.
            if used + 1.0 + one.width > room + 0.5 {
                break;
            }
            used += 1.0 + one.width;
            widths.push(one.width);
        }
        rest = &rest[widths.len()..];
        let share = (room - used) / widths.len() as f32;
        for width in &mut widths {
            *width += share;
        }
        on_pixels(&mut widths);
        let mut x = 0.0;
        for width in widths {
            let size = Size::new(width, height);
            places.push(Rectangle::new(Point::new(x, y), size));
            x += width + 1.0;
        }
        y += height + 1.0;
    }
    places
}

/// Puts one part of a page that scrolls above another, and lets the lower one
/// reach down to `height`, which is that of the view.
///
/// So its ground does not stop in the middle of the window when there is
/// little on the page.
pub fn reaching<'a, Message: 'a>(
    height: f32,
    upper: impl Into<Element<'a, Message>>,
    lower: impl Into<Element<'a, Message>>,
) -> Reaching<'a, Message> {
    Reaching {
        height,
        parts: [upper.into(), lower.into()],
    }
}

/// See [`reaching`].
pub struct Reaching<'a, Message> {
    height: f32,
    parts: [Element<'a, Message>; 2],
}

crate::opaque_debug!(Reaching);

impl<Message> Widget<Message, Theme, Renderer> for Reaching<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        self.parts.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.parts);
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
        let limits = limits.loose();
        let mut place = |index: usize, limits: &layout::Limits| {
            self.parts[index].as_widget_mut().layout(
                &mut tree.children[index],
                renderer,
                limits,
            )
        };
        let upper = place(0, &limits);
        let below = upper.size().height;
        let left = (self.height - below).max(0.0);
        let lower = place(1, &limits.min_height(left));
        let end = below + lower.size().height;
        layout::Node::with_children(
            Size::new(limits.max().width, end),
            vec![upper, lower.move_to(Point::new(0.0, below))],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operate(&mut self.parts, tree, layout, renderer, operation);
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
        update(
            &mut self.parts,
            tree,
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
        interaction(&self.parts, tree, layout, cursor, viewport, renderer)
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
        draw(
            &self.parts,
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
        overlays(
            &mut self.parts,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Reaching<'a, Message>> for Element<'a, Message> {
    fn from(page: Reaching<'a, Message>) -> Self {
        Self::new(page)
    }
}

/// Content that starts afresh whenever its key changes.
///
/// Iced hands the scroll position and the focus of a widget on to whatever
/// takes its place. That is right for the same page with new numbers and wrong
/// for another page.
pub fn keyed<'a, Message: 'a>(
    key: impl Into<String>,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(Keyed {
        key: key.into(),
        content: content.into(),
    })
}

struct Keyed<'a, Message> {
    key: String,
    content: Element<'a, Message>,
}

impl<Message> Widget<Message, Theme, Renderer> for Keyed<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<String>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(self.key.clone())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        let key = tree.state.downcast_mut::<String>();
        if *key == self.key {
            tree.diff_children(std::slice::from_ref(&self.content));
        } else {
            key.clone_from(&self.key);
            tree.children = vec![Tree::new(&self.content)];
        }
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
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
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
        self.content.as_widget_mut().update(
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

/// Whether a child was given a place. What suits another width has none, and
/// neither the pointer nor the keyboard may reach it.
fn is_there(layout: &Layout<'_>) -> bool {
    layout.bounds().width > 0.0
}

pub(crate) fn operate<Message>(
    children: &mut [Element<'_, Message>],
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
    operation: &mut dyn Operation,
) {
    operation.container(None, layout.bounds());
    operation.traverse(&mut |operation| {
        for ((child, tree), layout) in children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
            .filter(|(_, layout)| is_there(layout))
        {
            child
                .as_widget_mut()
                .operate(tree, layout, renderer, operation);
        }
    });
}

pub(crate) fn update<Message>(
    children: &mut [Element<'_, Message>],
    tree: &mut Tree,
    event: &Event,
    layout: Layout<'_>,
    cursor: mouse::Cursor,
    renderer: &Renderer,
    clipboard: &mut dyn Clipboard,
    shell: &mut Shell<'_, Message>,
    viewport: &Rectangle,
) {
    for ((child, tree), layout) in children
        .iter_mut()
        .zip(&mut tree.children)
        .zip(layout.children())
        .filter(|(_, layout)| is_there(layout))
    {
        child.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
    }
}

pub(crate) fn interaction<Message>(
    children: &[Element<'_, Message>],
    tree: &Tree,
    layout: Layout<'_>,
    cursor: mouse::Cursor,
    viewport: &Rectangle,
    renderer: &Renderer,
) -> mouse::Interaction {
    children
        .iter()
        .zip(&tree.children)
        .zip(layout.children())
        .filter(|(_, layout)| is_there(layout))
        .map(|((child, tree), layout)| {
            child
                .as_widget()
                .mouse_interaction(tree, layout, cursor, viewport, renderer)
        })
        .max()
        .unwrap_or_default()
}

pub(crate) fn draw<Message>(
    children: &[Element<'_, Message>],
    tree: &Tree,
    renderer: &mut Renderer,
    theme: &Theme,
    style: &renderer::Style,
    layout: Layout<'_>,
    cursor: mouse::Cursor,
    viewport: &Rectangle,
) {
    for ((child, tree), layout) in
        children.iter().zip(&tree.children).zip(layout.children())
    {
        if is_there(&layout) && layout.bounds().intersects(viewport) {
            child
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
        }
    }
}

pub(crate) fn overlays<'b, Message>(
    children: &'b mut [Element<'_, Message>],
    tree: &'b mut Tree,
    layout: Layout<'b>,
    renderer: &Renderer,
    viewport: &Rectangle,
    translation: Vector,
) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
    let open: Vec<_> = children
        .iter_mut()
        .zip(&mut tree.children)
        .zip(layout.children())
        .filter(|(_, layout)| is_there(layout))
        .filter_map(|((child, tree), layout)| {
            child.as_widget_mut().overlay(
                tree,
                layout,
                renderer,
                viewport,
                translation,
            )
        })
        .collect();
    (!open.is_empty()).then(|| overlay::Group::with_children(open).overlay())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_that_do_not_fit_give_way_from_the_widest() {
        assert_eq!(give_way(&[40.0, 60.0], 200.0), [40.0, 60.0]);
        // The short one keeps its word, the long ones share the rest.
        assert_eq!(give_way(&[40.0, 200.0, 120.0], 200.0), [40.0, 80.0, 80.0]);
        assert_eq!(give_way(&[50.0, 50.0], 0.0), [0.0, 0.0]);
        assert!(give_way(&[], 10.0).is_empty());
        let narrow = give_way(&[90.0, 33.0, 71.0, 12.0], 130.0);
        assert!((narrow.iter().sum::<f32>() - 130.0).abs() < 0.01);
    }

    #[test]
    fn an_input_after_some_words_takes_the_rest_of_a_line() {
        let widths = [46.0, 45.0, 43.0, 44.0];
        let last =
            |room, rest| *in_lines(&widths, 6.0, room, rest).last().unwrap();
        assert_eq!(last(210.0, true), (0, 152.0, 58.0));
        assert_eq!(last(210.0, false), (0, 152.0, 44.0));
        // Too little is left, so it gets a line of its own.
        assert_eq!(last(180.0, true), (1, 0.0, 180.0));
        // Nothing gets wider than there is room.
        let narrow = in_lines(&widths, 6.0, 40.0, true);
        assert!(narrow.iter().all(|(_, x, width)| x + width <= 40.0));
        assert_eq!(narrow.last().unwrap().0, 3);
        assert_eq!(in_lines(&[44.0], 6.0, 200.0, true), [(0, 0.0, 200.0)]);
    }

    #[test]
    fn whole_pixels_leave_no_gap_between_cells() {
        let mut widths = [33.34, 33.33, 33.33];
        on_pixels(&mut widths);
        assert_eq!(widths.iter().sum::<f32>(), 100.0);
        assert!(widths.iter().all(|width| width.fract() == 0.0));
    }
}
