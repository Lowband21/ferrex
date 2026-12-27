use super::config::MotionControllerConfig;
use crate::{
    domains::ui::views::virtual_carousel::animator::SnapAnimator,
    infra::runtime_config::EasingKind,
};
use std::time::Instant;

#[derive(Debug, Default, Clone)]
pub struct MotionController {
    /// Configuration for the scroller; determines ramp/decay and rates.
    cfg: MotionControllerConfig,
    /// Whether the scroller is engaged (holding or decaying)
    active: bool,
    /// Whether a key is currently held
    holding: bool,
    /// Scroll direction: +1 for down, -1 for up, 0 for none
    dir: i32,
    /// Current velocity in px/s (signed)
    v: f32,
    /// Last tick time
    last_tick: Option<Instant>,
    /// Start of holding (for optional easing)
    hold_started: Option<Instant>,
    /// Boost mode active (e.g., Shift pressed)
    boost_active: bool,
    /// Where a list of rows is now, and where the last press found it
    at: f32,
    from: f32,
    /// Brings it to rest on a row
    rest: SnapAnimator,
}

impl MotionController {
    /// Create with default config tuned for grid (backward compatible).
    pub fn new() -> Self {
        Self {
            cfg: MotionControllerConfig::default(),
            ..Default::default()
        }
    }

