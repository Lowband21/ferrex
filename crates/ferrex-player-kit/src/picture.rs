//! Pictures: covers and portraits with their round corners, stills that carry
//! words, the frame of a chosen one, and the bare signs that lie on them.

use crate::color::veil;
use crate::label::{Line, draw_icon, label};
use crate::mesh::Shape;
use crate::paint::{self, Mark, Paint, Side};
use crate::surface::surface;
use crate::tokens::{Ink, Kit, Type, space, tone};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, overlay,
    renderer,
};
use iced::border::Radius;
use iced::font::Weight;
use iced::widget::image::Handle;
use iced::{
    Background, Color, ContentFit, Element, Event, Length, Point, Radians,
    Rectangle, Renderer, Size, Theme, Vector, gradient,
};
use lucide_icons::Icon;
use std::f32::consts::PI;

/// How round the corners of a picture are.
///
/// Pictures of titles and people are round, and nothing else is: posters, the
/// wide cards and stills that stand for a title in the same lists, and
/// portraits. A corner has the same share of its picture in every size. On a
/// small one it would soon look like a fault instead of a corner, so it stays
/// large enough to be seen.
pub fn corner(picture: Size) -> f32 {
    /// On a poster of the usual width.
    const CORNER: f32 = 6.0;
    const WIDTH: f32 = 200.0;
    const LEAST: f32 = 3.0;
    (picture.width.min(picture.height) * CORNER / WIDTH).max(LEAST)
}

/// The corners of a picture in the order in which Iced takes them, for one
/// whose corners are not all alike. Iced gives each radius of a picture to the
/// corner diagonally across. On a surface it gives them to the right ones.
pub fn corners(round: Radius) -> Radius {
    Radius {
        top_left: round.bottom_right,
        top_right: round.bottom_left,
        bottom_right: round.top_left,
        bottom_left: round.top_right,
    }
}

/// A cover that fills its place, or an empty one with a few words when there
/// is no picture.
pub fn artwork<'a, Message: 'a>(
    kit: &Kit,
    picture: Option<Handle>,
    words: &'a str,
    size: Size,
) -> Element<'a, Message> {
    let corner = corner(size);
    let content: Element<'a, Message> = match picture {
        Some(picture) => iced::widget::image(picture)
            .content_fit(ContentFit::Cover)
            .width(Length::Fill)
            .height(Length::Fill)
            .border_radius(corner)
            .into(),
        None => surface(
            Paint::none(),
            label(kit, words).size(Type::Small).ink(Ink::Dim),
        )
        .fill()
        .center()
        .into(),
    };
    surface(Paint::well().round(corner), content)
        .width(size.width)
        .height(size.height)
        .into()
}

/// A still that darkens towards the bottom, where some words lie on it.
pub fn backdrop<'a, Message: 'a>(
    kit: &Kit,
    picture: Option<Handle>,
    content: impl Into<Element<'a, Message>>,
) -> Backdrop<'a, Message> {
    let picture: Element<'a, Message> = match picture {
        Some(picture) => iced::widget::image(picture)
            .content_fit(ContentFit::Cover)
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
        None => surface(Paint::well(), iced::widget::Space::new())
            .fill()
            .into(),
    };
    Backdrop {
        kit: *kit,
        children: [picture, content.into()],
        height: Length::Fill,
        onto: None,
        progress: None,
    }
}

/// See [`backdrop`].
pub struct Backdrop<'a, Message> {
    kit: Kit,
    children: [Element<'a, Message>; 2],
    height: Length,
    onto: Option<Color>,
    progress: Option<f32>,
}

crate::opaque_debug!(Backdrop);

