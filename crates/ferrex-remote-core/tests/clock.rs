//! How well a screen knows the clock of its server over a home network.
use ferrex_remote_core::timeline::ClockSync;
use uuid::Uuid;

const BOOT: Uuid = Uuid::from_u128(1);
const SECOND: u64 = 1_000_000;

struct Network {
    random: u64,
    /// What a way takes at least and waits on average, in microseconds.
    least: f64,
    waits: f64,
    /// How often it is held up for longer.
    held: f64,
}
impl Network {
    fn chance(&mut self) -> f64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random >> 11) as f64 / (1u64 << 53) as f64
    }
    fn way(&mut self) -> u64 {
        let wait = -self.waits * (1.0 - self.chance()).ln();
        let held = if self.chance() < self.held {
            5_000.0 + 35_000.0 * self.chance()
        } else {
            0.0
        };
        (self.least + wait + held) as u64
    }
}

/// A server whose clock runs `ppm` faster and is a minute ahead.
fn server(client: u64, ppm: f64) -> u64 {
    client + 60 * SECOND + (client as f64 * ppm / 1e6) as u64
}

fn ping(clock: &mut ClockSync, network: &mut Network, at: u64, ppm: f64) {
    let (up, down) = (network.way(), network.way());
    let heard = server(at + up, ppm);
    assert!(clock.observe(BOOT, at, heard, heard + 40, at + up + down + 40));
}

fn errors(mut network: Network, ppm: f64) -> Vec<u64> {
    let mut clock = ClockSync::default();
    let mut errors = Vec::new();
    for second in 0..1_800 {
        ping(&mut clock, &mut network, second * SECOND, ppm);
        if second > 60 {
            let now = second * SECOND + 900_000;
            let known = clock.server_us(now).unwrap();
            errors.push(known.abs_diff(server(now, ppm)));
        }
    }
    errors.sort_unstable();
    errors
}

#[test]
fn a_busy_home_network_hardly_moves_the_clock() {
    for (least, waits, held, most) in [
        (150.0, 60.0, 0.0, 60),
        (1_000.0, 1_200.0, 0.02, 400),
        (1_500.0, 5_000.0, 0.08, 1_300),
        (2_000.0, 15_000.0, 0.15, 3_800),
    ] {
        for (seed, ppm) in [(3, 0.0), (5, 40.0), (7, -60.0)] {
            let network = Network {
                random: seed,
                least,
                waits,
                held,
            };
            let errors = errors(network, ppm);
            let p95 = errors[errors.len() * 95 / 100];
            eprintln!("waits {waits} us, {ppm} ppm: 95 % within {p95} us");
            assert!(p95 < most, "{waits} {ppm}: {p95}");
        }
    }
}

/// On Linux the clock of a laptop stands still while it sleeps. If its
/// connection outlives that, nothing from before is true any more.
#[test]
fn a_clock_that_slept_is_not_believed_for_another_minute() {
    let mut network = Network {
        random: 11,
        least: 1_000.0,
        waits: 1_200.0,
        held: 0.02,
    };
    let mut clock = ClockSync::default();
    for second in 0..90 {
        ping(&mut clock, &mut network, second * SECOND, 20.0);
    }
    // Forty seconds pass for the server and none here.
    let slept = |client: u64| server(client, 20.0) + 40 * SECOND;
    let at = 90 * SECOND;
    let heard = slept(at + 2_000);
    clock.observe(BOOT, at, heard, heard + 40, at + 4_040);
    let now = at + 500_000;
    assert!(clock.server_us(now).unwrap().abs_diff(slept(now)) < 2_500);
}
