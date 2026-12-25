//! Words and signs.
//!
//! A [`label`] is one line. When its room is too small it ends in "…" and
//! shows the whole text as a hint, so nothing is cut without a trace. Its
//! digits all have the same width, so live values do not jump and columns of
//! numbers line up. [`prose`] is text that runs over several lines.

use crate::tip::{Hover, Place, Wanted};
use crate::tokens::{Ink, Kit, Type};
use iced::advanced::graphics::text::{
    self as shaping, Raw, Renderer as _, cosmic_text, font_system,
};
use iced::advanced::text::{self, IntoFragment, Renderer as _};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
};
use iced::font::Weight;
use iced::{
    Color, Element, Event, Font, Length, Point, Rectangle, Renderer, Size,
    Theme, Vector, alignment,
};
use lucide_icons::Icon;
use std::borrow::Cow;
use std::sync::Arc;

/// Where a line that is too long gives way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Elide {
    /// At the end.
    #[default]
    End,
    /// In the middle, for paths and file names, whose end matters.
    Middle,
}

/// One line of text.
pub fn label<'a>(kit: &Kit, content: impl IntoFragment<'a>) -> Label<'a> {
    let mut content = content.into_fragment();
    if content.contains(['\n', '\r', '\t']) {
        content = Cow::Owned(content.replace(['\n', '\r', '\t'], " "));
    }
    Label {
        kit: *kit,
        content,
        size: Type::Body,
        weight: Weight::Normal,
        ink: None,
        mono: false,
        width: Length::Shrink,
        align: alignment::Horizontal::Left,
        elide: Elide::End,
        yields: false,
    }
}

/// See [`label`].
#[derive(Debug, Clone)]
pub struct Label<'a> {
    kit: Kit,
    content: Cow<'a, str>,
    size: Type,
    weight: Weight,
    ink: Option<Ink>,
    mono: bool,
    width: Length,
    align: alignment::Horizontal,
    elide: Elide,
    yields: bool,
}

impl Label<'_> {
    /// Its type size. The default is [`Type::Body`].
    #[must_use]
    pub fn size(self, size: Type) -> Self {
        Self { size, ..self }
    }

    /// What it means. Without a meaning it takes the color of the surface it
    /// lies on, which follows a control when it is pressed or disabled.
    #[must_use]
    pub fn ink(self, ink: Ink) -> Self {
        Self {
            ink: Some(ink),
            ..self
        }
    }

    /// A name or a value.
    #[must_use]
    pub fn strong(self) -> Self {
        Self {
            weight: Weight::Semibold,
            ..self
        }
    }

    /// The word on a control.
    #[must_use]
    pub fn medium(self) -> Self {
        Self {
            weight: Weight::Medium,
            ..self
        }
    }

    /// Letters of equal width, for code and logs.
    #[must_use]
    pub fn mono(self) -> Self {
        Self { mono: true, ..self }
    }

    /// Its width. By default it is as wide as its text.
    #[must_use]
    pub fn width(self, width: impl Into<Length>) -> Self {
        Self {
            width: width.into(),
            ..self
        }
    }

    /// Takes the room that is left in a row.
    #[must_use]
    pub fn fill(self) -> Self {
        self.width(Length::Fill)
    }

    /// Lies at the right of its room, as numbers do.
    #[must_use]
    pub fn right(self) -> Self {
        Self {
            align: alignment::Horizontal::Right,
            ..self
        }
    }

    /// Lies in the middle of its room.
    #[must_use]
    pub fn center(self) -> Self {
        Self {
            align: alignment::Horizontal::Center,
            ..self
        }
    }

    /// Where it gives way when it is too long.
    #[must_use]
    pub fn elide(self, elide: Elide) -> Self {
        Self { elide, ..self }
    }

    /// Leaves entirely when only a few letters would fit. For a remark beside
    /// a name.
    #[must_use]
    pub fn yields(self) -> Self {
        Self {
            yields: true,
            ..self
        }
    }

    fn look(&self) -> Look {
        let font = if self.mono {
            Font {
                weight: self.weight,
                ..Font::MONOSPACE
            }
        } else {
            Kit::font(self.weight)
        };
        Look::new(&self.kit, self.size, font)
    }
}

/// How a text is set.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    size: f32,
    line: f32,
    font: Font,
    tracking: f32,
}

impl Look {
    fn new(kit: &Kit, size: Type, font: Font) -> Self {
        let (points, line) = kit.type_size(size);
        Self {
            size: points,
            line,
            font,
            // A browser takes narrower shapes from the same font when type
            // gets large. Here its letters move closer together instead.
            tracking: match size {
                Type::Statement => -0.025,
                Type::Title => -0.015,
                _ => 0.0,
            },
        }
    }
}

