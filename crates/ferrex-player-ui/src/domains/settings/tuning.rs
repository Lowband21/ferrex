//! Amounts that the app chooses well by itself, and that somebody may still
//! want to set: the skip lengths, the limits of the caches, and how lists
//! move and load.

// One table converts every kind of number, those that need it not too.
#![allow(clippy::unnecessary_cast)]

use crate::infra::{runtime_config::RuntimeConfig, units::ByteSize};
use std::ops::RangeInclusive;

/// One such amount.
pub struct Tuning {
    pub name: &'static str,
    pub help: &'static str,
    pub unit: &'static str,
    pub range: RangeInclusive<f32>,
    pub step: f32,
    read: fn(&RuntimeConfig) -> f32,
    set: fn(&mut RuntimeConfig, Option<f32>),
    is_set: fn(&RuntimeConfig) -> bool,
}

impl std::fmt::Debug for Tuning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Tuning({})", self.name)
    }
}

impl Tuning {
    /// What counts now.
    pub fn amount(&self, config: &RuntimeConfig) -> f32 {
        (self.read)(config)
    }

    /// What the app chooses by itself.
    pub fn usual(&self) -> f32 {
        (self.read)(&RuntimeConfig::default())
    }

    pub fn is_set(&self, config: &RuntimeConfig) -> bool {
        (self.is_set)(config)
    }

    /// Whether it limits a cache, which may then have to drop something.
    pub fn limits_a_cache(&self) -> bool {
        CACHES.iter().any(|one| std::ptr::eq(one, self))
    }

    /// Sets it, or leaves it to the app again.
    pub fn set(&self, config: &mut RuntimeConfig, amount: Option<f32>) {
        (self.set)(config, amount);
    }

    /// An amount with its unit, such as "0.5 rows/s", "4 rows/s" or "1 day".
    pub fn say(&self, amount: f32) -> String {
        let (mut digits, mut step) = (0, self.step);
        while digits < 3 && (step - step.round()).abs() > 0.0001 {
            step *= 10.0;
            digits += 1;
        }
        let mut amount = format!("{amount:.digits$}");
        if digits > 0 {
            let exact = amount.trim_end_matches('0').trim_end_matches('.');
            let exact = exact.len();
            amount.truncate(exact);
        }
        match self.unit {
            "%" => format!("{amount}%"),
            // The short ones, such as "ms", are the same for one and many.
            unit if amount == "1" && unit.len() > 2 => {
                format!("1 {}", unit.replacen('s', "", 1))
            }
            unit => format!("{amount} {unit}"),
        }
    }
}

/// `$unit` is how much of the stored value one shown step stands for.
macro_rules! tuning {
    (
        $field:ident: $kind:ty, $scale:literal, $range:expr, $step:literal,
        $unit:literal, $name:literal, $help:literal $(,)?
    ) => {
        Tuning {
            name: $name,
            help: $help,
            unit: $unit,
            range: $range,
            step: $step,
            read: |config| config.$field() as f32 / $scale,
            set: |config, amount| {
                config.$field = amount.map(|amount| (amount * $scale) as $kind);
            },
            is_set: |config| config.$field.is_some(),
        }
    };
}

/// How far the arrow keys skip.
pub static SKIP_BACK: Tuning = tuning!(
    seek_backward_coarse: f64, 1.0, 5.0..=120.0, 1.0,
    "s", "Back", "With the left arrow key.",
);
pub static SKIP_FORWARD: Tuning = tuning!(
    seek_forward_coarse: f64, 1.0, 5.0..=120.0, 1.0,
    "s", "Forward", "With the right arrow key.",
);
/// How far they skip together with Shift.
pub static NUDGE_BACK: Tuning = tuning!(
    seek_backward_fine: f64, 1.0, 1.0..=60.0, 1.0,
    "s", "Back", "With Shift and the left arrow key.",
);
pub static NUDGE_FORWARD: Tuning = tuning!(
    seek_forward_fine: f64, 1.0, 1.0..=60.0, 1.0,
    "s", "Forward", "With Shift and the right arrow key.",
);

