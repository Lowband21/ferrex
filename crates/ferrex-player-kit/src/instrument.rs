//! Instruments: small drawings of what the server does, in one hue.
//!
//! Each shows its current value in words beside it, so the drawing never
//! carries anything alone, and names what lies under the pointer.

use crate::color::veil;
use crate::label::{Line, label};
use crate::mesh::Shape;
use crate::paint::{self, Mark, Paint, Side, quad};
use crate::surface::surface;
use crate::tokens::{Ink, Kit, Shade, Type, space, tone};
use iced::advanced::text::IntoFragment;
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, renderer,
};
use iced::font::Weight;
use iced::widget::{Column, Row, Space, row};
use iced::{
    Alignment, Color, Element, Event, Length, Point, Rectangle, Renderer, Size,
    Theme, Vector,
};
use std::borrow::Cow;

/// Words for one sample of a [`trace`].
type Readout<'a> = Box<dyn Fn(usize) -> String + 'a>;

/// A line over time with its area, from samples between 0 and 1.
///
/// It fills its width. With [`Trace::readout`] the pointer names a sample.
pub fn trace<'a>(kit: &Kit, samples: &'a [f32]) -> Trace<'a> {
    Trace {
        kit: *kit,
        samples,
        height: Length::Fixed(kit.px(26.0)),
        readout: None,
    }
}

/// See [`trace`].
pub struct Trace<'a> {
    kit: Kit,
    samples: &'a [f32],
    height: Length,
    readout: Option<Readout<'a>>,
}

impl std::fmt::Debug for Trace<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Trace")
            .field("samples", &self.samples.len())
            .finish_non_exhaustive()
    }
}

impl<'a> Trace<'a> {
    /// Its height.
    #[must_use]
    pub fn height(self, height: impl Into<Length>) -> Self {
        Self {
            height: height.into(),
            ..self
        }
    }

    /// Says in words what a sample is, such as "22% at 19:52". The words
    /// appear beside the pointer.
    #[must_use]
    pub fn readout(self, words: impl Fn(usize) -> String + 'a) -> Self {
        Self {
            readout: Some(Box::new(words)),
            ..self
        }
    }

    /// Where the samples lie in the drawing.
    fn points(&self, bounds: Rectangle) -> Vec<Point> {
        let last = self.samples.len().saturating_sub(1).max(1) as f32;
        // The line keeps its thickness at the upper and lower edge.
        let (above, below) = (2.0, 2.0);
        let room = (bounds.height - above - below).max(0.0);
        self.samples
            .iter()
            .enumerate()
            .map(|(index, sample)| {
                let sample = if sample.is_finite() {
                    sample.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                Point::new(
                    bounds.x + bounds.width * index as f32 / last,
                    bounds.y + above + room * (1.0 - sample),
                )
            })
            .collect()
    }

    /// The sample nearest to a place in the drawing.
    fn nearest(&self, bounds: Rectangle, x: f32) -> Option<usize> {
        let last = self.samples.len().checked_sub(1)?;
        let share = (x - bounds.x) / bounds.width.max(1.0);
        Some((share.clamp(0.0, 1.0) * last as f32).round() as usize)
    }
}

/// What the pointer is on, and the words for it.
#[derive(Default)]
struct Pointed {
    at: Option<usize>,
    words: Line,
}

impl Pointed {
    fn point<Message>(
        &mut self,
        kit: &Kit,
        at: Option<(usize, String)>,
        shell: &mut Shell<'_, Message>,
    ) {
        let index = at.as_ref().map(|(index, _)| *index);
        if let Some((_, words)) = &at {
            if self.words.write(kit, words, Type::Small, Weight::Medium) {
                shell.request_redraw();
            }
        }
        if self.at != index {
            self.at = index;
            shell.request_redraw();
        }
    }

