//! Tones, type, sizes and the colors in use, carried in one small value.
//!
//! Sizes are written in units at 100% text scale, as in the drawings, and turn
//! into whole logical pixels through [`Kit::px`]. One-pixel lines stay one
//! pixel at every scale.

use crate::color::{mix, step};
use ferrex_design::palette::{Palette, Rgb};
use iced::{Color, Font, Padding, font::Weight};
use std::sync::{PoisonError, RwLock};

/// The colors that everything is drawn with.
static IN_USE: RwLock<InUse> = RwLock::new(InUse {
    palette: Palette::DRAWN,
    lines: Lines::DRAWN,
});

/// A palette, and what follows from it for every [`Kit`].
#[derive(Debug, Clone, Copy)]
struct InUse {
    palette: Palette,
    lines: Lines,
}

/// Draws everything with these colors from now on.
///
/// Any thread may call it. The next frame shows them.
pub fn use_palette(palette: Palette) {
    let lines = Lines::of(&palette);
    let mut now = IN_USE.write().unwrap_or_else(PoisonError::into_inner);
    *now = InUse { palette, lines };
}

/// The colors in use, see [`use_palette`].
pub fn palette() -> Palette {
    now(|now| now.palette)
}

fn now<T>(pick: impl FnOnce(&InUse) -> T) -> T {
    pick(&IN_USE.read().unwrap_or_else(PoisonError::into_inner))
}

fn of(pick: impl FnOnce(&Palette) -> Rgb) -> Color {
    shown(now(|now| pick(&now.palette)))
}

const fn shown(Rgb([r, g, b]): Rgb) -> Color {
    Color::from_rgb8(r, g, b)
}

/// Surface tones, darkest first. The deeper a surface lies, the darker it is.
pub mod tone {
    use super::{Color, of};

    /// Cut into a surface: inputs, tracks, empty artwork, the gap of a seam.
    pub fn well() -> Color {
        of(|palette| palette.well)
    }
    /// Behind everything.
    pub fn canvas() -> Color {
        of(|palette| palette.canvas)
    }
    /// The frame around the work: header, rail, footer, tabs.
    pub fn track() -> Color {
        of(|palette| palette.track)
    }
    /// Where content sits.
    pub fn panel() -> Color {
        of(|palette| palette.panel)
    }
    /// Above the panels: inspector, dialog, the bar for unapplied changes.
    pub fn raised() -> Color {
        of(|palette| palette.raised)
    }
    /// Under the pointer.
    pub fn hover() -> Color {
        of(|palette| palette.hover)
    }
    /// Chosen, together with a line in the first color.
    pub fn selected() -> Color {
        of(|palette| palette.selected)
    }
    /// Held down, and the chosen one of joined segments.
    pub fn pressed() -> Color {
        of(|palette| palette.pressed)
    }
    /// A line inside a surface.
    pub fn seam() -> Color {
        of(|palette| palette.seam)
    }
    /// A line around a control or between parts of the frame.
    pub fn seam_strong() -> Color {
        of(|palette| palette.seam_strong)
    }
    /// A surface that asks for attention.
    pub fn warm() -> Color {
        of(|palette| palette.warm)
    }
    /// An action on a [`warm`] surface.
    pub fn warm_raised() -> Color {
        of(|palette| palette.warm_raised)
    }
    /// A line on a [`warm`] surface.
    pub fn warm_seam() -> Color {
        of(|palette| palette.warm_seam)
    }
    /// The outline of an action that stops or deletes.
    pub fn danger_seam() -> Color {
        of(|palette| palette.danger_seam)
    }
}

/// Heights in units.
pub mod height {
    /// The cells along the top of the window.
    pub const HEADER: f32 = 56.0;
    /// The bar on top of a panel, and a row of tabs.
    pub const BAR: f32 = 44.0;
    /// A button or an input.
    pub const CONTROL: f32 = 36.0;
    /// An entry of the section rail.
    pub const SECTION: f32 = 38.0;
    /// A row with one line of text.
    pub const ROW: f32 = 42.0;
    /// A row with two lines of text.
    pub const ENTRY: f32 = 62.0;
    /// The bar for unapplied changes, and a row that asks for attention.
    pub const CHANGES: f32 = 58.0;
    /// The actions along the bottom of an inspector or dialog.
    pub const ACTIONS: f32 = 46.0;
    /// The strip along the bottom of the window.
    pub const FOOT: f32 = 34.0;
}

/// Gaps in units.
pub mod space {
    /// Between a sign and its word.
    pub const TINY: f32 = 4.0;
    /// Between things that belong together.
    pub const SMALL: f32 = 8.0;
    /// Between the parts of a row.
    pub const GAP: f32 = 12.0;
    /// From the edge of a panel to its content.
    pub const EDGE: f32 = 18.0;
    /// Around what stands on its own, and between blocks.
    pub const WIDE: f32 = 24.0;
    /// The widest that the content of a row gets. In a larger window the row
    /// goes on to the edge of its panel, but its two ends stay close enough
    /// to be read as one.
    pub const MEASURE: f32 = 1200.0;
}