    /// Create with custom kinetic configuration (for carousels or other contexts).
    pub fn new_with_config(cfg: MotionControllerConfig) -> Self {
        Self {
            cfg,
            ..Default::default()
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn start(&mut self, dir: i32) {
        let now = Instant::now();
        let new_dir = dir.signum().clamp(-1, 1);
        // Ignore auto-repeat KeyPressed while already holding the same direction
        if self.active && self.holding && self.dir == new_dir {
            return;
        }

        self.active = true;
        // If direction changed while holding, reset velocity for a clean ramp
        if self.dir != new_dir {
            self.v = 0.0;
        }
        self.holding = true;
        self.dir = new_dir;
        // Initialize timing for ramp and integration
        self.last_tick = Some(now);
        self.hold_started = Some(now);
    }

    /// Starts through a list of rows that stands at `y`.
    pub fn start_rows(&mut self, dir: i32, y: f32) {
        if !self.active {
            self.at = y;
        }
        // Quick presses add up: the next one counts from where the list was
        // still going.
        let going = self.rest.needs_frame().then(|| self.rest.target());
        self.from = going.unwrap_or(y);
        self.rest.cancel();
        self.start(dir);
    }

    pub fn stop_holding(&mut self, _dir: i32) {
        // Only transition to decay; keep active until velocity drops to near-zero
        self.holding = false;
        // keep self.active true; tick() will turn it off when velocity is small
    }

    /// Immediately cancel any kinetic motion and decay.
    ///
    /// Useful for contexts that transition to a different motion mode on
    /// key release (e.g., snapping a carousel to the nearest index), where
    /// continued kinetic decay would conflict with the follow-up animation.
    pub fn abort(&mut self) {
        self.active = false;
        self.holding = false;
        self.v = 0.0;
        self.rest.cancel();
    }

    pub fn set_boost(&mut self, active: bool) {
        self.boost_active = active;
    }

    /// Advance the scroller by dt and return the new absolute offset if movement occurs.
    /// Returns None if inactive or no meaningful change.
    /// Advance the scroller by dt and return the new absolute offset if movement occurs.
    /// The `unit_size` is the height of a grid row or the width+spacing stride of a carousel item.
    pub fn tick(
        &mut self,
        current_offset: f32,
        unit_size: f32,
        max_scroll: f32,
    ) -> Option<f32> {
        if !self.active {
            return None;
        }

        let now = Instant::now();
        let last = self.last_tick.unwrap_or(now);
        let dt = now.saturating_duration_since(last);
        self.last_tick = Some(now);

        if dt.is_zero() {
            return None;
        }

        // Convert to seconds
        let dt_s = dt.as_secs_f32();

        if self.holding {
            // Target rows/s ramps from BASE -> MAX using easing over a ramp duration.
            let hold_elapsed_ms = self
                .hold_started
                .map(|t| t.elapsed().as_millis() as u64)
                .unwrap_or(0);
            let ramp = self.cfg.ramp_ms.max(1) as f32;
            let mut t = (hold_elapsed_ms as f32 / ramp).clamp(0.0, 1.0);
            t = apply_easing(t, self.cfg.easing_kind);
            let max_ups = self
                .boosted_max_units_per_s()
                .max(self.cfg.base_units_per_s);
            let target_ups = self.cfg.base_units_per_s
                + (max_ups - self.cfg.base_units_per_s) * t;
            let target_mag = target_ups * unit_size; // DIP/s from units/s
            let target = (self.dir as f32) * target_mag;

            // Time-constant filter to smoothly approach target
            let tau = self.accel_tau_secs();
            let alpha = 1.0 - (-dt_s / tau).exp();
            self.v += (target - self.v) * alpha;
        } else {
            // Decay exponentially toward zero
            let tau = (self.cfg.decay_tau_ms.max(1) as f32) / 1000.0;
            let decay = (-dt_s / tau).exp();
            self.v *= decay;
        }

        // Clamp velocity against max allowed speed, but only when accelerating.
        // When boost is released, we want velocity to decay smoothly via the
        // time-constant filter rather than snapping down instantly.
        let max_speed = self
            .boosted_max_units_per_s()
            .max(self.cfg.base_units_per_s)
            * unit_size;
        let target_mag = (self.dir as f32) * max_speed;
        let accelerating_past_limit =
            (self.v - target_mag).signum() == self.dir as f32;
        if self.v.abs() > max_speed && accelerating_past_limit {
            self.v = self.v.signum() * max_speed;
        }

        // If very slow, stop completely
        if self.v.abs() <= (self.cfg.min_units_per_s_stop * unit_size)
            && !self.holding
        {
            self.active = false;
            self.v = 0.0;
            return None;
        }

        // Integrate position
        let mut next = current_offset + self.v * dt_s;
        if next < 0.0 {
            next = 0.0;
            if !self.holding {
                self.active = false;
                self.v = 0.0;
            } else {
                // Bounce off bound slightly by resetting velocity
                self.v = 0.0;
            }
        } else if next > max_scroll {
            next = max_scroll;
            if !self.holding {
                self.active = false;
                self.v = 0.0;
            } else {
                self.v = 0.0;
            }
        }

        // Avoid tiny movements
        if (next - current_offset).abs() < 0.5 {
            return None;
        }

        Some(next)
    }

    /// Where the list is at `now`. It glides while the key is held. Then it
    /// goes on to the next row and rests there, so that a short press moves it
    /// by one. With `still` it goes from row to row without a way between.
    pub fn tick_rows(
        &mut self,
        now: Instant,
        row: f32,
        end: f32,
        still: bool,
    ) -> f32 {
        if self.holding {
            self.at += self.glide(now, row);
        }
        self.at = self.at.clamp(0.0, end);
        // Rows in the direction of the key. Nobody sees a hundredth of one.
        let dir = self.dir as f32;
        let ahead = |y: f32| dir * y / row;
        let next = (ahead(self.at) - 0.01)
            .ceil()
            .max((ahead(self.from) + 0.01).floor() + 1.0);
        let next = (dir * next * row).clamp(0.0, end);
        let shown = if still {
            next
        } else if self.holding {
            self.at
        } else {
            if !self.rest.needs_frame() {
                let ms = self.cfg.decay_tau_ms;
                let easing = EasingKind::EaseOut.to_u8();
                self.rest.start_at(self.at, next, ms, easing, now);
            }
            self.at = self.rest.tick_at(now).unwrap_or(next);
            self.at
        };
        let edge = if self.dir < 0 { 0.0 } else { end };
        if shown == edge || !(self.holding || self.rest.needs_frame()) {
            self.abort();
        }
        shown
    }

    /// How far a held key moved the list since the last frame.
    fn glide(&mut self, now: Instant, unit_size: f32) -> f32 {
        let last = self.last_tick.replace(now).unwrap_or(now);
        let dt = now.saturating_duration_since(last);

        // Clamp dt to ~33ms (30fps floor) to prevent velocity spikes on frame drops
        let dt_s = dt.as_secs_f32().min(0.033);

        // Target rows/s ramps from BASE -> MAX using easing over a ramp
        // duration.
        let hold_elapsed_ms = self
            .hold_started
            .map(|t| now.saturating_duration_since(t).as_millis() as u64)
            .unwrap_or(0);
        let ramp = self.cfg.ramp_ms.max(1) as f32;
        let mut t = (hold_elapsed_ms as f32 / ramp).clamp(0.0, 1.0);
        t = apply_easing(t, self.cfg.easing_kind);
        let max_ups = self
            .boosted_max_units_per_s()
            .max(self.cfg.base_units_per_s);
        let target_ups = self.cfg.base_units_per_s
            + (max_ups - self.cfg.base_units_per_s) * t;
        let target_mag = target_ups * unit_size;
        let target = (self.dir as f32) * target_mag;

        // Time-constant filter to smoothly approach target
        let tau = self.accel_tau_secs();
        let alpha = 1.0 - (-dt_s / tau).exp();
        self.v += (target - self.v) * alpha;

        // Clamp velocity against max allowed speed, but only when accelerating.
        // When boost is released, we want velocity to decay smoothly via the
        // time-constant filter rather than snapping down instantly.
        let max_speed = self
            .boosted_max_units_per_s()
            .max(self.cfg.base_units_per_s)
            * unit_size;
        let target_mag = (self.dir as f32) * max_speed;
        let accelerating_past_limit =
            (self.v - target_mag).signum() == self.dir as f32;
        if self.v.abs() > max_speed && accelerating_past_limit {
            self.v = self.v.signum() * max_speed;
        }

        self.v * dt_s
    }
}

fn apply_easing(t: f32, kind: u8) -> f32 {
    match kind {
        1 => t * t,                       // EaseIn (quad)
        2 => 1.0 - (1.0 - t) * (1.0 - t), // EaseOut (quad)
        3 => {
            if t < 0.5 {
                2.0 * t * t
            } else {
                1.0 - 2.0 * (1.0 - t) * (1.0 - t)
            }
        } // EaseInOut (quad)
        _ => t,                           // Linear
    }
}

impl MotionController {
    /// Effective acceleration time constant in seconds.
    fn accel_tau_secs(&self) -> f32 {
        if self.cfg.accel_tau_ms > 0 {
            (self.cfg.accel_tau_ms as f32) / 1000.0
        } else {
            let ramp_s = (self.cfg.ramp_ms.max(1) as f32) / 1000.0;
            (ramp_s * self.cfg.accel_tau_to_ramp_ratio).max(0.05)
        }
    }

    fn boosted_max_units_per_s(&self) -> f32 {
        let base_max = self.cfg.max_units_per_s;
        if self.boost_active {
            base_max * self.cfg.boost_multiplier
        } else {
            base_max
        }
    }

    /// Access current config.
    pub fn config(&self) -> MotionControllerConfig {
        self.cfg
    }

    /// Replace configuration at runtime (takes effect on next tick).
    pub fn set_config(&mut self, cfg: MotionControllerConfig) {
        self.cfg = cfg;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const ROW: f32 = 340.0;
    const END: f32 = 40.5 * ROW;

    /// Every place that the list takes from the press of a key on until it
    /// rests again.
    fn places(
        motion: &mut MotionController,
        dir: i32,
        y: f32,
        held: u64,
        still: bool,
    ) -> Vec<f32> {
        motion.start_rows(dir, y);
        let pressed = Instant::now();
        let mut places = vec![];
        for ms in (0..).step_by(16) {
            if ms >= held {
                motion.stop_holding(dir);
            }
            let now = pressed + Duration::from_millis(ms);
            places.push(motion.tick_rows(now, ROW, END, still));
            if !motion.is_active() {
                break;
            }
            assert!(ms < 60_000, "it never comes to rest");
        }
        places
    }

    fn on_a_row(y: f32) -> bool {
        (y / ROW - (y / ROW).round()).abs() < 0.001
    }

    #[test]
    fn a_short_press_goes_to_the_next_row() {
        for still in [false, true] {
            for (dir, from, to) in [
                (1, 0.0, 1.0),
                (1, 2.3, 3.0),
                (-1, 2.3, 2.0),
                (-1, 3.0, 2.0),
                (-1, 0.0, 0.0),
                (1, 40.2, 40.5),
                (-1, 40.5, 40.0),
            ] {
                // Even one that is over before the next frame.
                for held in [0, 90] {
                    let mut motion = MotionController::new();
                    let places =
                        places(&mut motion, dir, from * ROW, held, still);
                    let last = places.last().unwrap() / ROW;
                    assert!(
                        (last - to).abs() < 0.001,
                        "{dir} from {from}: {last} instead of {to}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_held_key_glides_and_comes_to_rest_on_a_row() {
        let mut motion = MotionController::new();
        let places = places(&mut motion, 1, 0.0, 2_000, false);
        assert!(places.is_sorted(), "it never goes back: {places:?}");
        let held = &places[..2_000 / 16];
        let top = motion.config().max_units_per_s * ROW * 0.016;
        let steps = held.windows(2).map(|two| two[1] - two[0]);
        assert!(steps.clone().all(|step| step <= top + 0.1), "{held:?}");
        assert!(steps.filter(|step| *step > 0.0).count() > 100);
        let last = *places.last().unwrap();
        assert!(on_a_row(last) && last > 3.0 * ROW, "{last}");
    }

    #[test]
    fn with_less_motion_there_is_nothing_between_two_rows() {
        let mut motion = MotionController::new();
        let places = places(&mut motion, 1, 0.0, 2_000, true);
        assert!(places.iter().copied().all(on_a_row), "{places:?}");
        assert!(places.is_sorted() && *places.last().unwrap() > 3.0 * ROW);
        // The next row is there at once.
        assert_eq!(places[0], ROW);
    }

    #[test]
    fn quick_presses_add_up() {
        let mut motion = MotionController::new();
        let mut now = Instant::now();
        let mut y = 0.0;
        for _ in 0..3 {
            motion.start_rows(1, y);
            motion.stop_holding(1);
            for _ in 0..4 {
                now += Duration::from_millis(16);
                y = motion.tick_rows(now, ROW, END, false);
            }
            assert!(motion.is_active(), "it is still on its way");
        }
        now += Duration::from_secs(1);
        assert_eq!(motion.tick_rows(now, ROW, END, false), 3.0 * ROW);
        assert!(!motion.is_active());
    }
}