    /// Draws the words in a small box that stays inside `room`.
    fn draw(
        &self,
        renderer: &mut Renderer,
        kit: &Kit,
        anchor: Point,
        room: Rectangle,
    ) {
        let padding = kit.pad(3.0, 8.0);
        let size = self.words.size().expand(padding);
        let x = (anchor.x - size.width / 2.0)
            .min(room.x + room.width - size.width)
            .max(room.x)
            .round();
        let above = anchor.y - size.height - kit.px(6.0);
        let y = if above < room.y {
            anchor.y + kit.px(8.0)
        } else {
            above
        }
        .round();
        let bounds = Rectangle::new(Point::new(x, y), size);
        renderer.with_layer(bounds.expand(kit.px(24.0)), |renderer| {
            paint::float(renderer, bounds, kit.px(6.0));
            quad(renderer, bounds, tone::RAISED);
            paint::outline(renderer, bounds, 1.0, tone::SEAM_STRONG);
            let at = bounds.position() + Vector::new(padding.left, padding.top);
            self.words.draw(renderer, at, kit.ink(Ink::Text), bounds);
        });
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Trace<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Pointed>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Pointed::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, self.height)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, self.height)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        _event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let Some(readout) = &self.readout else { return };
        let bounds = layout.bounds();
        let at = cursor
            .position_over(bounds)
            .filter(|at| viewport.contains(*at))
            .and_then(|at| self.nearest(bounds, at.x))
            .map(|index| (index, readout(index)));
        let pointed = tree.state.downcast_mut::<Pointed>();
        pointed.point(&self.kit, at, shell);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = paint::whole(layout.bounds());
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let kit = &self.kit;
        let color = kit.mark();
        let points = self.points(bounds);
        let mut shape = Shape::default();
        shape.area(
            &points,
            bounds.y + bounds.height,
            veil(tone::PANEL, color, 0.16),
        );
        shape.line(&points, 1.6 * kit.scale().sqrt(), color);
        shape.draw(renderer, clip);

        let pointed = tree.state.downcast_ref::<Pointed>();
        let Some(point) = pointed.at.and_then(|at| points.get(at)) else {
            return;
        };
        renderer.with_layer(*viewport, |renderer| {
            let line = Rectangle {
                x: point.x.round(),
                width: 1.0,
                ..bounds
            };
            quad(renderer, line, kit.ink(Ink::Dim));
            let side = kit.px(6.0);
            let dot = Rectangle::new(
                Point::new(point.x - side / 2.0, point.y - side / 2.0),
                Size::new(side, side),
            );
            quad(renderer, dot.expand(1.0), tone::PANEL);
            quad(renderer, dot, color);
            pointed.draw(renderer, kit, *point, *viewport);
        });
    }
}

impl<'a, Message: 'a> From<Trace<'a>> for Element<'a, Message> {
    fn from(trace: Trace<'a>) -> Self {
        Self::new(trace)
    }
}

/// A row with a name, a [`trace`] and the current value.
pub fn lane<'a, Message: 'a>(
    kit: &Kit,
    name: impl IntoFragment<'a>,
    trace: Trace<'a>,
    value: impl IntoFragment<'a>,
) -> Element<'a, Message> {
    let line = row![
        label(kit, name)
            .size(Type::Small)
            .ink(Ink::Soft)
            .width(kit.px(84.0)),
        trace,
        label(kit, value)
            .size(Type::Small)
            .ink(Ink::Text)
            .strong()
            .right()
            .width(kit.px(82.0)),
    ]
    .spacing(kit.px(space::GAP))
    .align_y(Alignment::Center);
    surface(Paint::none(), line)
        .padding(kit.pad(0.0, space::EDGE))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(Alignment::Center)
        .edge(Side::Top, tone::SEAM)
        .into()
}

/// What a block on a [`ribbon`] says about its job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It ran and ended well.
    Done,
    /// It is running.
    Running,
    /// It failed. The block reaches over the whole height of its lane, so
    /// that it stands out without its color too.
    Failed,
}

