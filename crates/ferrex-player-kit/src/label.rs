//! Words and signs.
//!
//! A [`label`] is one line, unless it may have more. When its room is too
//! small it ends in "…" and shows the whole text as a hint, so nothing is cut
//! without a trace. Its digits all have the same width, so live values do not
//! jump and columns of numbers line up. [`prose`] is text that runs over as
//! many lines as it needs.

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
        lines: 1,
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
    lines: usize,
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

    /// Goes on on another line before it gets shorter, on this many at most.
    /// For a sentence that everybody has to read.
    #[must_use]
    pub fn lines(self, most: usize) -> Self {
        Self {
            lines: most,
            ..self
        }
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

    /// How high it gets in this width, in logical pixels, so that something
    /// beside it can be as high.
    #[must_use]
    pub fn high(&self, width: f32) -> f32 {
        let look = self.look();
        let full = Shaped::new(&self.content, &look);
        let lines = if full.width <= width {
            1
        } else {
            Broken::new(self, &full, &look, width).rows.len()
        };
        look.line * lines.max(1) as f32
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

/// How much of a text goes on the first line when it needs more than one. It
/// breaks between words, or inside one that is longer than the line.
fn first_line(content: &str, full: &Shaped, room: f32) -> usize {
    let clusters = full.clusters();
    // A letter that is wider than the line still has to go somewhere.
    let least = clusters.first().map_or(content.len(), |first| first.0);
    let (mut used, mut end, mut word) = (0.0, 0, 0);
    for (next, width) in clusters {
        // A space that ends a line may stick out of it.
        let space = content[end..next].trim().is_empty();
        used += width;
        if used > room && !space {
            break;
        }
        end = next;
        if space {
            word = end;
        }
    }
    if word > 0 { word } else { end.max(least) }
}

/// What became of a text that is wider than its room.
struct Broken {
    room: f32,
    rows: Vec<Shaped>,
    /// Whether some of its words are missing.
    cut: bool,
}

impl Broken {
    fn new(label: &Label<'_>, full: &Shaped, look: &Look, room: f32) -> Self {
        let mut rows = Vec::new();
        let mut rest: &str = &label.content;
        let mut shaped = None;
        while rows.len() + 1 < label.lines {
            let whole = shaped.as_ref().unwrap_or(full);
            let end = first_line(rest, whole, room);
            rows.push(Shaped::new(rest[..end].trim_end(), look));
            rest = rest[end..].trim_start();
            let next = Shaped::new(rest, look);
            if next.width <= room {
                rows.push(next);
                let cut = false;
                return Self { room, rows, cut };
            }
            shaped = Some(next);
        }
        let whole = shaped.as_ref().unwrap_or(full);
        let last = shortened(rest, whole, look, label.elide, room)
            .filter(|(_, count)| !label.yields || *count >= 4);
        rows.extend(last.map(|(shaped, _)| shaped));
        Self {
            room,
            rows,
            cut: true,
        }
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
    broken: Option<Broken>,
    hover: Hover,
}

impl State {
    fn shape(&mut self, label: &Label<'_>, room: f32) {
        let look = label.look();
        if self.full.set(&label.content, look) {
            self.broken = None;
        }
        let Some(full) = &self.full.shaped else {
            return;
        };
        if full.width <= room {
            self.broken = None;
            return;
        }
        if self.broken.as_ref().is_some_and(|one| one.room == room) {
            return;
        }
        self.broken = Some(Broken::new(label, full, &look, room));
    }

    /// Its lines, from the top.
    fn shown(&self) -> &[Shaped] {
        match (&self.broken, &self.full.shaped) {
            (Some(broken), _) => &broken.rows,
            (None, Some(full)) => std::slice::from_ref(full),
            (None, None) => &[],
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
        let rows = state.shown();
        let widths = rows.iter().map(|row| row.width.ceil());
        let (_, line) = self.kit.type_size(self.size);
        let tall = line * rows.len().max(1) as f32;
        let size = Size::new(widths.fold(0.0, f32::max), tall);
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
        let over = state.broken.as_ref().is_some_and(|broken| broken.cut)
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
        let color = self.ink.map_or(style.text_color, |ink| self.kit.ink(ink));
        let (_, line) = self.kit.type_size(self.size);
        let mut y = bounds.y;
        for row in tree.state.downcast_ref::<State>().shown() {
            let left = bounds.width - row.width;
            let x = match self.align {
                alignment::Horizontal::Left => bounds.x,
                alignment::Horizontal::Center => bounds.x + left / 2.0,
                alignment::Horizontal::Right => bounds.x + left,
            };
            row.draw(renderer, Point::new(x, y), color, *viewport);
            y += line;
        }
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

/// How high [`prose`] gets in this width, in logical pixels, so that something
/// beside it can be as high.
pub fn prose_height(kit: &Kit, words: &str, size: Type, width: f32) -> f32 {
    room_of(kit, words, size, width.max(1.0)).height
}

/// How wide a [`label`] gets that is neither strong nor cut, in logical
/// pixels.
pub(crate) fn label_width(kit: &Kit, words: &str, size: Type) -> f32 {
    room_of(kit, words, size, f32::INFINITY).width
}

fn room_of(kit: &Kit, words: &str, size: Type, width: f32) -> Size {
    let (size, line) = kit.type_size(size);
    let mut all = text::paragraph::Plain::<shaping::Paragraph>::default();
    all.update(text::Text {
        content: words,
        bounds: Size::new(width, f32::INFINITY),
        size: size.into(),
        line_height: text::LineHeight::Absolute(line.into()),
        font: Kit::font(Weight::Normal),
        align_x: text::Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::WordOrGlyph,
    });
    all.min_bounds()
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
    fn a_label_knows_how_high_it_gets() {
        crate::typeface::bring();
        let kit = Kit::new(1.0);
        let name = "The Lord of the Rings: The Return of the King";
        let name = label(&kit, name).size(Type::Heading).strong();
        let (_, line) = kit.type_size(Type::Heading);
        for (most, room, lines) in [
            (1, 1000.0, 1.0),
            (1, 200.0, 1.0),
            (3, 1000.0, 1.0),
            (3, 250.0, 2.0),
            (3, 140.0, 3.0),
            (3, 60.0, 3.0),
        ] {
            let high = name.clone().lines(most).high(room);
            assert_eq!(high, lines * line, "{most} lines in {room}");
        }
        assert_eq!(label(&kit, "").high(0.0), kit.type_size(Type::Body).1);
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
    fn a_sentence_goes_on_on_another_line_before_words_are_missing() {
        let look = plain();
        let kit = Kit::new(1.0);
        for sentence in [
            "The last backup is from yesterday 04:00",
            "千と千尋の神隠し千と千尋の神隠し",
        ] {
            let full = Shaped::new(sentence, &look);
            let broken = |share: f32, lines: usize| {
                let label = label(&kit, sentence).lines(lines);
                let room = full.width * share;
                let broken = Broken::new(&label, &full, &look, room);
                let rows = &broken.rows;
                assert!(rows.iter().all(|row| row.width <= room));
                let text = |row: &Shaped| row.buffer.lines[0].text().to_owned();
                (rows.iter().map(text).collect::<Vec<_>>(), broken.cut)
            };
            let same = |rows: &[String]| {
                let words = sentence.replace(' ', "");
                rows.concat().replace(' ', "") == words
            };
            let (rows, cut) = broken(0.7, 2);
            assert!(rows.len() == 2 && !cut && same(&rows), "{rows:?}");
            let (rows, cut) = broken(0.3, 2);
            assert!(rows.len() == 2 && cut, "{rows:?}");
            assert!(rows[1].ends_with('…') && !rows[0].ends_with('…'));
            let (rows, cut) = broken(0.45, 3);
            assert!(rows.len() == 3 && !cut && same(&rows), "{rows:?}");
        }
        // It breaks between words, and inside one that is too long.
        let at = |content: &str, room: f32| {
            let full = Shaped::new(content, &look);
            content[..first_line(content, &full, room)].to_owned()
        };
        let wide = |content: &str| Shaped::new(content, &look).width;
        let room = wide("The last back");
        assert_eq!(at("The last backup", room), "The last ");
        let head = at("Thelastbackup", room / 2.0);
        assert!(!head.is_empty() && wide(&head) <= room / 2.0, "{head}");
    }

    #[test]
    fn no_room_at_all_shows_nothing() {
        assert!(cut("Films", Elide::End, 2.0).is_none());
        assert!(cut("Films", Elide::Middle, 0.0).is_none());
    }
}
