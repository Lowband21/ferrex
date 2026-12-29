//! One color, and all others of the app made to go with it.
//!
//! Somebody picks a [`Seed`] on the wheel and says how others are
//! [paired](Pairing) with it. The [`Palette`] follows from that: every tone of
//! a surface, every line, word and button.
//!
//! A tone keeps the brightness that it was drawn with, whatever its hue. So
//! what can be read with one seed can be read with every other.

use crate::wallpaper::BRIGHTEST;
use serde::{Deserialize, Serialize};
use std::fmt;

/// A color as a screen gets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub [u8; 3]);

impl Rgb {
    /// A color written as `0xRRGGBB`.
    pub const fn hex(hex: u32) -> Self {
        let [_, r, g, b] = hex.to_be_bytes();
        Self([r, g, b])
    }

    /// Reads a color as other programs write it, such as `#85c6c8` or `8cc`.
    pub fn read(code: &str) -> Option<Self> {
        let code = code.trim();
        let digits = code.strip_prefix('#').unwrap_or(code);
        let digit = |digit: char| Some(digit.to_digit(16)? as u8);
        let digits: Vec<u8> =
            digits.chars().map(digit).collect::<Option<_>>()?;
        match digits[..] {
            [r, g, b] => Some(Self([r, g, b].map(|one| 17 * one))),
            [r, r2, g, g2, b, b2] => {
                Some(Self([16 * r + r2, 16 * g + g2, 16 * b + b2]))
            }
            _ => None,
        }
    }

    fn linear(self) -> [f32; 3] {
        self.0.map(|channel| linear(f32::from(channel) / 255.0))
    }

    /// How bright it is, from 0 for black to 1 for white.
    pub fn luminance(self) -> f32 {
        luminance(self.linear())
    }

    /// How far it stands out from another color, from 1 to 21. Words need 4.5,
    /// and lines that say something need 3.
    pub fn contrast(self, other: Self) -> f32 {
        let (one, other) = (self.luminance(), other.luminance());
        (one.max(other) + 0.05) / (one.min(other) + 0.05)
    }

    /// The same color with as much white in it as it takes to stand out from a
    /// surface. Somebody can pick a dark one, and lines and words need light.
    #[must_use]
    pub fn lifted(self, surface: Self, contrast: f32) -> Self {
        let mut channels = self.0.map(f32::from);
        let mut lifted = self;
        for _ in 0..24 {
            if lifted.contrast(surface) >= contrast {
                break;
            }
            channels =
                channels.map(|channel| channel + 0.1 * (255.0 - channel));
            lifted = Self(channels.map(|channel| channel.round() as u8));
        }
        lifted
    }

    /// A tone of this color that is as bright as another one. The darker it
    /// is, the weaker it gets.
    #[must_use]
    pub(crate) fn toned_like(self, other: Self) -> Self {
        let color = Lch::from(self);
        let tone = |light: f32| {
            let share = (light / color.light.max(0.01)).min(1.0);
            Lch {
                light,
                chroma: color.chroma * share.powf(0.9),
                ..color
            }
        };
        let bright = other.luminance();
        let light =
            halved(1.0, |light| luminance(tone(light).shown()) < bright);
        tone(light).rgb()
    }
}