/// How much the app keeps, and for how long.
pub static CACHES: [Tuning; 3] = [
    Tuning {
        name: "Pictures in memory",
        help: "Posters that are ready at once.",
        unit: "GB",
        range: 0.25..=8.0,
        step: 0.25,
        read: |config| {
            config.image_cache_ram_max_bytes().as_mib() as f32 / 1024.0
        },
        set: |config, amount| {
            config.image_cache_ram_max_bytes = amount.map(gigabytes);
        },
        is_set: |config| config.image_cache_ram_max_bytes.is_some(),
    },
    Tuning {
        name: "Pictures on disk",
        help: "Posters that need not come from the server again.",
        unit: "GB",
        range: 1.0..=64.0,
        step: 1.0,
        read: |config| {
            config.image_cache_disk_max_bytes().as_mib() as f32 / 1024.0
        },
        set: |config, amount| {
            config.image_cache_disk_max_bytes = amount.map(gigabytes);
        },
        is_set: |config| config.image_cache_disk_max_bytes.is_some(),
    },
    tuning!(
        image_cache_disk_ttl_days: u64, 1.0, 1.0..=90.0, 1.0,
        "days", "Keep them for",
        "What nobody looked at for so long leaves the disk.",
    ),
];

fn gigabytes(amount: f32) -> ByteSize {
    ByteSize::from_mib((amount * 1024.0) as u64)
}