/// A job on a [`ribbon`]. Times are shares of the whole ribbon.
#[derive(Debug, Clone)]
pub struct Block<'a> {
    /// When it began, from 0 to 1.
    pub start: f32,
    /// How long it took, as a share of the ribbon.
    pub length: f32,
    /// How it went.
    pub outcome: Outcome,
    /// What the pointer says about it, such as "Films, 03:12 to 03:20".
    pub words: Cow<'a, str>,
}

/// Lanes of blocks over a day, with the times below.
pub fn ribbon<'a, Message: 'a>(
    kit: &Kit,
    lanes: impl IntoIterator<Item = (&'a str, Vec<Block<'a>>)>,
    times: &[&'a str],
) -> Element<'a, Message> {
    let name = kit.px(84.0);
    let gap = kit.px(space::GAP);
    let lanes = lanes.into_iter().map(|(title, blocks)| {
        row![
            label(kit, title)
                .size(Type::Small)
                .ink(Ink::Soft)
                .width(name),
            Lane { kit: *kit, blocks },
        ]
        .spacing(gap)
        .align_y(Alignment::Center)
        .into()
    });
    let last = times.len().saturating_sub(1);
    let axis = times.iter().enumerate().map(|(index, time)| {
        let time = label(kit, *time).size(Type::Fine).ink(Ink::Dim).fill();
        match index {
            0 => time.into(),
            _ if index == last => time.right().into(),
            _ => time.center().into(),
        }
    });
    // The first and the last time lie at the ends and take half the room of
    // the others, which puts every other time on its own place.
    let axis = Row::with_children(axis.enumerate().map(
        |(index, time): (usize, Element<'a, Message>)| {
            let share = if index == 0 || index == last { 1 } else { 2 };
            surface(Paint::none(), time)
                .width(Length::FillPortion(share))
                .into()
        },
    ));
    let axis = row![Space::new().width(name + gap), axis].width(Length::Fill);
    surface(
        Paint::none(),
        Column::with_children(lanes).push(axis).spacing(kit.px(5.0)),
    )
    .padding(kit.pad(10.0, space::EDGE))
    .width(Length::Fill)
    .into()
}

/// One lane of a ribbon.
struct Lane<'a> {
    kit: Kit,
    blocks: Vec<Block<'a>>,
}

