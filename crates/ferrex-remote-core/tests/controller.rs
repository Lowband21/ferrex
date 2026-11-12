mod sim;
use ferrex_remote_core::{controller::IntentWait, hub::*, wire::*};
use sim::*;
fn play() -> Intent {
    Intent::Play {
        to: key(2),
        item: item(500),
        from: From::Start,
        mode: Mode::Now,
        replace: false,
    }
}
#[test]
fn live_controller_wait_ends_after_restart_and_expired_retry_window() {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.intent(1, 800, play());
    s.traffic.clear();
    s.advance(10_000_001);
    s.hub = HubCore::new(uuid(998));
    s.traffic.clear();
    let players: Vec<_> = s.players.values().cloned().collect();
    for p in players {
        s.step(Event::Connect {
            key: p.key,
            link: p.link,
            hello: hello(p.state),
        });
    }
    s.replay_outbox();
    for _ in 0..8 {
        s.ping_all();
        s.advance(5_000_000);
    }
    let op = IntentKey {
        controller: key(1),
        id: uuid(800),
    };
    assert_eq!(
        s.consumed.get(&op),
        Some(&IntentOutcome::Failed {
            reason: FailedReason::Timeout
        })
    );
    assert!(!s.outbox.contains_key(&op));
    assert!(!s.deliver_status(link(1), uuid(800), Status::Done));
    assert_eq!(
        s.consumption_events
            .iter()
            .filter(|key| **key == op)
            .count(),
        1
    );
}
#[test]
fn disconnected_local_deadline_records_timeout_before_welcome_and_late_success()
{
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.intent(1, 800, play());
    s.traffic.clear();
    s.active.clear();
    s.advance(20_000_000);
    assert!(s.outbox.is_empty());
    s.reconnect_link(link(1), link(11));
    assert!(!s.deliver_status(link(11), uuid(800), Status::Done));
    assert_eq!(
        s.players[&link(11)].state.last_intents[0].outcome,
        IntentOutcome::Failed {
            reason: FailedReason::Timeout
        }
    );
}
#[test]
fn production_deadlines_control_loading_cap_and_late_reports() {
    let control = Intent::Control {
        session: SessionId(uuid(7)),
        action: Action::Pause,
    };
    let mut wait = IntentWait::new(&control, 0);
    wait.loading(4_000_000);
    assert!(!wait.expired(4_999_999));
    assert!(wait.expired(5_000_000));
    let mut wait = IntentWait::new(&play(), 0);
    assert!(!wait.expired(10_000_001));
    wait.loading(19_000_000);
    assert!(!wait.expired(20_000_000));
    wait.loading(38_000_000);
    assert!(!wait.expired(44_999_999));
    assert!(wait.expired(45_000_000));
    wait.loading(45_000_000);
    assert!(wait.expired(45_000_000));
    let mut state = idle();
    let outcome = wait.consume(
        &mut state,
        IntentKey {
            controller: key(1),
            id: uuid(800),
        },
        45_000_000,
        Some(&Status::Done),
    );
    assert_eq!(
        outcome,
        Some(IntentOutcome::Failed {
            reason: FailedReason::Timeout
        })
    );
}

#[test]
fn failed_status_at_original_deadline_preserves_restoration_detail() {
    let wait = IntentWait::new(&play(), 0);
    let mut state = idle();
    let reason = FailedReason::LoadFailed {
        detail: Text::new(
            "Could not confirm cleanup or resume on the original device.",
        )
        .unwrap(),
    };
    let status = Status::Failed {
        reason: reason.clone(),
    };
    assert_eq!(
        wait.consume(
            &mut state,
            IntentKey {
                controller: key(1),
                id: uuid(800)
            },
            20_000_000,
            Some(&status),
        ),
        Some(IntentOutcome::Failed { reason }),
    );
}