impl fmt::Display for Rgb {
    /// Writes it as other programs do, such as `#85c6c8`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

/// How much light a number of a screen stands for.
fn linear(channel: f32) -> f32 {
    if channel <= 0.040_45 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// A color by what the eye tells apart: lightness, strength and hue (OKLCH).
#[derive(Debug, Clone, Copy)]
struct Lch {
    light: f32,
    chroma: f32,
    hue: f32,
}

impl From<Rgb> for Lch {
    fn from(color: Rgb) -> Self {
        let [r, g, b] = color.linear();
        let l =
            (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        let green_red = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
        let blue_yellow =
            0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
        Self {
            light: 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            chroma: green_red.hypot(blue_yellow),
            hue: blue_yellow.atan2(green_red).to_degrees().rem_euclid(360.0),
        }
    }
}

impl Lch {
    fn linear(self) -> [f32; 3] {
        let (sin, cos) = self.hue.to_radians().sin_cos();
        let (green_red, blue_yellow) = (self.chroma * cos, self.chroma * sin);
        let cube = |green_red_share: f32, blue_yellow_share: f32| {
            (self.light
                + green_red_share * green_red
                + blue_yellow_share * blue_yellow)
                .powi(3)
        };
        let l = cube(0.396_337_78, 0.215_803_76);
        let m = cube(-0.105_561_346, -0.063_854_17);
        let s = cube(-0.089_484_18, -1.291_485_5);
        [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
            -0.004_196_086 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ]
    }

    /// The strongest color of this lightness and hue that a screen can show.
    fn strongest(self) -> f32 {
        let fits = |chroma: f32| {
            let channels = Self { chroma, ..self }.linear();
            channels.iter().all(|c| (-0.000_1..=1.000_1).contains(c))
        };
        halved(0.4, fits)
    }

    /// The nearest one that a screen can show.
    fn shown(self) -> [f32; 3] {
        let chroma = self.chroma.min(self.strongest());
        Self { chroma, ..self }.linear().map(|c| c.clamp(0.0, 1.0))
    }

    fn rgb(self) -> Rgb {
        Rgb(self.shown().map(|channel| {
            let channel = if channel <= 0.003_130_8 {
                12.92 * channel
            } else {
                1.055 * channel.powf(1.0 / 2.4) - 0.055
            };
            (255.0 * channel).round() as u8
        }))
    }

    /// The same hue and strength, as bright as `bright` says.
    fn as_bright_as(self, bright: f32) -> Rgb {
        let light = halved(1.0, |light| {
            luminance(Self { light, ..self }.shown()) < bright
        });
        Self { light, ..self }.rgb()
    }
}

/// The largest number below `most` that still holds, where all smaller ones do.
fn halved(most: f32, holds: impl Fn(f32) -> bool) -> f32 {
    let (mut low, mut high) = (0.0, most);
    for _ in 0..18 {
        let middle = (low + high) / 2.0;
        if holds(middle) {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

/// Where hues lie on the wheel, both in degrees.
///
/// It is the wheel that painters use. Warm hues take more room on it than cold
/// ones, and what lies opposite goes together: sea and copper, sky and amber,
/// violet and gold, leaf and rose.
const PLACES: [(f32, f32); 10] = [
    (25.0, 0.0),    // red
    (53.0, 45.0),   // copper
    (75.0, 75.0),   // amber
    (92.0, 110.0),  // gold
    (145.0, 165.0), // leaf
    (198.3, 225.0), // sea
    (250.0, 255.0), // sky
    (300.0, 290.0), // violet
    (340.0, 325.0), // rose
    (385.0, 360.0), // red
];

/// How far the hue of a dark surface leans away from the seed. Dark tones of a
/// hue look muddy, unless they turn a little towards a colder one, or a yellow
/// towards brown.
const LEANS: [(f32, f32); 15] = [
    (15.0, -30.0),
    (36.0, -30.0),
    (60.0, -20.0),
    (89.0, -22.0),
    (110.0, -8.0),
    (139.0, 11.0),
    (161.0, 29.0),
    (198.3, 46.5),
    (230.0, 28.0),
    (250.0, 14.0),
    (276.0, 2.0),
    (300.0, -8.0),
    (330.0, -22.0),
    (353.0, -28.0),
    (375.0, -30.0),
];

/// The value at `at`, on straight lines between the points.
fn between(points: &[(f32, f32)], at: f32) -> f32 {
    let pair = points
        .windows(2)
        .find(|pair| at <= pair[1].0)
        .unwrap_or(&points[points.len() - 2..]);
    let ((from, low), (to, high)) = (pair[0], pair[1]);
    low + (high - low) * (at - from) / (to - from)
}

/// A hue, counted on from the first point.
fn from_first(points: &[(f32, f32)], hue: f32) -> f32 {
    let first = points[0].0;
    first + (hue - first).rem_euclid(360.0)
}

fn place_of(hue: f32) -> f32 {
    between(&PLACES, from_first(&PLACES, hue))
}

fn hue_at(place: f32) -> f32 {
    let turned = PLACES.map(|(hue, place)| (place, hue));
    between(&turned, place.rem_euclid(360.0)).rem_euclid(360.0)
}

/// How far two hues lie apart, and in which direction.
fn apart(hue: f32, other: f32) -> f32 {
    (hue - other + 180.0).rem_euclid(360.0) - 180.0
}

/// The one color that somebody picks: a place on the wheel, and how light it
/// is there.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seed {
    /// Around the wheel, in degrees.
    pub hue: f32,
    /// From gray in the middle to the edge, in percent.
    pub strength: f32,
    /// From black to white, in percent.
    pub light: f32,
}

impl Seed {
    /// The color of the sea, which the app was drawn with.
    pub const SEA: Self = Self {
        hue: 225.0,
        strength: 49.56,
        light: 78.37,
    };

    /// What it looks like.
    pub fn color(self) -> Rgb {
        self.lch().rgb()
    }

    fn lch(self) -> Lch {
        let Self {
            hue,
            strength,
            light,
        } = self.valid();
        let edge = Lch {
            light: light / 100.0,
            chroma: 0.0,
            hue: hue_at(hue),
        };
        let chroma = strength / 100.0 * edge.strongest();
        Lch { chroma, ..edge }
    }

    /// The nearest one that the wheel has.
    #[must_use]
    pub fn valid(self) -> Self {
        let number = |number: f32, usual| {
            if number.is_finite() { number } else { usual }
        };
        Self {
            hue: number(self.hue, Self::SEA.hue).rem_euclid(360.0),
            strength: number(self.strength, Self::SEA.strength)
                .clamp(0.0, 100.0),
            light: number(self.light, Self::SEA.light).clamp(0.0, 100.0),
        }
    }

    /// The same color, further around the wheel.
    #[must_use]
    pub fn turned(self, degrees: f32) -> Self {
        Self {
            hue: (self.hue + degrees).rem_euclid(360.0),
            ..self
        }
    }
}

impl Default for Seed {
    fn default() -> Self {
        Self::SEA
    }
}

impl From<Rgb> for Seed {
    fn from(color: Rgb) -> Self {
        let color = Lch::from(color);
        Self {
            hue: place_of(color.hue),
            strength: 100.0 * color.chroma / color.strongest().max(0.001),
            light: 100.0 * color.light,
        }
        .valid()
    }
}

/// Where on the wheel the colors lie that go with a seed.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize,
)]
pub enum Pairing {
    /// No other color.
    Alone,
    /// The ones beside it.
    Neighbors,
    /// The one across.
    #[default]
    Opposite,
    /// The two beside the one across.
    Split,
    /// Two more, all three as far apart as can be.
    Three,
}

impl Pairing {
    /// All of them, the calmest first.
    pub const ALL: [Self; 5] = [
        Self::Alone,
        Self::Neighbors,
        Self::Opposite,
        Self::Split,
        Self::Three,
    ];

    /// How far the second and the third color lie from the seed, in degrees.
    /// The third one is the seed again where there are only two.
    pub const fn turns(self) -> [f32; 2] {
        match self {
            Self::Alone => [0.0, 0.0],
            Self::Neighbors => [45.0, -45.0],
            Self::Opposite => [180.0, 0.0],
            Self::Split => [150.0, 210.0],
            Self::Three => [120.0, 240.0],
        }
    }
}

/// What somebody chose about the colors of the app.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Colors {
    /// The one color.
    pub seed: Seed,
    /// Which ones go with it.
    pub pairing: Pairing,
    /// How much of it the panels take, in percent of what was drawn.
    pub panels: f32,
}

impl Default for Colors {
    fn default() -> Self {
        Self {
            seed: Seed::SEA,
            pairing: Pairing::Opposite,
            panels: 100.0,
        }
    }
}

impl Colors {
    /// The strongest panels, in percent.
    pub const MOST_PANELS: f32 = 200.0;

    /// The nearest ones that the app can have.
    #[must_use]
    pub fn valid(self) -> Self {
        let panels = if self.panels.is_finite() {
            self.panels.clamp(0.0, Self::MOST_PANELS)
        } else {
            100.0
        };
        Self {
            seed: self.seed.valid(),
            panels,
            ..self
        }
    }

    /// The three places on the wheel: the seed, and what is paired with it.
    pub fn places(self) -> [Seed; 3] {
        let [second, third] = self.pairing.turns();
        [0.0, second, third].map(|turn| self.seed.turned(turn))
    }

    /// Others that go together as well and look clearly different.
    ///
    /// Asked again and again, it goes all around the wheel.
    #[must_use]
    pub fn another(self) -> Self {
        // A turn by the golden angle comes near no hue of before for long.
        let golden = |seed: Seed| seed.turned(137.5);
        let mut seed = golden(self.valid().seed);
        // What is chosen should not look like what is wrong.
        if apart(seed.hue, 0.0).abs() < 20.0 {
            seed = golden(seed);
        }
        // Everything else follows from the hue, and jumps with it.
        let part = |times: f32| (times * seed.hue).fract();
        let pairings = &Pairing::ALL[1..];
        let pairing = pairings[(part(0.193) * pairings.len() as f32) as usize];
        Self {
            seed: Seed {
                strength: (40.0 + 35.0 * part(0.377)).round(),
                light: (72.0 + 10.0 * part(0.713)).round(),
                ..seed
            },
            pairing,
            ..self
        }
    }
}

/// Every color of the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// Cut into a surface: inputs, tracks, empty artwork, the gap of a seam.
    pub well: Rgb,
    /// Behind everything.
    pub canvas: Rgb,
    /// The frame around the work: header, rail, footer, tabs.
    pub track: Rgb,
    /// Where content sits.
    pub panel: Rgb,
    /// Above the panels: inspector, dialog, the bar for unapplied changes.
    pub raised: Rgb,
    /// Under the pointer.
    pub hover: Rgb,
    /// Chosen, together with a line in the first color.
    pub selected: Rgb,
    /// Held down, and the chosen one of joined segments.
    pub pressed: Rgb,
    /// A line inside a surface.
    pub seam: Rgb,
    /// A line around a control or between parts of the frame.
    pub seam_strong: Rgb,
    /// A surface that asks for attention.
    pub warm: Rgb,
    /// An action on a warm surface.
    pub warm_raised: Rgb,
    /// A line on a warm surface.
    pub warm_seam: Rgb,
    /// The outline of an action that stops or deletes.
    pub danger_seam: Rgb,
    /// Names and values.
    pub text: Rgb,
    /// Sentences, and names that are not chosen.
    pub soft: Rgb,
    /// Help, units and everything that may be overlooked.
    pub dim: Rgb,
    /// The same on a chosen surface, where it needs more light.
    pub dim_lit: Rgb,
    /// Needs attention.
    pub attention: Rgb,
    /// Stops or deletes.
    pub danger: Rgb,
    /// Works.
    pub good: Rgb,
    /// The seed: what is chosen, where the keyboard is, and what is live.
    pub first: Rgb,
    /// The leading action.
    pub second: Rgb,
    /// How much and how far: sliders, switches and progress.
    pub third: Rgb,
}

impl Palette {
    /// The colors that the app was drawn with. All others keep their
    /// proportions.
    pub const DRAWN: Self = Self {
        well: Rgb::hex(0x070d12),
        canvas: Rgb::hex(0x0a1117),
        track: Rgb::hex(0x0d171e),
        panel: Rgb::hex(0x111c25),
        raised: Rgb::hex(0x172731),
        hover: Rgb::hex(0x1b2d36),
        selected: Rgb::hex(0x20353d),
        pressed: Rgb::hex(0x2b4852),
        seam: Rgb::hex(0x22323b),
        seam_strong: Rgb::hex(0x33434c),
        warm: Rgb::hex(0x1d1c1a),
        warm_raised: Rgb::hex(0x24211d),
        warm_seam: Rgb::hex(0x3a3027),
        danger_seam: Rgb::hex(0x5c3434),
        text: Rgb::hex(0xf2f2eb),
        soft: Rgb::hex(0xb3c0c2),
        dim: Rgb::hex(0x7e9197),
        dim_lit: Rgb::hex(0x90a4aa),
        attention: Rgb::hex(0xffb067),
        danger: Rgb::hex(0xff7a70),
        good: Rgb::hex(0x7fc79a),
        first: Rgb::hex(0x85c6c8),
        second: Rgb::hex(0xb77a53),
        third: Rgb::hex(0x85c6c8),
    };
}

impl Palette {
    /// The first color for lines and for blocks of data: what is chosen, where
    /// the keyboard is, and what runs. Somebody can pick a dark one, and a line
    /// needs light.
    pub fn mark(&self) -> Rgb {
        self.first.lifted(self.pressed, 3.0)
    }

