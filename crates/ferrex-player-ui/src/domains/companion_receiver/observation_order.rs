//! Receiver publication counters and server canonical cursors are independent.
//! Native stamps order negotiated frames; expected-cursor checks still require
//! the caller's exact fence/context, fresh permit and sealed native witness.
use ferrex_core::api::types::companion::connected::*;

fn number(value: u64) -> bool {
    value > 0 && value <= i64::MAX as u64
}
fn valid_frame(snapshot: &ReceiverSnapshot) -> bool {
    number(snapshot.sequence)
        && number(snapshot.fence.local_generation)
        && snapshot.native_observation_revision.is_none_or(number)
}

pub(super) fn reaches_expected(
    snapshot: &ReceiverSnapshot,
    cursor: u64,
) -> bool {
    valid_frame(snapshot)
        && number(cursor)
        && (snapshot.native_observation_revision.is_some()
            || snapshot.sequence >= cursor)
}
pub(super) fn advances_expected(
    snapshot: &ReceiverSnapshot,
    cursor: u64,
) -> bool {
    valid_frame(snapshot)
        && number(cursor)
        && (snapshot.native_observation_revision.is_some()
            || snapshot.sequence > cursor)
}

pub(super) fn observed_after(
    current: &ReceiverSnapshot,
    previous: &ReceiverSnapshot,
) -> bool {
    if !valid_frame(current) || !valid_frame(previous) {
        return false;
    }
    match (
        current.native_observation_revision,
        previous.native_observation_revision,
    ) {
        (Some(next), Some(old)) => {
            if current.fence.incarnation != previous.fence.incarnation
                || current.fence.control_epoch < previous.fence.control_epoch
                || current.fence.local_generation
                    < previous.fence.local_generation
            {
                return false;
            }
            if current.fence.local_generation == previous.fence.local_generation
            {
                if next < old
                    || (next == old && !same_native_frame(current, previous))
                {
                    return false;
                }
                match (&current.position, &previous.position) {
                    (None, Some(_)) => return false,
                    (Some(next), Some(old))
                        if next.event_sequence < old.event_sequence
                            || (next.event_sequence == old.event_sequence
                                && next != old) =>
                    {
                        return false;
                    }
                    _ => {}
                }
            }
            current.fence != previous.fence || next != old
        }
        (None, Some(_)) => false, // omission cannot supersede stamped facts
        _ => current.sequence > previous.sequence,
    }
}

/// Only shared native facts participate in equality. Authority and delivery
/// counters do not create another native observation.
pub(super) fn same_native_frame(
    a: &ReceiverSnapshot,
    b: &ReceiverSnapshot,
) -> bool {
    a.fence.incarnation == b.fence.incarnation
        && a.fence.local_generation == b.fence.local_generation
        && a.context == b.context
        && a.state == b.state
        && a.position == b.position
        && a.volume == b.volume
        && a.audio_tracks == b.audio_tracks
        && a.subtitle_tracks == b.subtitle_tracks
        && a.selected_audio == b.selected_audio
        && a.selected_subtitle == b.selected_subtitle
        && a.capabilities == b.capabilities
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame() -> ReceiverSnapshot {
        let mut frame =
            super::super::journal::historical_boundary_source().snapshot;
        frame.native_observation_revision = Some(10);
        frame.fence.local_generation = 2;
        frame.fence.control_epoch = 3;
        frame.sequence = 100;
        frame.state = RuntimeState::Paused;
        frame.position = Some(ConfirmedPosition {
            event_sequence: 7,
            position_ms: 1200,
            duration_ms: None,
        });
        frame
    }
    #[test]
    fn stamped_expected_cursor_is_not_a_local_counter_but_legacy_cursor_is() {
        let mut current = frame();
        current.sequence = 2;
        assert!(reaches_expected(&current, 10_000));
        assert!(advances_expected(&current, 10_000));
        for invalid in [0, i64::MAX as u64 + 1] {
            current.native_observation_revision = Some(invalid);
            assert!(!reaches_expected(&current, 10_000));
            assert!(!advances_expected(&current, 10_000));
        }
        current.native_observation_revision = None;
        assert!(!reaches_expected(&current, 10_000));
        assert!(!advances_expected(&current, 10_000));
        assert!(reaches_expected(&current, 2));
        assert!(!advances_expected(&current, 2));
        assert!(advances_expected(&current, 1));
    }
    #[test]
    fn stamped_frame_order_ignores_transport_counts_and_preserves_native_fences()
     {
        let previous = frame();
        let mut next = previous.clone();
        next.sequence = 1;
        next.native_observation_revision = Some(11);
        next.state = RuntimeState::Playing;
        assert!(observed_after(&next, &previous));
        let admitted = next.clone();
        next.sequence = 100_000;
        next.native_observation_revision = Some(9);
        assert!(!observed_after(&next, &previous));
        next.native_observation_revision = Some(10);
        assert!(
            !observed_after(&next, &previous),
            "equal stamp cannot rewrite state"
        );
        next = previous.clone();
        next.sequence += 1;
        assert!(
            !observed_after(&next, &previous),
            "delivery alone is not native freshness"
        );
        for mutation in 0..5 {
            next = admitted.clone();
            match mutation {
                0 => next.fence.incarnation = uuid::Uuid::new_v4(),
                1 => next.fence.control_epoch -= 1,
                2 => next.fence.local_generation -= 1,
                3 => next.position = None,
                _ => next.position.as_mut().unwrap().event_sequence -= 1,
            }
            assert!(!observed_after(&next, &previous));
        }
        next = admitted.clone();
        next.position.as_mut().unwrap().position_ms += 1;
        assert!(
            !observed_after(&next, &previous),
            "same position event cannot change its value"
        );
        next = admitted;
        next.fence.local_generation += 1;
        next.native_observation_revision = Some(1);
        next.position = None;
        assert!(
            observed_after(&next, &previous),
            "native generation scopes revision reset"
        );
        next.native_observation_revision = None;
        assert!(!observed_after(&next, &previous));
    }
}