impl Lane<'_> {
    fn place(&self, block: &Block<'_>, bounds: Rectangle) -> Rectangle {
        let share = |value: f32| {
            if value.is_finite() {
                value.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        let start = share(block.start);
        let end = share(block.start + block.length.max(0.0));
        let from = (bounds.width * start).round();
        // The shortest job is still visible, also at the very end.
        let width = (bounds.width * (end - start)).max(self.kit.px(2.0));
        let from = from.min(bounds.width - width).max(0.0);
        let inset = match block.outcome {
            Outcome::Failed => 0.0,
            _ => self.kit.px(3.0),
        };
        Rectangle {
            x: bounds.x + from,
            y: bounds.y + inset,
            width,
            height: bounds.height - 2.0 * inset,
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Lane<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Pointed>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Pointed::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, self.kit.px(20.0))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        _event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        // Blocks can be two pixels wide, so the nearest one within reach
        // counts.
        let reach = self.kit.px(6.0);
        let at = cursor
            .position_over(bounds)
            .filter(|at| viewport.contains(*at))
            .and_then(|at| {
                self.blocks
                    .iter()
                    .enumerate()
                    .map(|(index, block)| {
                        let place = self.place(block, bounds);
                        let away = (place.x - at.x)
                            .max(at.x - place.x - place.width)
                            .max(0.0);
                        (index, away)
                    })
                    .filter(|(_, away)| *away <= reach)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
            })
            .map(|(index, _)| {
                (index, self.blocks[index].words.clone().into_owned())
            });
        let pointed = tree.state.downcast_mut::<Pointed>();
        pointed.point(&self.kit, at, shell);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let kit = &self.kit;
        let bounds = paint::whole(layout.bounds());
        let pointed = tree.state.downcast_ref::<Pointed>();
        Paint::well().draw(renderer, bounds);
        for (index, block) in self.blocks.iter().enumerate() {
            let color = match block.outcome {
                Outcome::Done => kit.shade(Shade::Quiet),
                Outcome::Running => kit.mark(),
                Outcome::Failed => kit.ink(Ink::Attention),
            };
            let color = if pointed.at == Some(index) {
                crate::color::mix(color, Color::WHITE, 0.3)
            } else {
                color
            };
            quad(renderer, self.place(block, bounds), color);
        }
        if let Some(block) = pointed.at.and_then(|at| self.blocks.get(at)) {
            let place = self.place(block, bounds);
            let anchor = Point::new(place.center_x(), bounds.y);
            pointed.draw(renderer, kit, anchor, *viewport);
        }
    }
}

impl<'a, Message: 'a> From<Lane<'a>> for Element<'a, Message> {
    fn from(lane: Lane<'a>) -> Self {
        Self::new(lane)
    }
}

/// A part of a whole, for [`capacity`].
#[derive(Debug, Clone)]
pub struct Part<'a> {
    /// What it is.
    pub name: Cow<'a, str>,
    /// How much it is, in words, such as "5.1 TB".
    pub words: Cow<'a, str>,
    /// How much it is, in any unit.
    pub amount: f32,
    /// Whether nobody uses it.
    pub free: bool,
}

impl<'a> Part<'a> {
    /// A part that is in use.
    pub fn used(
        name: impl IntoFragment<'a>,
        words: impl IntoFragment<'a>,
        amount: f32,
    ) -> Self {
        Self {
            name: name.into_fragment(),
            words: words.into_fragment(),
            amount,
            free: false,
        }
    }

    /// A part that is free.
    pub fn free(
        name: impl IntoFragment<'a>,
        words: impl IntoFragment<'a>,
        amount: f32,
    ) -> Self {
        Self {
            free: true,
            ..Self::used(name, words, amount)
        }
    }
}

/// What a room is filled with, as blocks beside each other. A block names
/// itself where its name fits. Put a [`legend`] below when some do not.
///
/// Give the largest part first. Parts after the fifth look alike, so sum them
/// up before.
pub fn capacity<'a>(kit: &Kit, parts: Vec<Part<'a>>) -> Capacity<'a> {
    Capacity {
        kit: *kit,
        parts,
        height: Length::Fixed(kit.px(92.0)),
        named: false,
    }
}

/// See [`capacity`].
#[derive(Debug, Clone)]
pub struct Capacity<'a> {
    kit: Kit,
    parts: Vec<Part<'a>>,
    height: Length,
    named: bool,
}