    /// The first color for words and signs.
    pub fn live(&self) -> Rgb {
        self.first.lifted(self.selected, 4.5)
    }

    /// The third color for sliders, switches and progress.
    pub fn amount(&self) -> Rgb {
        self.third.lifted(self.pressed, 3.0)
    }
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
    /// A small part of a whole. It is dark enough for words.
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

    /// This step of a color: a share of its light and a share of its strength.
    ///
    /// Mixed with a dark surface it would turn gray. This way a ramp of one hue
    /// stays that hue down to its end.
    pub fn of(self, color: Rgb) -> Rgb {
        let (light, strength) = match self {
            Self::Full => return color,
            Self::Strong => (0.77, 1.0),
            Self::Quiet => (0.65, 0.82),
            Self::Deep => (0.6, 0.85),
            Self::Faint => (0.51, 0.65),
        };
        let was = Lch::from(color);
        Lch {
            // Of a very light color, the deep step would not be dark any more.
            light: light * was.light.min(0.86),
            chroma: strength * was.chroma,
            ..was
        }
        .rgb()
    }
}

/// How many tones of a color a wallpaper is painted with.
pub const PAINTS: usize = 17;

impl Palette {
    /// What a [`Wallpaper`](crate::wallpaper::Wallpaper) is painted with: tones
    /// of the three colors, in even steps from black to the brightest.
    pub fn paints(&self) -> [[Rgb; PAINTS]; 3] {
        [self.first, self.second, self.third].map(|color| {
            let share = Seed::from(color).strength / Seed::SEA.strength;
            let hue = Lch::from(color).hue;
            // Dark orange and brown can be stronger than other dark colors.
            let off = (apart(hue, 60.0).abs() / 50.0).min(1.0) * 90.0;
            let warm = off.to_radians().cos().powi(2);
            let strong = 0.13 * share.min(1.3).powf(0.8) * (1.0 + 0.25 * warm);
            let lean = between(&LEANS, from_first(&LEANS, hue));
            std::array::from_fn(|step| {
                let step = step as f32 / (PAINTS - 1) as f32;
                let bright = linear(BRIGHTEST * step);
                let hue = hue + lean * (0.42 - 0.34 * step);
                let tone = |light: f32| Lch {
                    light,
                    chroma: strong * light.powf(0.9),
                    hue,
                };
                let light = halved(1.0, |light| {
                    luminance(tone(light).shown()) < bright
                });
                tone(light).rgb()
            })
        })
    }
}

/// How surfaces, lines and quiet words follow a seed. They take its hue and
/// stay as bright as they were drawn.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Tint {
    seed: f32,
    lean: f32,
    strong: f32,
}