/// Type sizes, largest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Type {
    /// The one sentence on top of a page.
    Statement,
    /// The name of what an inspector or tile shows.
    Title,
    /// What needs attention, in a tile.
    Heading,
    /// Text and names.
    #[default]
    Body,
    /// Help, details and values in rows.
    Small,
    /// Axis labels and counts.
    Fine,
    /// Group names in the rail, and key caps.
    Label,
}

impl Type {
    /// Size and line height in units.
    pub const fn units(self) -> (f32, f32) {
        match self {
            Self::Statement => (24.0, 30.0),
            Self::Title => (20.0, 26.0),
            Self::Heading => (17.0, 24.0),
            Self::Body => (14.0, 20.0),
            Self::Small => (13.0, 20.0),
            Self::Fine => (12.0, 16.0),
            Self::Label => (11.0, 16.0),
        }
    }
}

/// What a piece of text or a sign means. Each meaning has one color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ink {
    /// Names and values.
    Text,
    /// Sentences, and names that are not chosen.
    Soft,
    /// Help, units and everything that may be overlooked.
    Dim,
    /// Live data, links and what is set here: the first color.
    Live,
    /// The leading action, and a change that waits for it: the second color.
    Lead,
    /// Needs attention: amber.
    Attention,
    /// Stops or deletes: red.
    Danger,
    /// Works.
    Good,
    /// On a fill in the second color.
    OnLead,
}

/// How far a block of data steps back from the first color. One hue, so a chart
/// with parts sets them apart by gaps, order and names as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shade {
    /// The color itself, for what is happening now.
    Full,
    /// A first step back.
    Strong,
    /// What happened earlier.
    Quiet,
    /// A small part of a whole.
    Deep,
    /// The smallest part.
    Faint,
}

impl Shade {
    /// Shades for the parts of a whole. Neighbours differ clearly.
    pub const PARTS: [Self; 5] = [
        Self::Strong,
        Self::Full,
        Self::Deep,
        Self::Faint,
        Self::Quiet,
    ];
}

/// The colors of words and signs, for styles without a [`Kit`].
///
/// [`Ink`] says what each is for. Inside a component take [`Kit::ink`], which
/// also knows what lies on a selected surface.
pub mod word {
    use super::{Color, of};

    /// Names and values.
    pub fn text() -> Color {
        of(|palette| palette.text)
    }
    /// Sentences, and names that are not chosen.
    pub fn soft() -> Color {
        of(|palette| palette.soft)
    }
    /// Help, units and everything that may be overlooked.
    pub fn dim() -> Color {
        of(|palette| palette.dim)
    }
    /// The same where it needs more light: on a selected surface, and for long
    /// help that has to be read.
    pub fn dim_lit() -> Color {
        of(|palette| palette.dim_lit)
    }
    /// The leading action.
    pub fn lead() -> Color {
        of(|palette| palette.second)
    }
    /// On a fill in [`lead`].
    pub fn on_lead() -> Color {
        super::tone::canvas()
    }
    /// Needs attention: amber.
    pub fn attention() -> Color {
        of(|palette| palette.attention)
    }
    /// Stops or deletes: red.
    pub fn danger() -> Color {
        of(|palette| palette.danger)
    }
    /// Works.
    pub fn good() -> Color {
        of(|palette| palette.good)
    }
}

/// The colors that people choose, where they are lines and words. A dark one
/// gets lighter, so that a selection, the keyboard's place and live values can
/// be seen.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Lines {
    mark: Color,
    live: Color,
    amount: Color,
}

impl Lines {
    const DRAWN: Self = Self {
        mark: shown(Palette::DRAWN.first),
        live: shown(Palette::DRAWN.first),
        amount: shown(Palette::DRAWN.third),
    };

    fn of(palette: &Palette) -> Self {
        let [first, third] = [palette.first, palette.third].map(shown);
        let [pressed, selected] =
            [palette.pressed, palette.selected].map(shown);
        Self {
            mark: lifted(first, pressed, 3.0),
            live: lifted(first, selected, 4.5),
            amount: lifted(third, pressed, 3.0),
        }
    }
}

/// Everything a square component needs to know to draw itself: the text scale
/// and the colors that people choose.
///
/// It is small and [`Copy`]. Build one per view, or keep one in the state and
/// rebuild it when the scale or the colors change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Kit {
    scale: f32,
    lines: Lines,
    lit: bool,
    still: bool,
}