impl Capacity<'_> {
    /// Its height.
    #[must_use]
    pub fn height(self, height: impl Into<Length>) -> Self {
        Self {
            height: height.into(),
            ..self
        }
    }

    /// Writes the name and the amount of a part on its block, if they fit.
    #[must_use]
    pub fn named(self) -> Self {
        Self {
            named: true,
            ..self
        }
    }

    /// The blocks from left to right. Together with their gaps they fill the
    /// width exactly.
    fn blocks(&self, bounds: Rectangle) -> Vec<Rectangle> {
        let gap = self.kit.px(3.0);
        let count = self.parts.len() as f32;
        let amount = |part: &Part<'_>| {
            if part.amount.is_finite() {
                part.amount.max(0.0)
            } else {
                0.0
            }
        };
        let sum: f32 = self.parts.iter().map(amount).sum();
        let room = (bounds.width - gap * (count - 1.0).max(0.0)).max(0.0);
        let mut widths: Vec<f32> = self
            .parts
            .iter()
            .map(|part| {
                let share = if sum > 0.0 {
                    amount(part) / sum
                } else {
                    1.0 / count.max(1.0)
                };
                // Even the smallest part can be seen and pointed at.
                (room * share).max(self.kit.px(4.0))
            })
            .collect();
        let over = widths.iter().sum::<f32>() - room;
        if over > 0.0
            && let Some(widest) =
                widths.iter_mut().max_by(|a, b| a.total_cmp(b))
        {
            *widest = (*widest - over).max(0.0);
        }
        crate::arrange::on_pixels(&mut widths);
        let mut x = bounds.x;
        widths
            .into_iter()
            .map(|width| {
                let block = Rectangle { x, width, ..bounds };
                x += width + gap;
                block
            })
            .collect()
    }

    fn color(&self, index: usize) -> Color {
        if self.named && !self.parts[index].free {
            // A part that carries its name needs no tone of its own. This one
            // is dark enough for light words.
            return self.kit.shade(Shade::Deep);
        }
        part_color(&self.kit, &self.parts, index)
    }
}

/// The color of a part. It depends on its place among the used parts only, so
/// the legend finds the same one.
fn part_color(kit: &Kit, parts: &[Part<'_>], index: usize) -> Color {
    if parts[index].free {
        return tone::TRACK;
    }
    let used = parts[..index].iter().filter(|part| !part.free).count();
    let last = Shade::PARTS.len() - 1;
    kit.shade(Shade::PARTS[used.min(last)])
}

#[derive(Default)]
struct CapacityState {
    pointed: Pointed,
    names: Vec<[Line; 2]>,
}

impl<Message> Widget<Message, Theme, Renderer> for Capacity<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<CapacityState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(CapacityState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, self.height)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<CapacityState>();
        if self.named {
            state.names.resize_with(self.parts.len(), Default::default);
            for (lines, part) in state.names.iter_mut().zip(&self.parts) {
                let [name, words] = lines;
                let (kit, small) = (&self.kit, Type::Small);
                name.write(kit, &part.name, small, Weight::Semibold);
                words.write(kit, &part.words, small, Weight::Normal);
            }
        }
        layout::atomic(limits, Length::Fill, self.height)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        _event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let at = cursor
            .position_over(bounds)
            .filter(|at| viewport.contains(*at))
            .and_then(|at| {
                let gap = self.kit.px(3.0);
                self.blocks(bounds).iter().position(|block| {
                    at.x >= block.x && at.x < block.x + block.width + gap
                })
            })
            .map(|index| {
                let Part { name, words, .. } = &self.parts[index];
                let words = if name.is_empty() {
                    words.clone().into_owned()
                } else {
                    format!("{name}: {words}")
                };
                (index, words)
            });
        let state = tree.state.downcast_mut::<CapacityState>();
        state.pointed.point(&self.kit, at, shell);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let kit = &self.kit;
        let bounds = paint::whole(layout.bounds());
        let state = tree.state.downcast_ref::<CapacityState>();
        let blocks = self.blocks(bounds);
        for (index, block) in blocks.iter().enumerate() {
            let part = &self.parts[index];
            let color = self.color(index);
            if part.free {
                let hollow = Paint {
                    sunk: true,
                    ..Paint::fill(color)
                };
                hollow.draw(renderer, *block);
            } else {
                quad(renderer, *block, color);
            }
            if state.pointed.at == Some(index) {
                paint::outline(
                    renderer,
                    *block,
                    kit.px(1.0),
                    kit.ink(Ink::Text),
                );
            }
            let Some([name, words]) = state.names.get(index) else {
                continue;
            };
            let padding = kit.pad(10.0, 12.0);
            let room = block.shrink(padding);
            let fits = |text: &Line| text.size().width <= room.width;
            // Dark words on a light block and the other way around.
            let dark = color.relative_luminance() > 0.2;
            let (first, second) = if dark {
                (tone::CANVAS, tone::CANVAS)
            } else {
                (kit.ink(Ink::Text), kit.ink(Ink::Soft))
            };
            let mut y = room.y;
            for (text, ink) in [(name, first), (words, second)] {
                let height = text.size().height;
                if !fits(text) || y + height > room.y + room.height {
                    break;
                }
                let at = Point::new(room.x, y);
                text.draw(renderer, at, ink, *viewport);
                y += height;
            }
        }
        if let Some(block) = state.pointed.at.and_then(|at| blocks.get(at)) {
            let anchor = Point::new(block.center_x(), bounds.y);
            state.pointed.draw(renderer, kit, anchor, *viewport);
        }
    }
}