/// Text as glyphs, kept alive until the frame is drawn.
struct Shaped {
    buffer: Arc<cosmic_text::Buffer>,
    width: f32,
}

impl Shaped {
    fn new(content: &str, look: &Look) -> Self {
        let mut system = font_system().write().expect("write the font system");
        let fonts = system.raw();
        let metrics = cosmic_text::Metrics::new(look.size, look.line);
        let mut buffer = cosmic_text::Buffer::new_empty(metrics);
        let mut features = cosmic_text::FontFeatures::new();
        features.enable(cosmic_text::FeatureTag::new(b"tnum"));
        // Fitting letters to whole pixels makes thin strokes crisp. Heavy ones
        // grow into each other, and the dot of an i melts into its stem.
        let flags = if look.font.weight == Weight::Semibold {
            cosmic_text::CacheKeyFlags::DISABLE_HINTING
        } else {
            cosmic_text::CacheKeyFlags::empty()
        };
        let attributes = shaping::to_attributes(look.font)
            .letter_spacing(look.tracking)
            .font_features(features)
            .cache_key_flags(flags);
        buffer.set_wrap(fonts, cosmic_text::Wrap::None);
        buffer.set_text(
            fonts,
            content,
            &attributes,
            cosmic_text::Shaping::Advanced,
            None,
        );
        let (size, right_to_left) = shaping::measure(&buffer);
        if right_to_left {
            // Such text is placed from the right edge of a known width.
            buffer.set_size(fonts, Some(size.width), Some(size.height));
        }
        Self {
            buffer: Arc::new(buffer),
            width: size.width,
        }
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        at: Point,
        color: Color,
        clip: Rectangle,
    ) {
        renderer.fill_raw(Raw {
            buffer: Arc::downgrade(&self.buffer),
            // Glyphs are sharpest when their line starts on a whole pixel.
            position: Point::new(at.x.round(), at.y.round()),
            color,
            clip_bounds: clip,
        });
    }

    /// The end of every cluster of letters and its width, in reading order.
    /// Cutting between clusters never separates an accent from its letter.
    fn clusters(&self) -> Vec<(usize, f32)> {
        let mut clusters: Vec<(usize, f32)> = Vec::new();
        for run in self.buffer.layout_runs() {
            clusters
                .extend(run.glyphs.iter().map(|glyph| (glyph.end, glyph.w)));
        }
        clusters.sort_by_key(|(end, _)| *end);
        clusters.dedup_by(|next, kept| {
            let same = next.0 == kept.0;
            if same {
                kept.1 += next.1;
            }
            same
        });
        clusters
    }
}

/// Shortens a text until it fits, or gives up.
fn shortened(
    content: &str,
    full: &Shaped,
    look: &Look,
    elide: Elide,
    room: f32,
) -> Option<(Shaped, usize)> {
    let clusters = full.clusters();
    let end = |count: usize| match count.checked_sub(1) {
        Some(last) => clusters[last].0,
        None => 0,
    };
    let keep = |count: usize| match elide {
        Elide::End => format!("{}…", content[..end(count)].trim_end()),
        Elide::Middle => {
            let tail = end(clusters.len() - count / 2);
            let head = end(count.div_ceil(2));
            let (head, tail) = (&content[..head], &content[tail..]);
            format!("{}…{}", head.trim_end(), tail.trim_start())
        }
    };
    let mut left = room - Shaped::new("…", look).width;
    if left < 0.0 {
        return None;
    }
    // Guess from the widths of the clusters, then check the real thing.
    let mut count = 0;
    while count + 1 < clusters.len() {
        let next = match elide {
            Elide::Middle if count % 2 == 1 => clusters.len() - 1 - count / 2,
            Elide::Middle => count / 2,
            Elide::End => count,
        };
        left -= clusters[next].1;
        if left < 0.0 {
            break;
        }
        count += 1;
    }
    loop {
        let shaped = Shaped::new(&keep(count), look);
        if shaped.width <= room {
            return Some((shaped, count));
        }
        count = count.checked_sub(1)?;
    }
}

/// A line of text that is only shaped again when it changes.
#[derive(Default)]
pub(crate) struct Line {
    content: String,
    look: Option<Look>,
    version: shaping::Version,
    shaped: Option<Shaped>,
}

impl Line {
    /// Takes a text over. Returns whether it changed.
    fn set(&mut self, content: &str, look: Look) -> bool {
        let version = font_system().read().expect("read fonts").version();
        if self.shaped.is_some()
            && self.look == Some(look)
            && self.version == version
            && self.content == content
        {
            return false;
        }
        self.shaped = Some(Shaped::new(content, &look));
        self.look = Some(look);
        self.version = version;
        content.clone_into(&mut self.content);
        true
    }