/// Amounts that only matter to somebody who is after one more percent.
pub static FINE: [(&str, &str, &[Tuning]); 5] = [
    (
        "Through a grid",
        "While an arrow key is held in a library",
        &[
            tuning!(
                scroll_base_velocity: f32, 1.0, 0.5..=5.0, 0.05,
                "rows/s", "Speed at first", "How fast it starts to move.",
            ),
            tuning!(
                scroll_max_velocity: f32, 1.0, 2.0..=20.0, 0.5,
                "rows/s", "Top speed", "It does not get faster than this.",
            ),
            tuning!(
                scroll_ramp_ms: u64, 1.0, 100.0..=2000.0, 50.0,
                "ms", "Time to top speed", "A short one feels impatient.",
            ),
            tuning!(
                scroll_boost_multiplier: f32, 1.0, 1.0..=5.0, 0.1,
                "times", "With Shift", "How much faster it moves then.",
            ),
            tuning!(
                scroll_decay_tau_ms: u64, 1.0, 50.0..=500.0, 10.0,
                "ms", "Coasting", "How long it rolls on after the key.",
            ),
            tuning!(
                scroll_debounce_ms: u64, 1.0, 10.0..=200.0, 5.0,
                "ms", "Counts as still", "After no movement for this long.",
            ),
        ],
    ),
    (
        "Along a row",
        "While an arrow key is held in a row of posters",
        &[
            tuning!(
                carousel_base_velocity: f32, 1.0, 0.5..=5.0, 0.05,
                "titles/s", "Speed at first", "How fast it starts to move.",
            ),
            tuning!(
                carousel_max_velocity: f32, 1.0, 2.0..=20.0, 0.5,
                "titles/s", "Top speed", "It does not get faster than this.",
            ),
            tuning!(
                carousel_ramp_ms: u64, 1.0, 100.0..=2000.0, 50.0,
                "ms", "Time to top speed", "A short one feels impatient.",
            ),
            tuning!(
                carousel_boost_multiplier: f32, 1.0, 1.0..=5.0, 0.1,
                "times", "With Shift", "How much faster it moves then.",
            ),
            tuning!(
                carousel_decay_tau_ms: u64, 1.0, 50.0..=500.0, 10.0,
                "ms", "Coasting", "How long it rolls on after the key.",
            ),
        ],
    ),
    (
        "Coming to rest",
        "How a row lines up with its edge",
        &[
            tuning!(
                snap_item_duration_ms: u64, 1.0, 50.0..=500.0, 10.0,
                "ms", "By one title", "After a short press of a key.",
            ),
            tuning!(
                snap_page_duration_ms: u64, 1.0, 100.0..=800.0, 10.0,
                "ms", "By a page", "After a press of an arrow on the row.",
            ),
            tuning!(
                snap_hold_threshold_ms: u64, 1.0, 50.0..=500.0, 10.0,
                "ms", "A long press", "A key held longer than this keeps going.",
            ),
            tuning!(
                snap_epsilon_fraction: f32, 0.01, 0.1..=10.0, 0.1,
                "%", "Close enough",
                "How much of a poster it may be off and count as in line.",
            ),
        ],
    ),
    (
        "Fading and moving",
        "Reduce poster motion turns most of it off",
        &[
            tuning!(
                animation_default_duration_ms: u64, 1.0, 50.0..=1000.0, 10.0,
                "ms", "Changes", "How long most of them take on screen.",
            ),
            tuning!(
                animation_texture_fade_initial_ms: u64, 1.0, 0.0..=500.0,
                10.0, "ms", "First posters", "How long they take to appear.",
            ),
            tuning!(
                animation_texture_fade_ms: u64, 1.0, 50.0..=500.0, 10.0,
                "ms", "Later posters", "How long they take to appear.",
            ),
        ],
    ),
    (
        "Loading ahead",
        "More of it needs more memory",
        &[
            tuning!(
                prefetch_rows_above: usize, 1.0, 0.0..=10.0, 1.0,
                "rows", "Above a grid", "Posters that are ready before you scroll.",
            ),
            tuning!(
                prefetch_rows_below: usize, 1.0, 0.0..=10.0, 1.0,
                "rows", "Below a grid", "Posters that are ready before you scroll.",
            ),
            tuning!(
                carousel_prefetch_items: usize, 1.0, 1.0..=20.0, 1.0,
                "titles", "Beside a row", "Posters that load right away.",
            ),
            tuning!(
                carousel_background_items: usize, 1.0, 0.0..=32.0, 1.0,
                "titles", "Farther along a row",
                "Posters that load once the others are there.",
            ),
            tuning!(
                keep_alive_ms: u64, 1000.0, 1.0..=30.0, 1.0,
                "s", "Ready to move",
                "How long the app keeps drawing after the last movement.",
            ),
        ],
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> impl Iterator<Item = &'static Tuning> {
        let skips = [&SKIP_BACK, &SKIP_FORWARD, &NUDGE_BACK, &NUDGE_FORWARD];
        let fine = FINE.iter().flat_map(|(_, _, tunings)| *tunings);
        skips.into_iter().chain(&CACHES).chain(fine)
    }

    #[test]
    fn what_is_set_is_read_back_and_can_be_left_to_the_app() {
        for tuning in all() {
            let mut config = RuntimeConfig::default();
            assert!(!tuning.is_set(&config), "{tuning:?}");
            assert!(tuning.range.contains(&tuning.usual()), "{tuning:?}");
            for amount in [*tuning.range.start(), *tuning.range.end()] {
                tuning.set(&mut config, Some(amount));
                assert!(tuning.is_set(&config));
                let read = tuning.amount(&config);
                assert!((read - amount).abs() < 0.001, "{tuning:?}: {read}");
            }
            tuning.set(&mut config, None);
            assert!(!tuning.is_set(&config));
            assert_eq!(tuning.amount(&config), tuning.usual());
        }
    }

    #[test]
    fn every_amount_has_a_control_of_its_own() {
        let mut config = RuntimeConfig::default();
        for tuning in all() {
            tuning.set(&mut config, Some(*tuning.range.end()));
        }
        for tuning in all() {
            assert_eq!(tuning.amount(&config), *tuning.range.end());
        }
    }

    #[test]
    fn a_skip_can_have_any_number_of_seconds() {
        for tuning in [&SKIP_BACK, &SKIP_FORWARD] {
            for seconds in [8.0, 12.0] {
                assert_eq!(seconds % tuning.step, 0.0, "{tuning:?}");
            }
        }
    }

    #[test]
    fn amounts_are_said_as_exactly_as_they_are_set() {
        assert_eq!(SKIP_BACK.say(20.0), "20 s");
        assert_eq!(CACHES[0].say(1.25), "1.25 GB");
        assert_eq!(CACHES[0].say(1.0), "1 GB");
        assert_eq!(CACHES[2].say(1.0), "1 day");
        assert_eq!(FINE[0].2[0].say(0.5), "0.5 rows/s");
        assert_eq!(FINE[0].2[1].say(10.0), "10 rows/s");
        assert_eq!(FINE[2].2[3].say(1.6), "1.6%");
    }
}