impl Tint {
    /// A tone that was drawn for the sea.
    pub(crate) fn on(self, tone: Rgb) -> Rgb {
        self.taken_for(Lch::from(tone), tone)
    }

    /// A tone that was drawn in the blue of slate. It is taken for one of the
    /// panels, which are a little weaker.
    pub(crate) fn on_slate(self, tone: Rgb) -> Rgb {
        let was = Lch::from(tone);
        let like_a_panel = Lch {
            chroma: 0.75 * was.chroma,
            hue: Lch::from(Palette::DRAWN.panel).hue,
            ..was
        };
        self.taken_for(like_a_panel, tone)
    }

    fn taken_for(self, was: Lch, tone: Rgb) -> Rgb {
        let sea = Lch::from(Palette::DRAWN.first).hue;
        Lch {
            chroma: was.chroma * self.strong,
            hue: self.seed + self.lean * apart(was.hue, sea),
            ..was
        }
        .as_bright_as(tone.luminance())
    }
}

impl From<Colors> for Tint {
    fn from(colors: Colors) -> Self {
        let colors = colors.valid();
        let seed = colors.seed.lch().hue;
        // A gray seed makes everything gray. One that is far stronger than
        // the one in the drawings would drown the pictures.
        let share = colors.seed.strength / Seed::SEA.strength;
        Self {
            seed,
            lean: between(&LEANS, from_first(&LEANS, seed)) / 46.5,
            strong: share.sqrt().min(1.25) * colors.panels / 100.0,
        }
    }
}

