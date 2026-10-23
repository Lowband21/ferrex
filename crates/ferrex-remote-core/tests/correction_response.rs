//! Observed native convergence counterexample; model response is source proof only.
use ferrex_remote_core::{
    timeline::{Correction, correction},
    wire::{PlaybackTimeline, Rendering, Role, ServerFrame},
};
use std::collections::VecDeque;
use uuid::Uuid;
#[test]
fn native_quantized_fifty_ms_offset_converges_without_slow_floor_or_runaway() {
    let f: serde_json::Value = serde_json::from_str(include_str!(
        "../../../fixtures/remote/correction-response-v1.json"
    ))
    .unwrap();
    let get = |key: &str| f[key].as_u64().unwrap();
    let step = get("sample_step_us");
    let quantum = get("native_position_quantum_us");
    for initial in f["initial_error_us"].as_array().unwrap() {
        let initial = initial.as_i64().unwrap();
        let mut position = 10_000_000 - initial;
        let leader = PlaybackTimeline {
            clock_id: Uuid::nil(),
            anchor_us: 0,
            position_us: 10_000_000,
            rate_ppm: 1_000_000,
        };
        let mut delay = VecDeque::from(vec![
            1_000_000_i32;
            get("actuation_delay_samples")
                as usize
        ]);
        let mut actual_rate = 1_000_000;
        let mut aligned = None;
        let mut alignment = ferrex_remote_core::timeline::Alignment::default();
        let frames: Vec<ServerFrame> = serde_json::from_str(include_str!(
            "../../../fixtures/remote/server-v1.json"
        ))
        .unwrap();
        let mut leader_session = frames
            .into_iter()
            .find_map(|f| {
                if let ServerFrame::Roster(r) = f {
                    r.devices[0].state.session.clone()
                } else {
                    None
                }
            })
            .unwrap();
        leader_session.timeline = leader;
        leader_session.role = Role::Leader;
        leader_session.rendering = Rendering::Playing;
        let mut max_after_convergence = 0;
        for t in (0..get("simulation_us")).step_by(step as usize) {
            let observed = (position / quantum as i64 * quantum as i64) as u64;
            let follower = PlaybackTimeline {
                anchor_us: t,
                position_us: observed,
                rate_ppm: actual_rate,
                ..leader
            };
            let error = leader.position_at(t).abs_diff(observed);
            let mut native_session = leader_session.clone();
            native_session.role = Role::Follower;
            native_session.timeline = follower;
            if alignment.observe(&leader_session, &native_session, 500)
                && aligned.is_none()
            {
                aligned = Some(t);
            }
            let rate = match correction(leader, follower, t).unwrap() {
                Correction::None => 1_000_000,
                Correction::Rate { ppm } => ppm,
                Correction::Seek { .. } => {
                    panic!("native50ms drift must not need a seek")
                }
            };
            assert!((970_000..=1_030_000).contains(&rate));
            if t >= get("aligned_by_us") {
                max_after_convergence = max_after_convergence.max(error);
            }
            delay.push_back(rate);
            actual_rate = delay.pop_front().unwrap();
            position += step as i64 * actual_rate as i64 / 1_000_000;
        }
        assert!(
            aligned.is_some_and(|t| t <= get("aligned_by_us")),
            "observed46600us offset must not spend six seconds at the correction floor: {aligned:?}"
        );
        assert!(
            max_after_convergence < 15_000 + quantum,
            "native quantization must not cause runaway/oscillation after alignment"
        );
    }
}