    /// Takes a text over, for a widget that draws its words itself. Returns
    /// whether it changed.
    pub(crate) fn write(
        &mut self,
        kit: &Kit,
        content: &str,
        size: Type,
        weight: Weight,
    ) -> bool {
        self.set(content, Look::new(kit, size, Kit::font(weight)))
    }

    pub(crate) fn size(&self) -> Size {
        match (&self.shaped, &self.look) {
            (Some(shaped), Some(look)) => {
                Size::new(shaped.width.ceil(), look.line)
            }
            _ => Size::ZERO,
        }
    }

    pub(crate) fn draw(
        &self,
        renderer: &mut Renderer,
        at: Point,
        color: Color,
        clip: Rectangle,
    ) {
        if let Some(shaped) = &self.shaped {
            shaped.draw(renderer, at, color, clip);
        }
    }
}

#[derive(Default)]
struct State {
    full: Line,
    /// The room the text was cut for, and what is left of it.
    cut: Option<(f32, Option<Shaped>)>,
    hover: Hover,
}

impl State {
    fn shape(&mut self, label: &Label<'_>, room: f32) {
        let look = label.look();
        if self.full.set(&label.content, look) {
            self.cut = None;
        }
        let Some(full) = &self.full.shaped else {
            return;
        };
        if full.width <= room {
            self.cut = None;
            return;
        }
        if self.cut.as_ref().is_some_and(|(cut, _)| *cut == room) {
            return;
        }
        let cut = shortened(&label.content, full, &look, label.elide, room)
            .filter(|(_, count)| !label.yields || *count >= 4)
            .map(|(shaped, _)| shaped);
        self.cut = Some((room, cut));
    }

    fn shown(&self) -> Option<&Shaped> {
        match &self.cut {
            Some((_, cut)) => cut.as_ref(),
            None => self.full.shaped.as_ref(),
        }
    }
}

impl<'a, Message: 'a> Widget<Message, Theme, Renderer> for Label<'a> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let limits = limits.width(self.width);
        state.shape(self, limits.max().width);
        let width = state.shown().map_or(0.0, |shown| shown.width.ceil());
        let (_, line) = self.kit.type_size(self.size);
        let size = Size::new(width, line);
        layout::Node::new(limits.resolve(self.width, Length::Shrink, size))
    }

    fn operate(
        &mut self,
        _tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.text(None, layout.bounds(), &self.content);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let over = state.cut.is_some()
            && cursor
                .position_over(layout.bounds())
                .is_some_and(|at| viewport.contains(at));
        let wanted = if over { Wanted::Soon } else { Wanted::No };
        state.hover.update(event, wanted, shell);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(shown) = tree.state.downcast_ref::<State>().shown() else {
            return;
        };
        let left = bounds.width - shown.width;
        let x = match self.align {
            alignment::Horizontal::Left => bounds.x,
            alignment::Horizontal::Center => bounds.x + left / 2.0,
            alignment::Horizontal::Right => bounds.x + left,
        };
        let color = self.ink.map_or(style.text_color, |ink| self.kit.ink(ink));
        shown.draw(renderer, Point::new(x, bounds.y), color, *viewport);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        _renderer: &Renderer,
        _viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let state = tree.state.downcast_mut::<State>();
        let anchor = layout.bounds() + translation;
        state
            .hover
            .overlay(self.kit, anchor, Place::Below, &self.content)
    }
}

impl<'a, Message: 'a> From<Label<'a>> for Element<'a, Message> {
    fn from(label: Label<'a>) -> Self {
        Self::new(label)
    }
}

/// Text that runs over as many lines as it needs.
pub fn prose<'a>(
    kit: &Kit,
    content: impl IntoFragment<'a>,
    size: Type,
    ink: Ink,
) -> iced::widget::Text<'a> {
    let (size, line) = kit.type_size(size);
    iced::widget::text(content)
        .size(size)
        .line_height(text::LineHeight::Absolute(line.into()))
        .font(Kit::font(Weight::Normal))
        .shaping(text::Shaping::Advanced)
        .wrapping(text::Wrapping::WordOrGlyph)
        .color(kit.ink(ink))
}

/// A sign from the icon font, in a square of its own.
pub fn icon(kit: &Kit, icon: Icon) -> Sign {
    Sign {
        kit: *kit,
        icon,
        units: 17.0,
        ink: None,
    }
}

/// See [`icon`].
#[derive(Debug, Clone, Copy)]
pub struct Sign {
    kit: Kit,
    icon: Icon,
    units: f32,
    ink: Option<Ink>,
}

