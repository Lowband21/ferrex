mod sim;
use ferrex_remote_core::{hub::*, wire::*};
use sim::*;

fn state(rendering: Rendering) -> DeviceState {
    let mut state = idle();
    state.session = Some(session(700, rendering));
    state
}
fn control() -> Intent {
    Intent::Control {
        session: SessionId(uuid(700)),
        action: Action::Pause,
    }
}
fn op(controller: u128) -> IntentKey {
    IntentKey {
        controller: key(controller),
        id: uuid(800),
    }
}
fn play(to: u128) -> Intent {
    Intent::Play {
        to: key(to),
        item: item(500),
        from: From::Start,
        mode: Mode::Now,
        replace: false,
    }
}
fn fail() -> IntentOutcome {
    IntentOutcome::Failed {
        reason: FailedReason::Timeout,
    }
}
fn count(s: &Sim, key: IntentKey) -> usize {
    s.consumption_events.iter().filter(|k| **k == key).count()
}
fn reset_hub(s: &mut Sim) {
    s.hub = HubCore::new(uuid(998));
    s.traffic.clear();
    s.active.clear();
}

#[test]
fn equal_revision_adopts_deterministically_in_both_hello_orders_before_any_release()
 {
    for order in [[2, 3], [3, 2]] {
        for rendering in [Rendering::Paused, Rendering::Playing] {
            let mut s = Sim::new();
            for n in order {
                s.add(n, state(rendering));
            }
            let adopts = commands(&s.trace)
                .into_iter()
                .filter(|(_, c)| matches!(c.body, CommandBody::Adopt { .. }))
                .collect::<Vec<_>>();
            assert_eq!(adopts.len(), 1);
            assert_eq!(adopts[0].0, link(2));
            let CommandBody::Adopt { owner_rev, .. } = adopts[0].1.body else {
                panic!()
            };
            assert!(owner_rev > OwnerRev::LOCAL);
            assert!(
                !commands(&s.trace).iter().any(|(_, c)| matches!(
                    c.body,
                    CommandBody::Release { .. }
                ))
            );
            // Delivered once per link; a lost Adopt is redelivered after the resend interval.
            assert!(commands(&s.step(Event::Tick)).is_empty());
            let retry = commands(&s.advance(1_000_000));
            assert_eq!(retry.len(), 1);
            assert_eq!(retry[0].1, adopts[0].1);
            s.drain();
            assert!(s.players[&link(3)].state.session.is_none());
            assert_eq!(
                s.players[&link(2)]
                    .state
                    .session
                    .as_ref()
                    .unwrap()
                    .owner_rev,
                owner_rev
            );
            assert!(
                !commands(&s.step(Event::Tick))
                    .iter()
                    .any(|(_, c)| matches!(c.body, CommandBody::Adopt { .. }))
            );
        }
    }
}
#[test]
fn tie_link_loss_clears_pending_adopt_and_reconnect_uses_existing_floor_without_absence_release()
 {
    let mut s = Sim::new();
    s.add(2, state(Rendering::Paused));
    s.add(3, state(Rendering::Paused));
    let old = commands(&s.trace)[0].1.clone();
    s.traffic.clear();
    let e = s.step(Event::Lost { link: link(2) });
    assert!(commands(&e).is_empty());
    s.reconnect_link(link(2), link(22));
    let next = s
        .traffic
        .iter()
        .find(|(_, c)| matches!(c.body, CommandBody::Adopt { .. }))
        .unwrap()
        .1
        .clone();
    let (
        CommandBody::Adopt { owner_rev: a, .. },
        CommandBody::Adopt { owner_rev: b, .. },
    ) = (&old.body, &next.body)
    else {
        panic!()
    };
    assert!(b > a);
    assert!(
        !commands(&s.trace)
            .iter()
            .any(|(_, c)| matches!(c.body, CommandBody::Release { .. }))
    );
    s.step(Event::Lost { link: link(2) });
    s.drain();
    assert!(s.players[&link(3)].state.session.is_none());
    assert!(s.players[&link(22)].state.session.is_some());
}
#[test]
fn tie_restart_and_account_isolation_use_no_extra_ordering_or_persisted_identity()
 {
    let mut s = Sim::new();
    s.add(2, state(Rendering::Paused));
    s.add(3, state(Rendering::Paused));
    let old = s.traffic[0].1.clone();
    reset_hub(&mut s);
    s.reconnect_link(link(3), link(33));
    s.reconnect_link(link(2), link(22));
    let next = s
        .traffic
        .iter()
        .find(|(_, c)| matches!(c.body, CommandBody::Adopt { .. }))
        .unwrap()
        .1
        .clone();
    assert_ne!(old.id, next.id);
    for n in [2, 3] {
        let mut foreign = key(n);
        foreign.account_id = uuid(200);
        s.add_key(foreign, link(n + 100), state(Rendering::Paused));
    }
    let foreign = s
        .traffic
        .iter()
        .find(|(l, c)| {
            *l == link(102) && matches!(c.body, CommandBody::Adopt { .. })
        })
        .unwrap()
        .1
        .clone();
    assert_ne!(next.id, foreign.id);
    s.drain();
    assert!(s.players[&link(33)].state.session.is_none());
    assert!(s.players[&link(103)].state.session.is_none());
    assert!(s.players[&link(22)].state.session.is_some());
    assert!(s.players[&link(102)].state.session.is_some());
}
#[test]
fn consumed_failure_overrides_target_done_in_all_hello_orders_and_rejects_old_callback()
 {
    for order in [[2, 3], [3, 2]] {
        let mut s = Sim::new();
        s.add(3, idle());
        s.add(2, state(Rendering::Paused));
        s.intent(3, 800, control());
        let (_, c) = s.traffic.remove(0);
        s.traffic.clear();
        s.apply_only(link(2), &c);
        s.step(Event::Lost { link: link(2) });
        s.advance(6_000_000);
        assert_eq!(s.consumed[&op(3)], fail());
        assert!(s.outbox.is_empty());
        assert_eq!(
            s.players[&link(3)]
                .state
                .last_intents
                .iter()
                .find(|r| r.intent == op(3))
                .unwrap()
                .outcome,
            fail()
        );
        assert_eq!(
            s.players[&link(2)].state.last_intents[0].outcome,
            IntentOutcome::Done
        );
        reset_hub(&mut s);
        for n in order {
            s.reconnect_link(link(n), link(n * 11));
            if n == 3 {
                // No client retry occurs for consumed ids; adversarial replay tests hub precedence.
                let e = s.step(Event::Frame {
                    link: link(33),
                    frame: ClientFrame::Intent {
                        id: uuid(800),
                        intent: control(),
                    },
                });
                assert!(statuses(&e).iter().any(|(_, _, st)| *st
                    == Status::Failed {
                        reason: FailedReason::Timeout
                    }));
            }
        }
        let e = s.step(Event::Frame {
            link: link(33),
            frame: ClientFrame::Intent {
                id: uuid(800),
                intent: control(),
            },
        });
        assert!(statuses(&e).iter().all(|(_, _, st)| *st
            == Status::Failed {
                reason: FailedReason::Timeout
            }));
        assert!(!s.deliver_status(link(3), uuid(800), Status::Done));
        assert_eq!(s.consumed[&op(3)], fail());
        assert_eq!(count(&s, op(3)), 1);
        assert_eq!(
            s.projection[&link(33)][&uuid(800)],
            Status::Failed {
                reason: FailedReason::Timeout
            }
        );
    }
}
#[test]
fn restart_before_any_terminal_consumption_has_one_terminal_for_every_hello_order_and_retry_timing()
 {
    for order in [[1, 2], [2, 1]] {
        for retry_immediately in [false, true] {
            let mut s = Sim::new();
            s.add(1, idle());
            s.add(2, state(Rendering::Paused));
            s.hold_status = true;
            s.intent(1, 800, control());
            let (_, c) = s.traffic.remove(0);
            s.traffic.clear();
            s.apply_only(link(2), &c);
            assert!(s.consumed.is_empty());
            reset_hub(&mut s);
            s.hold_status = false;
            for n in order {
                s.reconnect_link(link(n), link(n * 11));
                if retry_immediately && n == 1 {
                    s.replay_outbox();
                }
            }
            s.replay_outbox();
            s.drain();
            let first = s.consumed[&op(1)].clone();
            assert_eq!(
                first,
                if order[0] == 1 && retry_immediately {
                    IntentOutcome::Failed {
                        reason: FailedReason::SessionGone,
                    }
                } else {
                    IntentOutcome::Done
                }
            );
            assert_eq!(count(&s, op(1)), 1);
            assert!(s.outbox.is_empty());
            s.flush_statuses();
            assert_eq!(s.consumed[&op(1)], first);
            assert_eq!(count(&s, op(1)), 1);
        }
    }
}
#[test]
fn ordered_link_prefix_loss_and_replacement_never_consume_old_link_suffix() {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.hold_status = true;
    s.intent(1, 800, play(2));
    s.drain();
    let queued = s.status_traffic.clone();
    assert!(matches!(queued[0].2, Status::Accepted));
    assert!(matches!(queued.last().unwrap().2, Status::Done));
    let suffix = queued.last().unwrap().clone();
    s.status_traffic.truncate(1);
    s.flush_statuses();
    assert!(s.consumed.is_empty());
    s.reconnect_link(link(1), link(11));
    assert!(!s.projection.contains_key(&link(11)));
    assert!(!s.projection.contains_key(&link(1)));
    assert!(!s.rosters.contains_key(&link(1)));
    assert!(!s.deliver_status(suffix.0, suffix.1, suffix.2));
    assert!(s.consumed.is_empty());
    s.hold_status = false;
    s.replay_outbox();
    s.drain();
    assert_eq!(s.consumed[&op(1)], IntentOutcome::Done);
    assert_eq!(count(&s, op(1)), 1);
    assert!(s.outbox.is_empty());
}
#[test]
fn outbox_retry_window_expires_without_inventing_an_outcome_but_live_completion_can_still_arrive()
 {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.intent(1, 800, play(2));
    let (l, c) = s.traffic.remove(0);
    s.traffic.clear();
    s.advance(10_000_001);
    let before = s.trace.len();
    s.replay_outbox();
    assert_eq!(s.trace.len(), before);
    assert!(s.consumed.is_empty());
    assert_eq!(
        s.outbox.len(),
        1,
        "retry expiry is not a fabricated terminal or abandonment of a live accepted operation"
    );
    s.execute(l, c);
    s.drain();
    assert_eq!(s.consumed[&op(1)], IntentOutcome::Done);
    assert!(s.outbox.is_empty());
}
#[test]
fn live_wait_times_out_after_restart_and_expired_retry_window() {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.intent(1, 800, play(2));
    s.traffic.clear();
    s.advance(10_000_001);
    reset_hub(&mut s);
    s.reconnect_link(link(1), link(11));
    s.reconnect_link(link(2), link(22));
    let before = s.trace.len();
    s.replay_outbox();
    assert_eq!(s.trace.len(), before);
    assert!(s.consumed.is_empty());
    for _ in 0..8 {
        s.ping_all();
        s.advance(5_000_000);
    }
    assert_eq!(s.consumed[&op(1)], fail());
    assert!(s.outbox.is_empty());
    assert!(!s.deliver_status(link(11), uuid(800), Status::Done));
    assert_eq!(s.consumed[&op(1)], fail());
    assert_eq!(count(&s, op(1)), 1);
}
#[test]
fn self_execution_done_is_provisional_until_controller_consumes_a_terminal_failure()
 {
    let mut s = Sim::new();
    s.add(1, state(Rendering::Paused));
    s.intent(1, 800, control());
    let (_, c) = s.traffic.remove(0);
    s.traffic.clear();
    s.apply_only(link(1), &c);
    assert_eq!(
        s.players[&link(1)].state.last_intents[0].outcome,
        IntentOutcome::Done
    );
    assert_eq!(s.outbox.len(), 1);
    s.advance(6_000_000);
    assert_eq!(s.consumed[&op(1)], fail());
    assert_eq!(s.players[&link(1)].state.last_intents[0].outcome, fail());
    assert!(s.outbox.is_empty());
    assert_eq!(count(&s, op(1)), 1);
}
#[test]
fn bounded_consumption_history_eviction_never_reopens_a_completed_outbox_id() {
    let mut s = Sim::new();
    s.add(1, idle());
    for id in 0..MAX_HISTORY + 5 {
        s.intent(
            1,
            1000 + id as u128,
            Intent::Control {
                session: SessionId(uuid(9000)),
                action: Action::Pause,
            },
        );
    }
    assert_eq!(s.players[&link(1)].state.last_intents.len(), MAX_HISTORY);
    assert!(s.outbox.is_empty());
    let key = IntentKey {
        controller: key(1),
        id: uuid(1000),
    };
    let first = s.consumed[&key].clone();
    assert!(
        !s.players[&link(1)]
            .state
            .last_intents
            .iter()
            .any(|receipt| receipt.intent == key)
    );
    assert!(!s.deliver_status(link(1), uuid(1000), Status::Done));
    assert_eq!(s.consumed[&key], first);
    assert_eq!(count(&s, key), 1);
}
