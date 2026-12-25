//! Tones, type, sizes and the user's accent, carried in one small value.
//!
//! Sizes are written in units at 100% text scale, as in the drawings, and turn
//! into whole logical pixels through [`Kit::px`]. One-pixel lines stay one
//! pixel at every scale.

use crate::color::{mix, step};
use iced::{Color, Font, Padding, color, font::Weight};

/// Surface tones, darkest first. The deeper a surface lies, the darker it is.
pub mod tone {
    use super::{Color, color};

    /// Cut into a surface: inputs, tracks, empty artwork, the gap of a seam.
    pub const WELL: Color = color!(0x070d12);
    /// Behind everything.
    pub const CANVAS: Color = color!(0x0a1117);
    /// The frame around the work: header, rail, footer, tabs.
    pub const TRACK: Color = color!(0x0d171e);
    /// Where content sits.
    pub const PANEL: Color = color!(0x111c25);
    /// Above the panels: inspector, dialog, the bar for unapplied changes.
    pub const RAISED: Color = color!(0x172731);
    /// Under the pointer.
    pub const HOVER: Color = color!(0x1b2d36);
    /// Chosen, together with a line in the accent.
    pub const SELECTED: Color = color!(0x20353d);
    /// Held down, and the chosen one of joined segments.
    pub const PRESSED: Color = color!(0x2b4852);
    /// A line inside a surface.
    pub const SEAM: Color = color!(0x22323b);
    /// A line around a control or between parts of the frame.
    pub const SEAM_STRONG: Color = color!(0x33434c);
    /// A surface that asks for attention.
    pub const WARM: Color = color!(0x1d1c1a);
    /// An action on a [`WARM`] surface.
    pub const WARM_RAISED: Color = color!(0x24211d);
    /// A line on a [`WARM`] surface.
    pub const WARM_SEAM: Color = color!(0x3a3027);
    /// The outline of an action that stops or deletes.
    pub const DANGER_SEAM: Color = color!(0x5c3434);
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
    /// Live data, links and what is set here: the user's accent.
    Live,
    /// The leading action, and a change that waits for it: copper.
    Lead,
    /// Needs attention: amber.
    Attention,
    /// Stops or deletes: red.
    Danger,
    /// Works.
    Good,
    /// On a copper fill.
    OnLead,
}

/// How far a block of data steps back from the accent. One hue, so a chart
/// with parts sets them apart by gaps, order and names as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shade {
    /// The accent itself, for what is happening now.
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

/// The colors of words and signs, for styles that need a constant.
///
/// [`Ink`] says what each is for. Inside a component take [`Kit::ink`], which
/// also knows the user's accent and what lies on a selected surface.
pub mod word {
    use super::{Color, color};

    /// Names and values.
    pub const TEXT: Color = color!(0xf2f2eb);
    /// Sentences, and names that are not chosen.
    pub const SOFT: Color = color!(0xb3c0c2);
    /// Help, units and everything that may be overlooked.
    pub const DIM: Color = color!(0x7e9197);
    /// The leading action: copper.
    pub const LEAD: Color = color!(0xb77a53);
    /// On a copper fill.
    pub const ON_LEAD: Color = super::tone::CANVAS;
    /// Needs attention: amber.
    pub const ATTENTION: Color = color!(0xffb067);
    /// Stops or deletes: red.
    pub const DANGER: Color = color!(0xff7a70);
    /// Works.
    pub const GOOD: Color = color!(0x7fc79a);
}

/// [`word::DIM`] loses its contrast on a selected surface. This one keeps
/// 4.5:1.
const DIM_LIT: Color = color!(0x90a4aa);

/// Everything a square component needs to know to draw itself: the text scale
/// and the user's accent.
///
/// It is small and [`Copy`]. Build one per view, or keep one in the state and
/// rebuild it when the scale or the accent changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Kit {
    scale: f32,
    accent: Color,
    mark: Color,
    live: Color,
    lit: bool,
    still: bool,
}

impl Kit {
    /// A kit at the given text scale with the user's saved accent, see
    /// [`set_accent`](crate::accent::set_accent).
    pub fn new(scale: f32) -> Self {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale.clamp(0.5, 3.0)
        } else {
            1.0
        };
        Self {
            scale,
            accent: Color::BLACK,
            mark: Color::BLACK,
            live: Color::BLACK,
            lit: false,
            still: false,
        }
        .with_accent(crate::accent::accent())
    }

    /// The same kit with another accent.
    ///
    /// A dark accent is lifted where it draws a line or a word, so that a
    /// selection, the keyboard's place and live values stay visible.
    #[must_use]
    pub fn with_accent(self, accent: Color) -> Self {
        Self {
            accent,
            mark: lifted(accent, tone::PRESSED, 3.0),
            live: lifted(accent, tone::SELECTED, 4.5),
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
            Ink::Text => word::TEXT,
            Ink::Soft => word::SOFT,
            Ink::Dim if self.lit => DIM_LIT,
            Ink::Dim => word::DIM,
            Ink::Live => self.live,
            // Copper is a fill. As a word on a selected surface it needs light.
            Ink::Lead if self.lit => mix(word::LEAD, Color::WHITE, 0.18),
            Ink::Lead => word::LEAD,
            Ink::Attention => word::ATTENTION,
            Ink::Danger => word::DANGER,
            Ink::Good => word::GOOD,
            Ink::OnLead => word::ON_LEAD,
        }
    }

    /// The line that marks a selection, the keyboard's place or progress.
    pub fn mark(&self) -> Color {
        self.mark
    }

    /// The accent as the user chose it, for fills.
    pub fn accent(&self) -> Color {
        self.accent
    }

    /// A step of the accent for a block of data.
    pub fn shade(&self, shade: Shade) -> Color {
        let (light, strength) = match shade {
            Shade::Full => return self.mark,
            Shade::Strong => (0.77, 1.0),
            Shade::Quiet => (0.65, 0.82),
            Shade::Deep => (0.6, 0.85),
            Shade::Faint => (0.51, 0.65),
        };
        step(self.mark, light, strength)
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

    #[test]
    fn lines_and_words_stay_visible_with_any_accent() {
        for accent in [
            Color::BLACK,
            color!(0x85c6c8),
            color!(0x960c14),
            color!(0x1b3a6b),
            Color::WHITE,
        ] {
            let kit = Kit::new(1.0).with_accent(accent);
            for surface in [tone::PANEL, tone::RAISED, tone::SELECTED] {
                assert!(kit.mark().relative_contrast(surface) >= 3.0);
                assert!(kit.ink(Ink::Live).relative_contrast(surface) >= 4.5);
            }
            assert!(kit.mark().relative_contrast(tone::PRESSED) >= 3.0);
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
            for surface in [tone::WELL, tone::TRACK, tone::PANEL] {
                assert!(
                    kit.ink(ink).relative_contrast(surface) >= 4.5,
                    "{ink:?} on {surface}"
                );
            }
            let lit = kit.lit(true).ink(ink);
            assert!(
                lit.relative_contrast(tone::SELECTED) >= 4.5,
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