impl From<Colors> for Palette {
    fn from(colors: Colors) -> Self {
        let colors = colors.valid();
        let drawn = Self::DRAWN;
        let [first, second, third] = colors.places();
        let share = first.strength / Seed::SEA.strength;
        let tint = Tint::from(colors);
        let toned = |tone: Rgb| tint.on(tone);
        let panel = toned(drawn.panel);

        let lead = |place: Seed| {
            let copper = Lch::from(drawn.second);
            let hue = match colors.pairing {
                Pairing::Alone => place.lch().hue,
                _ => away_from_red(place.lch().hue),
            };
            // Yellow is only yellow while it is light.
            let off = apart(hue, 95.0).abs() / 42.0;
            let yellow = (off.min(1.0) * 90.0).to_radians().cos().powi(2);
            Lch {
                chroma: copper.chroma * share.min(1.3).powf(0.8),
                hue,
                ..copper
            }
            .as_bright_as(drawn.second.luminance() * (1.0 + 0.75 * yellow))
        };

        // On panels that are warm themselves, what asks for attention has to
        // be warmer still.
        let ground = Lch::from(panel);
        let alike = apart(ground.hue, 65.0).to_radians().cos().max(0.0)
            * (ground.chroma / Lch::from(drawn.panel).chroma).min(1.0);
        let warmer = |tone: Rgb| {
            let was = Lch::from(tone);
            Lch {
                chroma: was.chroma + 0.034 * alike,
                ..was
            }
            .as_bright_as(tone.luminance() * (1.0 + 0.3 * alike))
        };

        Self {
            well: toned(drawn.well),
            canvas: toned(drawn.canvas),
            track: toned(drawn.track),
            panel,
            raised: toned(drawn.raised),
            hover: toned(drawn.hover),
            selected: toned(drawn.selected),
            pressed: toned(drawn.pressed),
            seam: toned(drawn.seam),
            seam_strong: toned(drawn.seam_strong),
            warm: warmer(drawn.warm),
            warm_raised: warmer(drawn.warm_raised),
            warm_seam: warmer(drawn.warm_seam),
            soft: toned(drawn.soft),
            dim: toned(drawn.dim),
            dim_lit: toned(drawn.dim_lit),
            first: first.color(),
            second: lead(second),
            third: third.color(),
            // These say the same in every palette, so they look the same.
            ..drawn
        }
    }
}

