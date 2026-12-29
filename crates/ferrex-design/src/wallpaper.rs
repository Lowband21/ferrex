//! The picture behind the pages, another one for each number.
//!
//! It is made of parts of two [`Paintings`], turned, warped and grown into
//! each other, under one of six kinds of [`Light`]. A [`Wallpaper`] says how
//! bright every point is and which color of the palette it takes, but not what
//! these colors are. So new colors need no new picture.

use crate::palette::{PAINTS, Palette, Rgb};
use std::{f32::consts::TAU, fmt, ops::Range, sync::LazyLock, thread};

/// How high the paintings are, in points.
pub const HIGH: usize = 1024;

/// How wide a painting and a wallpaper are, in heights.
pub const WIDE: f32 = 1.5;

/// How bright a point can be, in the numbers of a screen.
pub const BRIGHTEST: f32 = 0.62;

/// How bright the brightest hundredth of a wallpaper begins. The paintings are
/// like that, and words in front of it can still be read.
const BRIGHT: f32 = 0.365;

/// To the right and down from the upper left corner, in heights.
type Place = [f32; 2];

/// Where a wallpaper is bright.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Light {
    /// In patches everywhere.
    Clouds,
    /// In one band from edge to edge.
    Band,
    /// At an edge, and a little across from there.
    Glow,
    /// At one side, and dark at the other.
    Rise,
    /// In thin lines that branch like those of marble.
    Veins,
    /// In long streaks that lie side by side.
    Streaks,
}

impl Light {
    /// All of them.
    pub const ALL: [Self; 6] = [
        Self::Clouds,
        Self::Band,
        Self::Glow,
        Self::Rise,
        Self::Veins,
        Self::Streaks,
    ];

    /// The one that the wallpaper with this number has. The first wallpaper is
    /// a painting as it is.
    pub fn of(number: u32) -> Option<Self> {
        (number != 0).then(|| Self::rolled(&mut Dice::new(number.into())))
    }

    fn rolled(dice: &mut Dice) -> Self {
        dice.one_of(&Self::ALL)
    }
}

/// Five wallpapers that look different from each other and from this one.
/// After each `turn` they are others again.
pub fn others(number: u32, turn: u32) -> [u32; 5] {
    let mut dice = Dice::new(((u64::from(turn) + 1) << 32) | u64::from(number));
    let mut seen = vec![Light::of(number)];
    [(); 5].map(|()| {
        loop {
            let other = dice.roll() as u32;
            let light = Light::of(other);
            if light.is_some() && !seen.contains(&light) {
                seen.push(light);
                break other;
            }
        }
    })
}

/// A painting without its colors.
#[derive(Debug)]
struct Plane {
    high: usize,
    wide: usize,
    points: Vec<u8>,
}

impl Plane {
    fn new(high: usize, points: Vec<u8>) -> Self {
        let wide = points.len() / high;
        Self { high, wide, points }
    }

    /// The same one, a fourth as high and as wide.
    fn quarter(&self) -> Self {
        let point = |row: usize, column: usize| {
            let part = |part: usize| {
                let (row, column) = (4 * row + part / 4, 4 * column + part % 4);
                u32::from(self.points[row * self.wide + column])
            };
            ((0..16).map(part).sum::<u32>() / 16) as u8
        };
        let columns = 0..self.wide / 4;
        let rows = 0..self.high / 4;
        let points = rows.flat_map(|row| {
            columns.clone().map(move |column| point(row, column))
        });
        Self::new(self.high / 4, points.collect())
    }

    /// How bright it is there. It goes on beyond its edges, as in a mirror.
    fn at(&self, place: Place) -> f32 {
        let [x, y] = place.map(|at| at * self.high as f32 - 0.5);
        let (column, row) = (x.floor(), y.floor());
        let corners = [(0, 0), (0, 1), (1, 0), (1, 1)].map(|(down, right)| {
            let row = mirrored(row as i32 + down, self.high);
            let column = mirrored(column as i32 + right, self.wide);
            f32::from(self.points[row * self.wide + column])
        });
        amid(corners, x - column, y - row) / 255.0
    }
}