impl<'a, Message: 'a> From<Capacity<'a>> for Element<'a, Message> {
    fn from(capacity: Capacity<'a>) -> Self {
        Self::new(capacity)
    }
}

/// The names and amounts of the parts of a [`capacity`], each beside a square
/// in the color of its block.
pub fn legend<'a, Message: 'a>(
    kit: &Kit,
    parts: &[Part<'a>],
) -> Element<'a, Message> {
    let entries = (0..parts.len()).map(|index| {
        let part = &parts[index];
        let side = kit.px(9.0);
        let square =
            surface(Paint::fill(part_color(kit, parts, index)), Space::new())
                .width(side)
                .height(side);
        let square = if part.free {
            square.outline(tone::SEAM_STRONG)
        } else {
            square
        };
        row![
            square,
            label(kit, part.name.clone())
                .size(Type::Small)
                .ink(Ink::Text),
            label(kit, part.words.clone())
                .size(Type::Small)
                .ink(Ink::Dim),
        ]
        .spacing(kit.px(7.0))
        .align_y(Alignment::Center)
        .into()
    });
    Row::with_children(entries)
        .spacing(kit.px(16.0))
        .wrap()
        .vertical_spacing(kit.px(6.0))
        .into()
}

/// How full something is, from 0 to 1.
pub fn meter<'a, Message: 'a>(kit: &Kit, share: f32) -> Element<'a, Message> {
    gauge(kit, share, kit.mark())
}

/// How full something is that should not be full.
pub fn meter_attention<'a, Message: 'a>(
    kit: &Kit,
    share: f32,
) -> Element<'a, Message> {
    gauge(kit, share, kit.ink(Ink::Attention))
}

fn gauge<'a, Message: 'a>(
    kit: &Kit,
    share: f32,
    color: Color,
) -> Element<'a, Message> {
    let tall = kit.px(6.0);
    let mark = Mark::new(Side::Bottom, tall, color).share(share);
    surface(Paint::well().mark(Some(mark)), Space::new())
        .width(Length::Fill)
        .height(tall)
        .into()
}

/// How much of something is left after a step: a bar that is as wide as
/// `before` on top and tapers to `after` at the bottom, both from 0 to 1.
pub fn taper(kit: &Kit, before: f32, after: f32) -> Taper {
    Taper {
        kit: *kit,
        before,
        after,
        height: 34.0,
    }
}

/// A plain bar in one of the two colors a [`taper`] joins.
pub fn amount<'a, Message: 'a>(
    kit: &Kit,
    share: f32,
    now: bool,
) -> Element<'a, Message> {
    let color = if now {
        kit.mark()
    } else {
        kit.shade(Shade::Deep)
    };
    let tall = kit.px(12.0);
    let mark = Mark::new(Side::Bottom, tall, color).share(share);
    surface(Paint::none().mark(Some(mark)), Space::new())
        .width(Length::Fill)
        .height(tall)
        .into()
}

/// See [`taper`].
#[derive(Debug, Clone, Copy)]
pub struct Taper {
    kit: Kit,
    before: f32,
    after: f32,
    height: f32,
}