impl Default for Palette {
    fn default() -> Self {
        Self::DRAWN
    }
}

/// A hue that nobody takes for the red of deleting.
fn away_from_red(hue: f32) -> f32 {
    const RED: f32 = 26.0;
    const FAR: f32 = 20.0;
    let off = apart(hue, RED);
    if off.abs() >= FAR {
        hue
    } else {
        RED + if off < 0.0 { -FAR } else { FAR }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seeds from everywhere on the wheel, also from its middle and its edge.
    fn seeds() -> impl Iterator<Item = Seed> {
        let hues = (0..36).map(|step| 10.0 * step as f32);
        hues.flat_map(|hue| {
            [0.0, 30.0, 50.0, 100.0]
                .into_iter()
                .flat_map(move |strength| {
                    [35.0, 78.0, 95.0].map(|light| Seed {
                        hue,
                        strength,
                        light,
                    })
                })
        })
    }

    fn all_colors() -> impl Iterator<Item = Colors> {
        seeds().flat_map(|seed| {
            Pairing::ALL.into_iter().flat_map(move |pairing| {
                [0.0, 100.0, 200.0].map(|panels| Colors {
                    seed,
                    pairing,
                    panels,
                })
            })
        })
    }

    #[test]
    fn the_colors_of_the_drawings_come_out_of_their_seed() {
        assert_eq!(Palette::from(Colors::default()), Palette::DRAWN);
    }

    #[test]
    fn a_seed_is_found_again_by_its_color() {
        for seed in seeds().filter(|seed| seed.strength > 0.0) {
            let color = seed.color();
            let found = Seed::from(color).color();
            for (is, was) in found.0.into_iter().zip(color.0) {
                assert!(is.abs_diff(was) <= 1, "{seed:?}: {found:?}");
            }
        }
        // Gray has no hue, and is still found.
        let gray = Seed::from(Rgb::hex(0x808080));
        assert!(gray.strength < 1.0 && gray.hue.is_finite());
        assert_eq!(gray.color(), Rgb::hex(0x808080));
    }

    #[test]
    fn what_goes_together_lies_opposite() {
        for (one, other) in [
            // Sea and copper, sky and amber, violet and gold, leaf and rose.
            (198.3, 53.0),
            (250.0, 75.0),
            (300.0, 92.0),
            (140.0, 359.0),
        ] {
            for (one, other) in [(one, other), (other, one)] {
                let across = hue_at(place_of(one) + 180.0);
                assert!(apart(across, other).abs() < 3.0, "{one}: {across}");
            }
        }
        for hue in 0..360 {
            let hue = hue as f32;
            assert!(apart(hue_at(place_of(hue)), hue).abs() < 0.01, "{hue}");
        }
    }

    #[test]
    fn words_and_lines_can_be_seen_with_every_seed() {
        for colors in all_colors() {
            let p = Palette::from(colors);
            for (name, word) in [
                ("text", p.text),
                ("soft", p.soft),
                ("dim", p.dim),
                ("attention", p.attention),
                ("danger", p.danger),
                ("good", p.good),
                ("lead", p.second),
            ] {
                for ground in [p.well, p.canvas, p.track, p.panel] {
                    let contrast = word.contrast(ground);
                    assert!(contrast >= 4.5, "{name}, {colors:?}: {contrast}");
                }
            }
            for word in [p.text, p.soft, p.dim_lit] {
                assert!(word.contrast(p.selected) >= 4.5, "{colors:?}");
            }
            assert!(p.canvas.contrast(p.second) >= 4.5, "{colors:?}");
            for ground in [p.warm, p.warm_raised] {
                assert!(p.attention.contrast(ground) >= 4.5, "{colors:?}");
                assert!(p.dim.contrast(ground) >= 4.5, "{colors:?}");
            }
        }
    }

    #[test]
    fn surfaces_keep_their_order() {
        for colors in all_colors() {
            let p = Palette::from(colors);
            let order = [
                p.well, p.canvas, p.track, p.panel, p.raised, p.hover,
                p.selected, p.pressed,
            ];
            let light = order.map(Rgb::luminance);
            assert!(light.is_sorted(), "{colors:?}: {order:?}");
        }
    }

    #[test]
    fn slate_turns_to_the_hue_of_the_panels() {
        let slate = Rgb::hex(0x334155);
        for seed in seeds().filter(|seed| seed.strength > 0.0) {
            let colors = Colors {
                seed,
                ..Colors::default()
            };
            let (tint, palette) = (Tint::from(colors), Palette::from(colors));
            let is = tint.on_slate(slate);
            assert!((is.luminance() - slate.luminance()).abs() < 0.003);
            let [is, panel] = [is, palette.seam_strong].map(Lch::from);
            assert!(apart(is.hue, panel.hue).abs() < 25.0, "{seed:?}: {is:?}");
        }
    }

    #[test]
    fn a_tone_of_a_color_is_as_bright_as_another_one() {
        for seed in seeds() {
            let color = seed.color();
            for like in [0x164e63, 0x285e68, 0x38bdf8].map(Rgb::hex) {
                let tone = color.toned_like(like);
                let off = tone.luminance() - like.luminance();
                assert!(off.abs() < 0.006, "{seed:?}: {tone}");
                let [color, tone] = [color, tone].map(Lch::from);
                if color.chroma > 0.05 && tone.chroma > 0.03 {
                    assert!(apart(color.hue, tone.hue).abs() < 8.0);
                }
            }
        }
    }

    #[test]
    fn a_dark_color_gets_the_light_that_words_need() {
        let ground = Palette::DRAWN.selected;
        let sea = Palette::DRAWN.first;
        assert_eq!(sea.lifted(ground, 4.5), sea);
        for dark in [0x000000, 0x103048, 0x960c14].map(Rgb::hex) {
            let lifted = dark.lifted(ground, 4.5);
            assert!((4.5..6.0).contains(&lifted.contrast(ground)));
        }
    }

    #[test]
    fn a_step_back_keeps_the_hue() {
        let drawn = Palette::DRAWN.mark();
        let shades = Shade::PARTS.map(|shade| shade.of(drawn).to_string());
        let ramp = ["#4d8e90", "#85c6c8", "#306566", "#294f50", "#3e7071"];
        assert_eq!(shades, ramp);
        for seed in seeds() {
            let color = seed.color();
            for shade in Shade::PARTS {
                let [was, is] = [color, shade.of(color)].map(Lch::from);
                assert!(is.light <= was.light + 0.002, "{seed:?}: {is:?}");
                if is.chroma > 0.04 {
                    let off = apart(is.hue, was.hue).abs();
                    assert!(off < 6.0, "{seed:?}, {shade:?}: {is:?}");
                }
            }
            let deep = Shade::Deep.of(color);
            let text = Palette::DRAWN.text.contrast(deep);
            assert!(text >= 4.5, "{seed:?}: {text}");
        }
    }

    #[test]
    fn everything_follows_the_seed_and_nothing_else_does() {
        let sea = Palette::DRAWN;
        for hue in [30.0, 105.0, 160.0, 285.0, 335.0] {
            let seed = Seed { hue, ..Seed::SEA };
            let p = Palette::from(Colors {
                seed,
                ..Colors::default()
            });
            for (is, was) in [
                (p.canvas, sea.canvas),
                (p.panel, sea.panel),
                (p.pressed, sea.pressed),
                (p.seam, sea.seam),
                (p.soft, sea.soft),
                (p.first, sea.first),
                (p.second, sea.second),
                (p.third, sea.third),
            ] {
                assert_ne!(is, was, "at {hue}");
            }
            assert_eq!(p.text, sea.text);
            assert_eq!(p.danger, sea.danger);
            assert_eq!(p.attention, sea.attention);
        }
    }

    #[test]
    fn the_leading_button_is_not_the_red_of_deleting() {
        let red = Lch::from(Palette::DRAWN.danger).hue;
        for colors in all_colors() {
            if colors.pairing == Pairing::Alone || colors.seed.strength < 20.0 {
                continue;
            }
            let lead = Lch::from(Palette::from(colors).second).hue;
            assert!(apart(lead, red).abs() > 17.0, "{colors:?}: {lead}");
        }
    }

    #[test]
    fn a_gray_seed_makes_a_gray_app() {
        let gray = Seed {
            strength: 0.0,
            ..Seed::SEA
        };
        let p = Palette::from(Colors {
            seed: gray,
            ..Colors::default()
        });
        for color in [p.canvas, p.panel, p.seam, p.dim, p.first, p.second] {
            assert!(Lch::from(color).chroma < 0.004, "{color:?}");
        }
    }

    #[test]
    fn wallpapers_are_as_bright_with_every_seed() {
        for seed in seeds().step_by(5) {
            let colors = Colors {
                seed,
                pairing: Pairing::Split,
                ..Colors::default()
            };
            let palette = Palette::from(colors);
            for (tones, color) in palette.paints().into_iter().zip([
                palette.first,
                palette.second,
                palette.third,
            ]) {
                assert_eq!(tones[0], Rgb([0; 3]));
                for (step, tone) in tones.into_iter().enumerate() {
                    let bright = BRIGHTEST * step as f32 / 16.0;
                    let off = tone.luminance() - linear(bright);
                    assert!(off.abs() < 0.012, "{colors:?}, {step}: {tone}");
                }
                // They are tones of the color, and gray if it is gray.
                let [color, tone] = [color, tones[12]].map(Lch::from);
                if color.chroma > 0.03 {
                    assert!(apart(color.hue, tone.hue).abs() < 12.0);
                    assert!(tone.chroma > 0.02, "{colors:?}: {tone:?}");
                } else if color.chroma < 0.002 {
                    assert!(tone.chroma < 0.01, "{colors:?}: {tone:?}");
                }
            }
        }
    }

    #[test]
    fn a_color_is_read_as_it_is_written() {
        let sea = Palette::DRAWN.first;
        assert_eq!(sea.to_string(), "#85c6c8");
        for code in ["#85c6c8", " 85C6C8 "] {
            assert_eq!(Rgb::read(code), Some(sea));
        }
        assert_eq!(Rgb::read("#0f9"), Some(Rgb::hex(0x00ff99)));
        for wrong in ["", "#", "#85c6c", "#85c6c8ff", "+5c6c8", "sea", "ä5c6c"]
        {
            assert_eq!(Rgb::read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn another_set_is_always_clearly_different() {
        let mut colors = Colors {
            panels: 140.0,
            ..Colors::default()
        };
        let mut pairings = Vec::new();
        let mut hues = Vec::new();
        for _ in 0..40 {
            let new = colors.another();
            assert!(apart(new.seed.hue, colors.seed.hue).abs() > 80.0);
            assert!(apart(new.seed.hue, 0.0).abs() >= 20.0, "{new:?}");
            assert_eq!((new, new.panels), (new.valid(), 140.0));
            pairings.push(new.pairing);
            hues.push(new.seed.hue);
            colors = new;
        }
        // All around the wheel, and with everything that can go with it.
        for pairing in &Pairing::ALL[1..] {
            assert!(pairings.contains(pairing), "{pairing:?}");
        }
        for place in (30..=330).step_by(30) {
            let near = |hue: &f32| apart(*hue, place as f32).abs() < 15.0;
            assert!(hues.iter().any(near), "{place}");
        }
    }

    #[test]
    fn numbers_from_a_broken_file_do_no_harm() {
        let broken = Colors {
            seed: Seed {
                hue: f32::NAN,
                strength: 900.0,
                light: f32::NEG_INFINITY,
            },
            pairing: Pairing::Three,
            panels: f32::INFINITY,
        };
        let valid = broken.valid();
        assert_eq!(valid.seed.hue, Seed::SEA.hue);
        assert_eq!(valid.seed.strength, 100.0);
        assert_eq!(valid.panels, 100.0);
        assert_eq!(Palette::from(broken), Palette::from(valid));
        let read: Colors = serde_json::from_str("{}").unwrap();
        assert_eq!(read, Colors::default());
    }
}