impl Sign {
    /// The side of its square in units. The default is 17.
    #[must_use]
    pub fn size(self, units: f32) -> Self {
        Self { units, ..self }
    }

    /// What it means. Without a meaning it takes the color of its surface.
    #[must_use]
    pub fn ink(self, ink: Ink) -> Self {
        Self {
            ink: Some(ink),
            ..self
        }
    }
}

/// Draws a sign in the middle of a rectangle.
pub(crate) fn draw_icon(
    renderer: &mut Renderer,
    icon: Icon,
    bounds: Rectangle,
    side: f32,
    color: Color,
    clip: Rectangle,
) {
    let corner = Point::new(
        (bounds.x + (bounds.width - side) / 2.0).round(),
        (bounds.y + (bounds.height - side) / 2.0).round(),
    );
    renderer.fill_text(
        text::Text {
            content: icon.unicode().to_string(),
            bounds: Size::new(side, side),
            size: side.into(),
            line_height: text::LineHeight::Absolute(side.into()),
            font: Font::with_name("lucide"),
            align_x: text::Alignment::Left,
            align_y: alignment::Vertical::Top,
            shaping: text::Shaping::Basic,
            wrapping: text::Wrapping::None,
        },
        corner,
        color,
        clip,
    );
}

impl<Message> Widget<Message, Theme, Renderer> for Sign {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let side = self.kit.px(self.units);
        layout::atomic(&limits.loose(), side, side)
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        draw_icon(
            renderer,
            self.icon,
            bounds,
            bounds.width,
            self.ink.map_or(style.text_color, |ink| self.kit.ink(ink)),
            *viewport,
        );
    }
}

impl<'a, Message: 'a> From<Sign> for Element<'a, Message> {
    fn from(sign: Sign) -> Self {
        Self::new(sign)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How a plain label looks. A machine that only builds may have no fonts
    /// at all, so this brings one.
    fn plain() -> Look {
        crate::typeface::bring();
        label(&Kit::new(1.0), "").look()
    }

    fn cut(content: &str, elide: Elide, room: f32) -> Option<(String, f32)> {
        let look = plain();
        let full = Shaped::new(content, &look);
        let (shaped, _) = shortened(content, &full, &look, elide, room)?;
        let text = shaped.buffer.lines[0].text().to_owned();
        Some((text, shaped.width))
    }

    #[test]
    fn strong_words_are_in_the_typeface_of_the_others() {
        for (weight, value) in [
            (Weight::Normal, 400),
            (Weight::Medium, 500),
            (Weight::Semibold, 600),
        ] {
            let look = Look {
                font: Kit::font(weight),
                ..plain()
            };
            let shaped = Shaped::new("Skip files", &look);
            let mut system = font_system().write().unwrap();
            let faces = system.raw().db();
            for glyph in shaped.buffer.layout_runs().flat_map(|run| run.glyphs)
            {
                let face = faces.face(glyph.font_id).unwrap();
                assert!(face.families.iter().any(|(name, _)| name == "Inter"));
                assert_eq!(face.weight.0, value, "{weight:?}");
            }
        }
    }

    #[test]
    fn a_long_line_ends_in_an_ellipsis_inside_its_room() {
        let look = plain();
        for content in [
            "The.Fall.1080p.BluRay.x264.mkv",
            "Die fabelhafte Welt der Amélie",
            "千と千尋の神隠し 千と千尋の神隠し",
            "מסע בין כוכבים מסע בין כוכבים",
        ] {
            let full = Shaped::new(content, &look).width;
            for share in [0.3, 0.6, 0.9] {
                let room = full * share;
                let (text, width) = cut(content, Elide::End, room).unwrap();
                assert!(width <= room, "{text} is {width} wide in {room}");
                let kept = text.strip_suffix('…').unwrap();
                assert!(content.starts_with(kept), "{text}");
            }
        }
    }

    #[test]
    fn a_path_keeps_its_beginning_and_its_end() {
        let path = "/mnt/media/Films/The Fall (2006)/The.Fall.1080p.mkv";
        let look = plain();
        let room = Shaped::new(path, &look).width / 2.0;
        let (text, width) = cut(path, Elide::Middle, room).unwrap();
        let (head, tail) = text.split_once('…').unwrap();
        assert!(path.starts_with(head) && path.ends_with(tail));
        assert!(!head.is_empty() && !tail.is_empty() && width <= room);
    }

    #[test]
    fn no_room_at_all_shows_nothing() {
        assert!(cut("Films", Elide::End, 2.0).is_none());
        assert!(cut("Films", Elide::Middle, 0.0).is_none());
    }
}