impl Taper {
    /// Its height in units.
    #[must_use]
    pub fn height(self, units: f32) -> Self {
        Self {
            height: units,
            ..self
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Taper {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, self.kit.px(self.height))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = paint::whole(layout.bounds());
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let wide = |share: f32| {
            let share = if share.is_finite() { share } else { 0.0 };
            bounds.width * share.clamp(0.0, 1.0)
        };
        let colors = (self.kit.shade(Shade::Deep), self.kit.mark());
        let mut shape = Shape::default();
        shape.taper(bounds, (wide(self.before), wide(self.after)), colors);
        shape.draw(renderer, clip);
    }
}

impl<'a, Message: 'a> From<Taper> for Element<'a, Message> {
    fn from(taper: Taper) -> Self {
        Self::new(taper)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: Rectangle = Rectangle {
        x: 10.0,
        y: 0.0,
        width: 300.0,
        height: 92.0,
    };

    #[test]
    fn blocks_fill_the_width_and_the_smallest_stays_visible() {
        let kit = Kit::new(1.0);
        let parts = |amounts: &[f32]| {
            let parts = amounts
                .iter()
                .map(|amount| Part::used("", "", *amount))
                .collect();
            capacity(&kit, parts).blocks(BOUNDS)
        };
        for amounts in [
            &[5.1, 3.6, 0.7, 0.4, 4.2][..],
            &[1000.0, 0.001, 0.001],
            &[0.0, 0.0],
            &[f32::NAN, 1.0],
            &[1.0],
        ] {
            let blocks = parts(amounts);
            assert_eq!(blocks[0].x, BOUNDS.x);
            let last = blocks.last().unwrap();
            assert_eq!(last.x + last.width, BOUNDS.x + BOUNDS.width);
            for block in &blocks {
                assert!(block.width >= 4.0, "{amounts:?}: {blocks:?}");
            }
            for pair in blocks.windows(2) {
                assert_eq!(pair[1].x - pair[0].x - pair[0].width, 3.0);
            }
        }
        assert!(parts(&[]).is_empty());
    }

    #[test]
    fn short_and_late_jobs_stay_on_the_ribbon() {
        let lane = Lane {
            kit: Kit::new(1.0),
            blocks: Vec::new(),
        };
        let place = |start, length| {
            let block = Block {
                start,
                length,
                outcome: Outcome::Done,
                words: "".into(),
            };
            lane.place(&block, BOUNDS)
        };
        assert_eq!(place(0.5, 0.0).width, 2.0);
        for (start, length) in
            [(1.0, 0.0), (0.999, 0.4), (-0.2, 0.5), (f32::NAN, 0.1)]
        {
            let block = place(start, length);
            assert!(block.x >= BOUNDS.x && block.width >= 2.0);
            assert!(block.x + block.width <= BOUNDS.x + BOUNDS.width);
        }
    }

    #[test]
    fn the_pointer_finds_the_nearest_sample() {
        let samples = [0.0, 0.5, 1.0];
        let trace = trace(&Kit::new(1.0), &samples);
        assert_eq!(trace.nearest(BOUNDS, 10.0), Some(0));
        assert_eq!(trace.nearest(BOUNDS, 170.0), Some(1));
        assert_eq!(trace.nearest(BOUNDS, 900.0), Some(2));
        let points = trace.points(BOUNDS);
        assert_eq!(points[0].x, BOUNDS.x);
        assert_eq!(points[2].x, BOUNDS.x + BOUNDS.width);
        assert!(points[0].y > points[1].y && points[1].y > points[2].y);
        // Nothing measured yet, and a value that is none.
        let none = super::trace(&Kit::new(1.0), &[]);
        assert_eq!(none.nearest(BOUNDS, 50.0), None);
        let odd = [f32::NAN, 7.0];
        for point in super::trace(&Kit::new(1.0), &odd).points(BOUNDS) {
            assert!(point.y >= 0.0 && point.y <= BOUNDS.height, "{point:?}");
        }
    }
}