impl<Message> Backdrop<'_, Message> {
    /// Its height. By default it takes all the room there is.
    #[must_use]
    pub fn height(self, height: impl Into<Length>) -> Self {
        Self {
            height: height.into(),
            ..self
        }
    }

    /// Fades completely into the surface below it, for the head of a panel.
    #[must_use]
    pub fn onto(self, surface: Color) -> Self {
        Self {
            onto: Some(surface),
            ..self
        }
    }

    /// Shows how far a film has come, from 0 to 1, along the lower edge.
    #[must_use]
    pub fn progress(self, share: f32) -> Self {
        Self {
            progress: Some(share),
            ..self
        }
    }

    /// How much of the picture is covered, from the top (0) to the bottom (1).
    fn cover(&self, down: f32) -> f32 {
        if self.onto.is_some() {
            return 0.1 + 0.9 * down;
        }
        // Bright at the top, half dark where the words begin.
        if down < 0.45 {
            0.12 + (0.55 - 0.12) * down / 0.45
        } else {
            0.55 + (0.97 - 0.55) * (down - 0.45) / 0.55
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Backdrop<'_, Message> {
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
        let size = limits.width(Length::Fill).height(self.height).resolve(
            Length::Fill,
            self.height,
            Size::ZERO,
        );
        let limits = layout::Limits::new(Size::ZERO, size);
        let mut place = |index: usize| {
            self.children[index].as_widget_mut().layout(
                &mut tree.children[index],
                renderer,
                &limits,
            )
        };
        let picture = place(0);
        let words = place(1);
        let down = (size.height - words.size().height).max(0.0);
        layout::Node::with_children(
            size,
            vec![picture, words.move_to(Point::new(0.0, down))],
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
        let bounds = layout.bounds();
        let Some(visible) = bounds.intersection(viewport) else {
            return;
        };
        let draw = |index: usize, renderer: &mut Renderer| {
            self.children[index].as_widget().draw(
                &tree.children[index],
                renderer,
                theme,
                style,
                layout.child(index),
                cursor,
                &visible,
            );
        };
        renderer.with_layer(visible, |renderer| draw(0, renderer));
        renderer.with_layer(visible, |renderer| {
            let dark = self.onto.unwrap_or(tone::WELL);
            // A picture is brighter than any surface, and the veil has to
            // look right on it.
            let picture = Color::from_rgb8(110, 110, 110);
            let mut fade = gradient::Linear::new(Radians(PI));
            for stop in 0..8_u8 {
                let down = f32::from(stop) / 7.0;
                let color = veil(picture, dark, self.cover(down));
                fade = fade.add_stop(down, color);
            }
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    snap: true,
                    ..renderer::Quad::default()
                },
                Background::from(fade),
            );
            if let Some(share) = self.progress {
                let line = self.kit.px(4.0);
                let mark = Mark::new(Side::Bottom, line, self.kit.mark())
                    .track(tone::HOVER)
                    .share(share);
                Paint::none().progress(Some(mark)).draw(renderer, bounds);
            }
            draw(1, renderer);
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

impl<'a, Message: 'a> From<Backdrop<'a, Message>> for Element<'a, Message> {
    fn from(backdrop: Backdrop<'a, Message>) -> Self {
        Self::new(backdrop)
    }
}

/// Marks a card that is chosen with a frame above everything on it.
///
/// The frame takes no room, and the card keeps its state and the keyboard
/// when it is chosen and let go. It follows the [`corner`] of a cover, and
/// everything else has none. Say it in words as well, because a color alone
/// does not reach everybody.
pub fn framed<'a, Message: 'a>(
    kit: &Kit,
    chosen: bool,
    corner: f32,
    card: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let card = card.into();
    if chosen {
        Element::new(Framed {
            kit: *kit,
            corner,
            card,
        })
    } else {
        card
    }
}

/// It has no state of its own. In the tree there is only the card.
struct Framed<'a, Message> {
    kit: Kit,
    corner: f32,
    card: Element<'a, Message>,
}

impl<Message> Widget<Message, Theme, Renderer> for Framed<'_, Message> {
    fn tag(&self) -> tree::Tag {
        self.card.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.card.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.card.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.card.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.card.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.card.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.card.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let card = self.card.as_widget_mut();
        card.operate(tree, layout, renderer, operation);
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
        self.card.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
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
        let card = self.card.as_widget();
        card.mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        let card = self.card.as_widget();
        card.draw(tree, renderer, theme, style, layout, cursor, viewport);
        let bounds = layout.bounds();
        if let Some(visible) = bounds.intersection(viewport) {
            // Pictures lie above the lines of their own layer.
            renderer.with_layer(visible, |renderer| {
                let (width, color) = (self.kit.px(3.0), self.kit.mark());
                let corner = self.corner;
                paint::outline_round(renderer, bounds, width, color, corner);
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
        let card = self.card.as_widget_mut();
        card.overlay(tree, layout, renderer, viewport, translation)
    }
}

/// A bare sign on a picture, such as the one that plays it.
///
/// It has neither a plate nor a line, only a soft shadow that follows it and
/// that nobody sees on a dark picture. Under the pointer it turns to the
/// accent. [`Icon::Play`] is filled as on a poster and turns to copper,
/// because playing is the leading action.
///
/// It is the content of a button without a look of its own, and fills all
/// that can be pressed. `name` says what it does in words.
pub fn on_picture(kit: &Kit, icon: Icon, name: impl Into<String>) -> OnPicture {
    OnPicture {
        kit: *kit,
        icon,
        name: name.into(),
        whole: false,
    }
}

/// See [`on_picture`].
#[derive(Debug, Clone)]
pub struct OnPicture {
    kit: Kit,
    icon: Icon,
    name: String,
    whole: bool,
}

/// The side of a sign, in units.
const SIGN: f32 = 18.0;

impl OnPicture {
    /// The whole picture can be pressed. The sign lies in its lower right
    /// corner, with its name beside it when there is room.
    #[must_use]
    pub fn whole(self) -> Self {
        Self {
            whole: true,
            ..self
        }
    }

    fn plays(&self) -> bool {
        matches!(self.icon, Icon::Play)
    }

    /// The square around the sign, as large as a finger needs. Its shadow
    /// ends inside of it, or an edge of the square would show.
    fn side(&self) -> f32 {
        self.kit.px(if self.plays() { 56.0 } else { 44.0 })
    }

    /// Where the middle of the sign is, and where its name begins.
    fn place(&self, bounds: Rectangle, name: Size) -> (Point, Option<Point>) {
        if !self.whole {
            return (bounds.center(), None);
        }
        let px = |units: f32| self.kit.px(units);
        let (edge, side) = (px(space::EDGE), px(SIGN));
        let right = bounds.x + bounds.width - edge;
        let middle = bounds.y + bounds.height - edge - side / 2.0;
        let begins = right - name.width;
        let sign = begins - px(space::SMALL) - side / 2.0;
        if sign - side / 2.0 < bounds.x + edge {
            return (Point::new(right - side / 2.0, middle), None);
        }
        let name = Point::new(begins, middle - name.height / 2.0);
        (Point::new(sign, middle), Some(name))
    }

    /// The triangle of a poster, with three equal sides around a point.
    fn draw_play(
        &self,
        renderer: &mut Renderer,
        middle: Point,
        pointed: bool,
        clip: Rectangle,
    ) {
        let units = |units: f32| units * self.kit.scale();
        // On a white picture only the shadow sets a sign apart. The colors
        // under the pointer are darker than white and need more of it.
        let (ink, shadow) = if pointed {
            (Ink::Lead, 0.97)
        } else {
            (Ink::Text, 0.86)
        };
        let reach = units(11.0);
        let corners = [(-0.5, -0.866), (-0.5, 0.866), (1.0, 0.0)]
            .map(|(x, y)| middle + Vector::new(x, y) * reach);
        let ends = (units(2.0), self.side() / 2.0 - reach);
        let mut shape = Shape::default();
        shape.shadow(&corners, ends, Color::BLACK.scale_alpha(shadow));
        shape.fill(&corners, self.kit.ink(ink));
        shape.draw(renderer, clip);
    }

    /// A sign of the icon font and its name.
    fn draw_sign(
        &self,
        renderer: &mut Renderer,
        (middle, name): (Point, Option<Point>),
        line: &Line,
        pointed: bool,
        clip: Rectangle,
    ) {
        let units = |units: f32| units * self.kit.scale();
        let (ink, [near, far, wide]) = if pointed {
            (Ink::Live, [0.9, 0.8, 0.88])
        } else {
            (Ink::Text, [0.65, 0.55, 0.6])
        };
        let end = name
            .map_or(middle.x, |name| name.x + line.size().width - units(4.0));
        let way = [middle, Point::new(end, middle.y)];
        let ends = (units(6.0), self.side() / 2.0);
        let mut shape = Shape::default();
        shape.shadow(&way, ends, Color::BLACK.scale_alpha(wide));
        shape.draw(renderer, clip);

        let side = self.kit.px(SIGN);
        let corner = middle - Vector::new(side, side) * 0.5;
        let sign = Rectangle::new(corner, Size::new(side, side));
        let mut letters = |beside: Vector, color: Color| {
            draw_icon(renderer, self.icon, sign + beside, side, color, clip);
            if let Some(name) = name {
                line.draw(renderer, name + beside, color, clip);
            }
        };
        // Copies right beside the letters and on a circle around those are a
        // shadow that follows every stroke. The wide one below them makes it
        // soft. More copies would cost more and look the same.
        let circles = [(1.0, 1.0, near), (2.0, 1.5, far)];
        for (straight, slant, strength) in circles {
            let color = Color::BLACK.scale_alpha(strength);
            // Letters only lie on whole pixels.
            let (a, b) = (self.kit.px(straight), self.kit.px(slant));
            for (x, y) in [(a, 0.0), (b, b), (0.0, a), (-b, b)] {
                letters(Vector::new(x, y), color);
                letters(Vector::new(-x, -y), color);
            }
        }
        letters(Vector::ZERO, self.kit.ink(ink));
    }
}

impl<Message> Widget<Message, Theme, Renderer> for OnPicture {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Line>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Line::default())
    }

    fn size(&self) -> Size<Length> {
        let side = if self.whole {
            Length::Fill
        } else {
            Length::Shrink
        };
        Size::new(side, side)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        if self.whole {
            let line = tree.state.downcast_mut::<Line>();
            line.write(&self.kit, &self.name, Type::Body, Weight::Medium);
            return layout::atomic(limits, Length::Fill, Length::Fill);
        }
        let side = self.side();
        layout::atomic(&limits.loose(), side, side)
    }

    fn operate(
        &mut self,
        _tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.text(None, layout.bounds(), &self.name);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if bounds.intersection(viewport).is_none() {
            return;
        }
        let pointed = cursor.is_over(bounds);
        let line = tree.state.downcast_ref::<Line>();
        let place = self.place(bounds, line.size());
        if self.plays() {
            self.draw_play(renderer, place.0, pointed, *viewport);
        } else {
            self.draw_sign(renderer, place, line, pointed, *viewport);
        }
    }
}

impl<'a, Message: 'a> From<OnPicture> for Element<'a, Message> {
    fn from(sign: OnPicture) -> Self {
        Self::new(sign)
    }
}