fn mirrored(at: i32, size: usize) -> usize {
    let at = at.rem_euclid(2 * size as i32) as usize;
    at.min(2 * size - 1 - at)
}

/// What lies between the two upper and the two lower corners of a cell.
fn amid([a, b, c, d]: [f32; 4], right: f32, down: f32) -> f32 {
    let between =
        |one: f32, other: f32, share: f32| one + (other - one) * share;
    between(between(a, b, right), between(c, d, right), down)
}

/// From 0 up to `from`, softly to 1 at `to`.
fn smooth(from: f32, to: f32, at: f32) -> f32 {
    let share = ((at - from) / (to - from)).clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// The three paintings that wallpapers are made of, as gray JPEG files. Whoever
/// paints with them decodes them and hands the points to [`Paintings::new`].
pub const PAINTED: [&[u8]; 3] = [
    include_bytes!("../assets/paintings/teal.jpg"),
    include_bytes!("../assets/paintings/plum.jpg"),
    include_bytes!("../assets/paintings/copper.jpg"),
];

/// The same ones, ready to paint with.
#[derive(Debug)]
pub struct Paintings {
    whole: [Plane; 3],
    small: [Plane; 3],
}

impl Paintings {
    /// Takes how bright the points of each one are, row by row. There are
    /// none if one of them has another size.
    pub fn new(points: [Vec<u8>; 3]) -> Option<Self> {
        let size = HIGH * (HIGH as f32 * WIDE) as usize;
        points.iter().all(|points| points.len() == size).then(|| {
            let whole = points.map(|points| Plane::new(HIGH, points));
            let small = whole.each_ref().map(Plane::quarter);
            Self { whole, small }
        })
    }
}

/// Numbers that look like chance, and are the same after the same start.
struct Dice(u64);

impl Dice {
    fn new(start: u64) -> Self {
        // It is stirred first. Otherwise one start would soon give the same
        // numbers as another one.
        const ODD: u64 = 0xd6e8_feb8_6659_fd93;
        let start = (start ^ 0x5_deec_e66d).wrapping_mul(ODD);
        let start = (start ^ (start >> 32)).wrapping_mul(ODD);
        Self(start ^ (start >> 32))
    }

    /// The next one of SplitMix64.
    fn roll(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut rolled = self.0;
        rolled = (rolled ^ (rolled >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        rolled = (rolled ^ (rolled >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        rolled ^ (rolled >> 31)
    }

    fn within(&mut self, Range { start, end }: Range<f32>) -> f32 {
        let part = (self.roll() >> 40) as f32 / (1 << 24) as f32;
        start + (end - start) * part
    }

    fn one_of<T: Copy>(&mut self, all: &[T]) -> T {
        all[(self.roll() % all.len() as u64) as usize]
    }
}

/// How many cells the grid of the waves has in a height.
const CELLS: usize = 128;
/// How many points it has in a row, and how many rows.
const GRID: [usize; 2] = [CELLS * 3 / 2 + 1, CELLS + 1];

/// Where a place lies on the grid of the waves.
struct Spot {
    corner: usize,
    right: f32,
    down: f32,
}

impl From<Place> for Spot {
    fn from(place: Place) -> Self {
        let [x, y] = place.map(|at| at * CELLS as f32);
        let column = (x as usize).min(GRID[0] - 2);
        let row = (y as usize).min(GRID[1] - 2);
        Self {
            corner: row * GRID[0] + column,
            right: x - column as f32,
            down: y - row as f32,
        }
    }
}

/// Soft waves that never come again, from about -1 to 1.
struct Waves(Vec<f32>);

impl Waves {
    /// About so many of them in a height, and half as strong ones among them.
    fn new(dice: &mut Dice, many: Range<f32>) -> Self {
        let many = dice.within(many);
        let angle = dice.within(0.0..TAU);
        Self::along(dice, angle, many, 1.0)
    }

    /// Ones that are longer in the direction of an angle.
    fn along(dice: &mut Dice, angle: f32, many: f32, longer: f32) -> Self {
        let (sin, cos) = angle.sin_cos();
        let start = [(); 2].map(|()| dice.within(0.0..64.0));
        let salt = dice.roll() as u32;
        let height = |row: usize, column: usize| {
            let [x, y] = [column, row].map(|at| at as f32 / CELLS as f32);
            let x_along = (cos * x + sin * y) * many / longer + start[0];
            let y_along = (cos * y - sin * x) * many + start[1];
            let finer = [x_along, y_along].map(|at| 2.03 * at);
            let coarse = noise([x_along, y_along], salt);
            (2.0 * coarse + noise(finer, salt ^ 0x9e37_79b9)) / 3.0
        };
        let height = &height;
        let [columns, rows] = GRID;
        let points = (0..rows).flat_map(|row| {
            (0..columns).map(move |column| height(row, column))
        });
        Self(points.collect())
    }

    fn at(&self, spot: &Spot) -> f32 {
        let below = spot.corner + GRID[0];
        let corners = [spot.corner, spot.corner + 1, below, below + 1];
        amid(corners.map(|corner| self.0[corner]), spot.right, spot.down)
    }
}

/// Perlin's noise: every corner of a grid slopes in a direction of its own.
fn noise(place: Place, salt: u32) -> f32 {
    static SLOPES: LazyLock<[Place; 64]> = LazyLock::new(|| {
        std::array::from_fn(|step| {
            let (sin, cos) = (TAU * step as f32 / 64.0).sin_cos();
            [cos, sin]
        })
    });
    let [column, row] = place.map(f32::floor);
    let [right, down] = [place[0] - column, place[1] - row];
    let corners = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| {
        let hash = stirred(column as i32 + i, row as i32 + j, salt);
        let [across, along] = SLOPES[(hash >> 26) as usize];
        across * (right - i as f32) + along * (down - j as f32)
    });
    let ease = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    1.41 * amid(corners, ease(right), ease(down))
}

/// A number for a corner that says nothing about those of its neighbors.
fn stirred(column: i32, row: i32, salt: u32) -> u32 {
    let column = (column as u32).wrapping_mul(0x27d4_eb2f);
    let row = (row as u32).wrapping_mul(0x1656_67b1);
    let mut hash = column ^ row ^ salt;
    hash = (hash ^ (hash >> 15)).wrapping_mul(0x2c1b_3c6d);
    hash = (hash ^ (hash >> 12)).wrapping_mul(0x297a_2d39);
    hash ^ (hash >> 15)
}

/// A part of a painting: where its middle lies, and how it is turned and
/// drawn out.
struct Window {
    painting: usize,
    middle: Place,
    turn: (f32, f32),
    shrinks: Place,
}

impl Window {
    /// Streaks draw a painting out in the direction in which they run.
    fn new(
        dice: &mut Dice,
        painting: usize,
        zoom: Range<f32>,
        streaks: Option<Place>,
    ) -> Self {
        let zoom = dice.within(zoom);
        let [angle, longer] =
            streaks.unwrap_or_else(|| [dice.within(0.0..TAU), 1.0]);
        let side = dice.one_of(&[1.0, -1.0]);
        Self {
            painting,
            middle: [dice.within(0.35..1.15), dice.within(0.3..0.7)],
            turn: angle.sin_cos(),
            shrinks: [side / (zoom * longer), 1.0 / zoom],
        }
    }

    /// Which place of the painting is seen there.
    fn on(&self, [x, y]: Place) -> Place {
        let (sin, cos) = self.turn;
        let (x, y) = (x - WIDE / 2.0, y - 0.5);
        let turned = [cos * x + sin * y, cos * y - sin * x];
        [0, 1].map(|i| turned[i] * self.shrinks[i] + self.middle[i])
    }
}

/// How bright the light is at a place.
type Shine = Box<dyn Fn(Place, &Spot) -> f32 + Send + Sync>;

/// The light, and where it runs in streaks also their angle and how much
/// longer than wide they are.
fn shine(light: Light, dice: &mut Dice) -> (Shine, Option<Place>) {
    // From the middle of the picture, along an angle.
    let along = |angle: f32| {
        let (sin, cos) = angle.sin_cos();
        move |[x, y]: Place, long: f32, high: f32| {
            (x - WIDE / 2.0) * cos / long + (y - 0.5) * sin / high
        }
    };
    let bell = |far: f32| (-far * far).exp();
    match light {
        Light::Clouds => {
            let waves = Waves::new(dice, 1.1..1.9);
            let shine = move |_: Place, spot: &Spot| {
                0.18 + 1.25 * smooth(-0.45, 0.6, waves.at(spot))
            };
            (Box::new(shine), None)
        }
        Light::Band => {
            let across = along(dice.within(0.0..TAU));
            let off = dice.within(-0.22..0.22);
            let wide = dice.within(0.15..0.27);
            let waves = Waves::new(dice, 1.2..1.4);
            let shine = move |place: Place, spot: &Spot| {
                let far = across(place, 1.0, 1.0) - off;
                0.16 + 1.25 * bell((far + 0.22 * waves.at(spot)) / wide)
            };
            (Box::new(shine), None)
        }
        Light::Glow => {
            let part = dice.within(0.1..0.9);
            let [x, y] = dice.one_of(&[
                [part * WIDE, -0.05],
                [part * WIDE, 1.05],
                [-0.05, part],
                [WIDE + 0.05, part],
            ]);
            let far = dice.within(0.55..0.85);
            let other_x = WIDE - x + dice.within(-0.3..0.3);
            let other_y = 1.0 - y + dice.within(-0.2..0.2);
            let other_far = dice.within(0.25..0.45);
            let other = dice.within(0.35..0.8);
            let waves = Waves::new(dice, 1.5..1.7);
            let shine = move |place: Place, spot: &Spot| {
                let off = 0.25 * waves.at(spot);
                let near = |x: f32, y: f32, far: f32| {
                    let away = (place[0] - x).hypot(place[1] - y) + off;
                    bell(away.max(0.0) / far)
                };
                0.14 + 1.3 * near(x, y, far)
                    + other * near(other_x, other_y, other_far)
            };
            (Box::new(shine), None)
        }
        Light::Rise => {
            let up = along(dice.within(0.0..TAU));
            let off = dice.within(-0.1..0.15);
            let waves = Waves::new(dice, 1.4..1.6);
            let shine = move |place: Place, spot: &Spot| {
                let at = up(place, 0.95, 0.6) + 0.3 * waves.at(spot);
                0.13 + 1.3 * smooth(off - 0.35, off + 0.75, at)
            };
            (Box::new(shine), None)
        }
        Light::Veins => {
            let waves = Waves::new(dice, 1.2..1.8);
            let patches = Waves::new(dice, 1.0..1.2);
            let shine = move |_: Place, spot: &Spot| {
                let vein = (1.0 - 2.6 * waves.at(spot).abs()).max(0.0);
                let patch = smooth(-0.5, 0.4, patches.at(spot));
                0.2 + 1.35 * vein * vein * (0.55 + 0.6 * patch)
            };
            (Box::new(shine), None)
        }
        Light::Streaks => {
            let angle = dice.within(0.0..TAU);
            let many = dice.within(3.2..4.4);
            let longer = dice.within(4.0..6.0);
            let waves = Waves::along(dice, angle, many, longer);
            let patches = Waves::new(dice, 1.1..1.3);
            let shine = move |_: Place, spot: &Spot| {
                let streak = smooth(-0.35, 0.6, waves.at(spot));
                let patch = smooth(-0.5, 0.5, patches.at(spot));
                0.16 + 1.3 * streak * (0.5 + 0.65 * patch)
            };
            (Box::new(shine), Some([angle, dice.within(2.0..2.8)]))
        }
    }
}

/// Everything about a wallpaper that chance decides.
struct Motif {
    shine: Shine,
    windows: [Window; 2],
    /// How far the paintings are bent, and in which waves.
    bend: f32,
    bends: [Waves; 2],
    /// Where one painting grows into the other.
    seams: Waves,
    /// Where the other two colors come through, and how seldom.
    colors: Waves,
    seldom: f32,
}

impl Motif {
    fn new(number: u32) -> Self {
        let dice = &mut Dice::new(number.into());
        let light = Light::rolled(dice);
        let (shine, streaks) = shine(light, dice);
        let [one, other] =
            dice.one_of(&[[0, 1], [0, 2], [1, 0], [1, 2], [2, 0], [2, 1]]);
        Self {
            shine,
            bend: dice.within(0.05..0.13),
            bends: [(); 2].map(|()| Waves::new(dice, 1.4..2.4)),
            windows: [
                Window::new(dice, one, 1.0..1.6, streaks),
                Window::new(dice, other, 1.0..1.9, streaks),
            ],
            seams: Waves::new(dice, 1.4..2.6),
            colors: Waves::new(dice, 0.9..1.6),
            seldom: dice.within(0.12..0.4),
        }
    }

    /// How bright a place is, and which color it takes: the second one at 1,
    /// the third one at -1 and the first one between them.
    fn at(&self, planes: &[Plane; 3], place: Place) -> [f32; 2] {
        let spot = Spot::from(place);
        let bent =
            [0, 1].map(|i| place[i] + self.bend * self.bends[i].at(&spot));
        let [one, other] = self
            .windows
            .each_ref()
            .map(|window| planes[window.painting].at(window.on(bent)));
        // The brighter one lies on top.
        let seam = self.seams.at(&spot) + 1.4 * (other - one);
        let bright = one + (other - one) * smooth(-0.18, 0.18, seam);

        let wave = self.colors.at(&spot);
        let more = 0.9 * (bright - 0.17) - self.seldom;
        let color = smooth(-0.12, 0.16, more + wave)
            - smooth(-0.12, 0.16, more - 0.05 - wave);
        [bright * (self.shine)(place, &spot), color]
    }

    /// How much light it takes to be as bright as the paintings are.
    fn exposure(&self, paintings: &Paintings) -> f32 {
        let point = |row: usize, column: usize| {
            let place =
                [column, row].map(|at| (at as f32 + 0.5) / CELLS as f32);
            self.at(&paintings.small, place)[0]
        };
        let columns = CELLS * 3 / 2;
        let mut points: Vec<f32> = (0..CELLS * columns)
            .map(|at| point(at / columns, at % columns))
            .collect();
        let most = points.len() * 99 / 100;
        let (_, most, _) = points.select_nth_unstable_by(most, f32::total_cmp);
        BRIGHT / most.max(0.01)
    }
}

/// A picture that takes its colors from a palette.
#[derive(Clone, PartialEq, Eq)]
pub struct Wallpaper {
    number: u32,
    high: usize,
    points: Vec<u8>,
}

impl Wallpaper {
    /// Paints the one with this number, so many points high. In every size it
    /// is the same picture.
    pub fn new(number: u32, paintings: &Paintings, high: usize) -> Self {
        let small = high <= HIGH / 4;
        let planes = if small {
            &paintings.small
        } else {
            &paintings.whole
        };
        let motif = (number != 0).then(|| Motif::new(number));
        let exposure = motif
            .as_ref()
            .map_or(1.0, |motif| motif.exposure(paintings));
        let point = |place: Place| {
            let [bright, color] = match &motif {
                Some(motif) => motif.at(planes, place),
                None => [planes[0].at(place), 0.0],
            };
            let bright = (bright * exposure / BRIGHTEST).min(1.0);
            [255.0 * bright, 128.0 + 127.0 * color].map(|at| at.round() as u8)
        };

        let wide = (high as f32 * WIDE) as usize;
        let mut points = vec![0; 2 * wide * high];
        let threads = thread::available_parallelism().map_or(1, usize::from);
        let threads = if small { 1 } else { threads.min(8) };
        let rows = high.div_ceil(threads);
        thread::scope(|scope| {
            for (part, points) in points.chunks_mut(2 * wide * rows).enumerate()
            {
                let point = &point;
                scope.spawn(move || {
                    for (at, of) in points.chunks_exact_mut(2).enumerate() {
                        let row = part * rows + at / wide;
                        let place = [at % wide, row]
                            .map(|at| (at as f32 + 0.5) / high as f32);
                        of.copy_from_slice(&point(place));
                    }
                });
            }
        });
        Self {
            number,
            high,
            points,
        }
    }

    /// Which one it is.
    pub fn number(&self) -> u32 {
        self.number
    }

    /// How many points lie side by side.
    pub fn wide(&self) -> usize {
        self.points.len() / 2 / self.high
    }

    /// How many rows of points it has.
    pub fn high(&self) -> usize {
        self.high
    }

    /// Two numbers for each point. The first one says how bright it is, up to
    /// [`BRIGHTEST`]. The second one says which color it takes: the first one
    /// at 128, more of the second one above and more of the third one below.
    pub fn points(&self) -> &[u8] {
        &self.points
    }

    /// The picture in the colors of a palette, with so much of it in front of
    /// the canvas, from 0 to 1. Each point has its three channels.
    ///
    /// The player's shader draws the same one, `wallpaper.wgsl`, with the same
    /// grain. Keep it without loss: a JPEG takes the grain away, and one dark
    /// tone goes to the next in steps.
    pub fn painted(&self, palette: &Palette, share: f32) -> Vec<u8> {
        let paints = palette
            .paints()
            .map(|tones| tones.map(|Rgb(tone)| tone.map(f32::from)));
        let canvas = palette.canvas.0.map(f32::from);
        let between = |one: [f32; 3], other: [f32; 3], share: f32| {
            [0, 1, 2].map(|i| one[i] + (other[i] - one[i]) * share)
        };
        let paint = |color: usize, bright: u8| {
            let tone = (PAINTS - 1) as f32 * f32::from(bright) / 255.0;
            let darker = (tone as usize).min(PAINTS - 2);
            let [one, next] = [darker, darker + 1].map(|at| paints[color][at]);
            between(one, next, tone - darker as f32)
        };
        let wide = self.wide();
        let point = |(at, point): (usize, &[u8])| {
            let color = (f32::from(point[1]) - 128.0) / 127.0;
            let other = if color > 0.0 { 1 } else { 2 };
            let [first, other] = [0, other].map(|of| paint(of, point[0]));
            let painted = between(first, other, color.abs().min(1.0));
            let grain = grain(at % wide, at / wide);
            between(canvas, painted, share)
                .map(|tone| (tone + grain).round() as u8)
        };
        let points = self.points.chunks_exact(2).enumerate();
        points.flat_map(point).collect()
    }
}

/// How much brighter or darker a point is, from -0.5 to 0.5. It hides the steps
/// from one dark tone to the next.
fn grain(x: usize, y: usize) -> f32 {
    let along = 0.067_110_56 * x as f32 + 0.005_837_15 * y as f32;
    (52.982_918 * along.fract()).fract() - 0.5
}

impl fmt::Debug for Wallpaper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Wallpaper {} ({} high)", self.number, self.high)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three paintings of waves.
    fn paintings() -> &'static Paintings {
        static PAINTINGS: LazyLock<Paintings> = LazyLock::new(|| {
            let wide = HIGH * 3 / 2;
            let painting = |start: u64| {
                let waves = Waves::new(&mut Dice::new(start), 5.0..9.0);
                let point = |at: usize| {
                    let place = [at % wide, at / wide]
                        .map(|at| at as f32 / HIGH as f32);
                    let bright = 0.17 + 0.2 * waves.at(&place.into());
                    (255.0 * bright) as u8
                };
                (0..wide * HIGH).map(point).collect()
            };
            Paintings::new([1, 2, 3].map(painting)).unwrap()
        });
        &PAINTINGS
    }

    /// How bright its points are, and which colors they take.
    fn parts(wallpaper: &Wallpaper) -> [Vec<f32>; 2] {
        [0, 1].map(|part| {
            let points = wallpaper.points().iter().skip(part).step_by(2);
            points.map(|point| f32::from(*point)).collect()
        })
    }

    /// 1 for two that are bright in the same places, and 0 for two that have
    /// nothing to do with each other.
    fn alike(one: &[f32], other: &[f32]) -> f32 {
        let around_zero = |points: &[f32]| -> Vec<f32> {
            let middle = points.iter().sum::<f32>() / points.len() as f32;
            points.iter().map(|point| point - middle).collect()
        };
        let [one, other] = [one, other].map(around_zero);
        let both = |one: &[f32], other: &[f32]| -> f32 {
            one.iter().zip(other).map(|(one, other)| one * other).sum()
        };
        both(&one, &other) / (both(&one, &one) * both(&other, &other)).sqrt()
    }

    /// The average of each square of so many points.
    fn reduced(points: &[f32], wide: usize, by: usize) -> Vec<f32> {
        let high = points.len() / wide;
        let square = |at: usize| {
            let (row, column) = (at / (wide / by), at % (wide / by));
            let rows = by * row..by * (row + 1);
            let sum: f32 = rows
                .map(|row| {
                    let start = row * wide + by * column;
                    points[start..start + by].iter().sum::<f32>()
                })
                .sum();
            sum / (by * by) as f32
        };
        (0..wide / by * (high / by)).map(square).collect()
    }

    #[test]
    fn a_number_gives_the_same_picture_in_every_size() {
        for number in [0, 1, 77, u32::MAX] {
            let new = |high| Wallpaper::new(number, paintings(), high);
            let (small, whole) = (new(64), new(HIGH));
            assert_eq!((small.wide(), small.high()), (96, 64));
            assert_eq!((whole.wide(), whole.high()), (1536, HIGH));
            assert_eq!(small, new(64));
            for (small, whole) in parts(&small).iter().zip(parts(&whole)) {
                let whole = reduced(&whole, 1536, 16);
                let off = small.iter().zip(&whole);
                let off = off.map(|(one, other)| (one - other).abs());
                let off = off.sum::<f32>() / whole.len() as f32;
                assert!(off < 3.0, "{number}: {off}");
            }
        }
    }

    #[test]
    fn each_number_gives_a_picture_of_its_own() {
        let new = |number| Wallpaper::new(number, paintings(), 48);
        let bright = (0..40).map(new).map(|new| parts(&new)[0].clone());
        let bright: Vec<_> = bright.collect();
        for (at, one) in bright.iter().enumerate() {
            for (before, other) in bright[..at].iter().enumerate() {
                let alike = alike(one, other);
                assert!(alike < 0.85, "{at} is like {before}: {alike}");
            }
        }
    }

    #[test]
    fn words_can_be_read_in_front_of_every_one() {
        for number in 1..60 {
            let new = Wallpaper::new(number, paintings(), 128);
            let [mut bright, colors] = parts(&new);
            // The brightest hundredth begins where that of the paintings does.
            bright.sort_by(f32::total_cmp);
            let most = bright[bright.len() * 99 / 100] / 255.0 * BRIGHTEST;
            assert!((most - BRIGHT).abs() < 0.02, "{number}: {most}");
            // None is almost black, and none is plain.
            let average = bright.iter().sum::<f32>() / bright.len() as f32;
            let average = average / 255.0 * BRIGHTEST;
            assert!((0.05..0.22).contains(&average), "{number}: {average}");
            // The color that somebody picked has the most room.
            let others =
                colors.iter().filter(|color| (*color - 128.0).abs() > 64.0);
            let others = others.count() as f32 / colors.len() as f32;
            assert!(others < 0.7, "{number}: {others}");
        }
    }

    #[test]
    fn the_first_one_is_a_painting_as_it_is() {
        let new = Wallpaper::new(0, paintings(), HIGH);
        let [bright, colors] = parts(&new);
        assert!(colors.iter().all(|color| *color == 128.0));
        for (is, was) in bright.iter().zip(&paintings().whole[0].points) {
            let was = f32::from(*was) / BRIGHTEST;
            assert!((is - was).abs() <= 1.0);
        }
    }

    #[test]
    fn the_others_look_different_from_each_other() {
        for number in [0, 1, 2, 3, 4, 5, 90_000] {
            let mut before = Vec::new();
            for turn in 0..10 {
                let mut all = others(number, turn).to_vec();
                assert_eq!(all, others(number, turn));
                assert!(!all.iter().any(|one| before.contains(one)));
                before.extend(all.clone());
                all.push(number);
                let lights = all.into_iter().map(Light::of);
                let lights: std::collections::HashSet<_> = lights.collect();
                assert_eq!(lights.len(), 6, "{number}, {turn}: {lights:?}");
            }
        }
    }

    #[test]
    fn a_painted_one_goes_from_the_canvas_to_the_palette() {
        let new = Wallpaper::new(5, paintings(), 64);
        let palette = Palette::DRAWN;
        let points = 96 * 64;
        let none = new.painted(&palette, 0.0);
        assert_eq!(none, palette.canvas.0.repeat(points));
        let all = new.painted(&palette, 1.0);
        let half = new.painted(&palette, 0.5);
        let [first, second, third] = palette.paints();
        let mut bright = 0.0;
        for (at, point) in new.points().chunks_exact(2).enumerate() {
            let shown =
                |picture: &[u8]| Rgb([0, 1, 2].map(|i| picture[3 * at + i]));
            // Where only one color is, it is a tone of that one.
            let tones = match point[1] {
                128 => first,
                255 => second,
                1 => third,
                _ => continue,
            };
            let tone = f32::from(point[0]) * (PAINTS - 1) as f32 / 255.0;
            let [darker, lighter] =
                [tone.floor(), tone.ceil()].map(|at| tones[at as usize].0);
            for i in 0..3 {
                let is = shown(&all).0[i];
                assert!((darker[i]..=lighter[i]).contains(&is), "{point:?}");
                let middle =
                    (f32::from(is) + f32::from(palette.canvas.0[i])) / 2.0;
                assert!((f32::from(shown(&half).0[i]) - middle).abs() <= 1.5);
            }
            bright += shown(&all).luminance();
        }
        assert!(bright > 0.0);
    }

    #[test]
    fn grain_keeps_what_is_between_two_tones() {
        for tone in [10.1, 10.25, 10.5, 10.9] {
            let points = (0..64 * 64).map(|at| grain(at % 64, at / 64));
            let all: f32 = points.map(|grain| (tone + grain).round()).sum();
            assert!((all / (64.0 * 64.0) - tone).abs() < 0.01, "{tone}");
        }
        assert!((0..64).all(|at| (10.0 + grain(at, at)).round() == 10.0));
    }

    #[test]
    fn paintings_of_another_size_are_refused() {
        let right = || vec![0; HIGH * HIGH * 3 / 2];
        assert!(Paintings::new([right(), right(), right()]).is_some());
        assert!(Paintings::new([right(), vec![0; 6], right()]).is_none());
        assert!(Paintings::new([right(), right(), Vec::new()]).is_none());
    }
}