impl Kit {
    /// A kit at the given text scale with the colors in use, see
    /// [`use_palette`].
    pub fn new(scale: f32) -> Self {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale.clamp(0.5, 3.0)
        } else {
            1.0
        };
        Self {
            scale,
            lines: now(|now| now.lines),
            lit: false,
            still: false,
        }
    }

    /// The same kit with the lines of another palette.
    #[must_use]
    pub fn with_lines_of(self, palette: &Palette) -> Self {
        Self {
            lines: Lines::of(palette),
            ..self
        }
    }

    /// The same kit without motion.
    #[must_use]
    pub fn still(self, still: bool) -> Self {
        Self { still, ..self }
    }

    /// The same kit for what lies on a selected surface, where dim text needs
    /// a little more light to stay readable.
    #[must_use]
    pub fn lit(self, lit: bool) -> Self {
        Self { lit, ..self }
    }

    /// The text scale, 1.0 for 100%.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Whether things that move should stand still.
    pub fn is_still(&self) -> bool {
        self.still
    }

    /// Units turned into whole logical pixels.
    pub fn px(&self, units: f32) -> f32 {
        (units * self.scale).round()
    }

    /// Padding above and below, then left and right, in units.
    pub fn pad(&self, vertical: f32, horizontal: f32) -> Padding {
        [self.px(vertical), self.px(horizontal)].into()
    }

    /// Size and line height of a type size, in logical pixels.
    pub fn type_size(&self, size: Type) -> (f32, f32) {
        let (size, line) = size.units();
        // Half pixels keep neighbouring sizes apart at small scales.
        ((size * self.scale * 2.0).round() / 2.0, self.px(line))
    }

    /// The color of a meaning.
    pub fn ink(&self, ink: Ink) -> Color {
        match ink {
            Ink::Text => word::text(),
            Ink::Soft => word::soft(),
            Ink::Dim if self.lit => word::dim_lit(),
            Ink::Dim => word::dim(),
            Ink::Live => self.lines.live,
            // It is a fill. As a word on a selected surface it needs light.
            Ink::Lead if self.lit => mix(word::lead(), Color::WHITE, 0.18),
            Ink::Lead => word::lead(),
            Ink::Attention => word::attention(),
            Ink::Danger => word::danger(),
            Ink::Good => word::good(),
            Ink::OnLead => word::on_lead(),
        }
    }

    /// The line that marks a selection or the keyboard's place.
    pub fn mark(&self) -> Color {
        self.lines.mark
    }

    /// What fills a slider, a switch or the way that something has come.
    pub fn amount(&self) -> Color {
        self.lines.amount
    }

    /// A step of the first color for a block of data.
    pub fn shade(&self, shade: Shade) -> Color {
        let (light, strength) = match shade {
            Shade::Full => return self.lines.mark,
            Shade::Strong => (0.77, 1.0),
            Shade::Quiet => (0.65, 0.82),
            Shade::Deep => (0.6, 0.85),
            Shade::Faint => (0.51, 0.65),
        };
        step(self.lines.mark, light, strength)
    }

    /// The typeface at a weight.
    pub const fn font(weight: Weight) -> Font {
        Font {
            weight,
            ..Font::with_name("Inter")
        }
    }
}

/// Moves a color towards white until it stands out from a surface.
fn lifted(color: Color, surface: Color, ratio: f32) -> Color {
    let mut lifted = color;
    for _ in 0..24 {
        if lifted.relative_contrast(surface) >= ratio {
            break;
        }
        lifted = mix(lifted, Color::WHITE, 0.1);
    }
    lifted
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_design::palette::{Colors, Pairing, Seed};

    #[test]
    fn lines_and_words_stay_visible_with_any_seed() {
        for hue in [0.0, 45.0, 110.0, 165.0, 225.0, 290.0] {
            for (strength, light) in
                [(0.0, 0.0), (90.0, 20.0), (50.0, 78.0), (0.0, 100.0)]
            {
                let palette = Palette::from(Colors {
                    seed: Seed {
                        hue,
                        strength,
                        light,
                    },
                    pairing: Pairing::Three,
                    ..Colors::default()
                });
                let kit = Kit::new(1.0).with_lines_of(&palette);
                let [panel, raised, selected, pressed] = [
                    palette.panel,
                    palette.raised,
                    palette.selected,
                    palette.pressed,
                ]
                .map(shown);
                for surface in [panel, raised, selected] {
                    let live = kit.ink(Ink::Live);
                    assert!(live.relative_contrast(surface) >= 4.5);
                }
                for line in [kit.mark(), kit.amount()] {
                    for surface in [panel, raised, selected, pressed] {
                        assert!(line.relative_contrast(surface) >= 3.0);
                    }
                }
            }
        }
    }

    #[test]
    fn every_word_is_readable_where_the_kit_puts_it() {
        let kit = Kit::new(1.0);
        let words = [
            Ink::Text,
            Ink::Soft,
            Ink::Dim,
            Ink::Lead,
            Ink::Attention,
            Ink::Danger,
            Ink::Good,
        ];
        for ink in words {
            for surface in [tone::well(), tone::track(), tone::panel()] {
                assert!(
                    kit.ink(ink).relative_contrast(surface) >= 4.5,
                    "{ink:?} on {surface}"
                );
            }
            let lit = kit.lit(true).ink(ink);
            assert!(
                lit.relative_contrast(tone::selected()) >= 4.5,
                "{ink:?} on a selected surface"
            );
        }
        let on_lead = kit.ink(Ink::OnLead);
        assert!(on_lead.relative_contrast(kit.ink(Ink::Lead)) >= 4.5);
    }

    #[test]
    fn a_broken_scale_falls_back_to_full_size() {
        for scale in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(Kit::new(scale).scale(), 1.0);
        }
        assert_eq!(Kit::new(1.5).px(7.0), 11.0);
    }
}
