mod sim;
use ferrex_remote_core::{hub::*, wire::*};
use sim::*;

fn play(to: u128) -> Intent {
    Intent::Play {
        to: key(to),
        item: item(500),
        from: From::Start,
        mode: Mode::Now,
        replace: false,
    }
}
fn moving(to: u128) -> Intent {
    Intent::Move {
        session: SessionId(uuid(700)),
        to: key(to),
        replace: false,
    }
}
fn source(s: &mut Sim) {
    let mut state = idle();
    state.session = Some(session(700, Rendering::Playing));
    s.add(2, state);
}
fn restart(s: &mut Sim) {
    s.hub = HubCore::new(uuid(998));
    s.traffic.clear();
    for p in s.players.values().cloned().collect::<Vec<_>>() {
        s.step(Event::Connect {
            key: p.key,
            link: p.link,
            hello: hello(p.state),
        });
    }
}
fn load_report(command: &Command, rendering: Rendering) -> DeviceState {
    let CommandBody::Load {
        session: id,
        owner_rev,
        item,
        ..
    } = &command.body
    else {
        panic!()
    };
    let mut state = idle();
    let mut report = session(700, rendering);
    report.id = *id;
    report.owner_rev = *owner_rev;
    report.item = item.clone();
    state.session = Some(report);
    state
}
#[test]
fn restart_lost_terminal_delivery_replays_actual_outbox_and_automatic_receipt()
{
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.intent(1, 800, play(2));
    assert!(s.projection[&link(1)].contains_key(&uuid(800)));
    s.hold_status = true;
    s.drain();
    assert_eq!(s.players[&link(2)].state.last_intents.len(), 1);
    assert_eq!(s.outbox.len(), 1);
    assert!(s.outcomes.is_empty());
    let native_executions = s.players[&link(2)].executions.clone();
    restart(&mut s);
    assert_eq!(s.rosters[&link(1)].boot_id, uuid(998));
    assert!(
        !s.projection.contains_key(&link(1)),
        "Welcome discards all remote-derived status state, preserving only the local outbox"
    );
    s.status_traffic.clear();
    s.hold_status = false;
    s.replay_outbox();
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(800))], Status::Done);
    assert!(s.outbox.is_empty());
    assert_eq!(s.players[&link(2)].executions, native_executions);
}
#[test]
fn ping_tick_and_identical_state_do_not_publish_rosters_but_changes_and_welcome_do()
 {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    for _ in 0..5 {
        let e = s.advance(1_000_000);
        assert!(!e.iter().any(|e| matches!(e, Effect::Roster { .. })));
        let e = s.step(Event::Frame {
            link: link(2),
            frame: ClientFrame::Ping {
                c0: 0,
                rtt_us: None,
            },
        });
        assert!(!e.iter().any(|e| matches!(e, Effect::Roster { .. })));
    }
    assert!(
        !s.report(link(2))
            .iter()
            .any(|e| matches!(e, Effect::Roster { .. }))
    );
    s.players.get_mut(&link(2)).unwrap().state.volume_ppm = 42;
    let e = s.report(link(2));
    assert_eq!(
        e.iter()
            .filter(|e| matches!(e, Effect::Roster { .. }))
            .count(),
        2
    );
    for effect in e {
        if let Effect::Roster { roster, .. } = effect {
            assert_eq!(
                roster
                    .devices
                    .iter()
                    .find(|d| d.key == key(2))
                    .unwrap()
                    .state
                    .volume_ppm,
                42
            );
        }
    }
    s.step(Event::Lost { link: link(2) });
    s.add_key(key(2), link(22), s.players[&link(2)].state.clone());
    assert_eq!(s.rosters[&link(22)].devices.len(), 2);
}
#[test]
fn later_distinct_load_supersedes_same_target_retry_for_play_and_move_races() {
    for move_race in [false, true] {
        let mut s = Sim::new();
        s.add(1, idle());
        s.add(3, idle());
        source(&mut s);
        s.intent(1, 800, play(3));
        s.traffic.clear();
        let second = if move_race { moving(3) } else { play(3) };
        s.intent(1, 801, second);
        assert_eq!(
            s.outcomes[&(link(1), uuid(800))],
            Status::Failed {
                reason: FailedReason::Superseded
            }
        );
        s.drain();
        s.advance(1_000_000);
        s.drain();
        assert_eq!(s.outcomes[&(link(1), uuid(801))], Status::Done);
        assert_eq!(s.hub.counts().2, 0);
    }
}
#[test]
fn floor_and_device_saturation_reclaim_abandoned_state_then_allow_fresh_play() {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    for id in 0..MAX_FLOORS * 2 {
        s.players.get_mut(&link(2)).unwrap().state.session =
            Some(session(10_000 + id as u128, Rendering::Paused));
        s.report(link(2));
        assert!(s.hub.counts().1 <= 1);
    }
    s.players.get_mut(&link(2)).unwrap().state.session = None;
    s.report(link(2));
    assert_eq!(s.hub.counts().1, 0);
    s.intent(1, 800, play(2));
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(800))], Status::Done);
    let mut s = Sim::new();
    for id in 1..=MAX_DEVICES {
        s.add(id as u128, idle());
    }
    s.advance(25_000_000); // existing Ping and Reconnecting bounds, no reclamation timer
    s.add(100, idle());
    s.add(101, idle());
    assert_eq!(s.hub.counts().0, 2);
    s.intent(100, 800, play(101));
    s.drain();
    assert_eq!(s.outcomes[&(link(100), uuid(800))], Status::Done);
}
#[test]
fn pending_overflow_has_a_retained_terminal_outcome_and_outbox_replay_after_reconnect()
 {
    let mut s = Sim::new();
    s.add(1, idle());
    source(&mut s);
    for id in 0..MAX_PENDING {
        s.intent(1, 1000 + id as u128, play(2));
    }
    s.hold_status = true;
    s.intent(1, 800, play(2));
    assert!(s.outbox.contains_key(&IntentKey {
        controller: key(1),
        id: uuid(800)
    }));
    assert!(s.status_traffic.iter().any(|(_, id, st)| *id == uuid(800)
        && matches!(
            st,
            Status::Failed {
                reason: FailedReason::Superseded
            }
        )));
    // Replace the controller link without discarding its local outbox.
    s.step(Event::Connect {
        key: key(1),
        link: link(1),
        hello: hello(s.players[&link(1)].state.clone()),
    });
    s.hold_status = false;
    s.replay_outbox();
    assert_eq!(
        s.outcomes[&(link(1), uuid(800))],
        Status::Failed {
            reason: FailedReason::Superseded
        }
    );
    for _ in 0..4 {
        s.ping_all();
        s.advance(5_000_000);
    }
    assert_eq!(s.hub.counts().2, 0);
}
#[test]
fn full_device_key_namespaces_commands_and_bad_owner_max_cannot_poison_other_accounts()
 {
    let mut a = Sim::new();
    a.add(1, idle());
    a.add(2, idle());
    let cmd_a = commands(&a.intent(1, 800, play(2)))[0].1.clone();
    let mut b = Sim::new();
    for n in [1, 2] {
        let mut k = key(n);
        k.account_id = uuid(200);
        b.add_key(k, link(n), idle());
    }
    let mut to = key(2);
    to.account_id = uuid(200);
    let cmd_b = commands(&b.intent(
        1,
        800,
        Intent::Play {
            to,
            item: item(500),
            from: From::Start,
            mode: Mode::Now,
            replace: false,
        },
    ))[0]
        .1
        .clone();
    assert_ne!(cmd_a.id, cmd_b.id);
    let mut invalid = serde_json::to_value(hello(idle())).unwrap();
    let mut state = idle();
    state.session = Some(session(700, Rendering::Paused));
    invalid["state"] = serde_json::to_value(state).unwrap();
    invalid["state"]["session"]["owner_rev"] = serde_json::json!(u64::MAX);
    let e = a.step(Event::Connect {
        key: key(3),
        link: link(3),
        hello: serde_json::from_value(invalid).unwrap(),
    });
    assert!(e.iter().any(|e| matches!(e, Effect::Send { link: l, frame: ServerFrame::Error { code: ErrorCode::InvalidData } } if *l == link(3))));
    a.drain();
    a.add(4, idle());
    a.intent(1, 801, play(4));
    a.drain();
    assert_eq!(a.outcomes[&(link(1), uuid(801))], Status::Done);
}
#[test]
fn release_before_delayed_load_is_reapplied_when_same_release_arrives_again() {
    let mut s = Sim::new();
    s.add(1, idle());
    let mut state = idle();
    state.session = Some(session(700, Rendering::Paused));
    s.add(2, state);
    s.add(3, idle());
    s.intent(1, 800, moving(3));
    let load = s.traffic.remove(0).1;
    s.traffic.clear();
    let mut higher = load_report(&load, Rendering::Paused);
    let json = serde_json::to_value(&higher).unwrap();
    let rev = json["session"]["owner_rev"].as_u64().unwrap();
    let mut json = json;
    json["session"]["owner_rev"] = serde_json::json!(rev + 1);
    higher = serde_json::from_value(json).unwrap();
    s.players.get_mut(&link(2)).unwrap().state = higher;
    s.report(link(2));
    s.traffic.clear();
    // Report the old load's completion to obtain the actual ownership correction.
    s.players.get_mut(&link(3)).unwrap().state =
        load_report(&load, Rendering::Paused);
    let e = s.report(link(3));
    let release = commands(&e)
        .into_iter()
        .find(|(l, c)| {
            *l == link(3) && matches!(c.body, CommandBody::Release { .. })
        })
        .unwrap()
        .1;
    s.players.get_mut(&link(3)).unwrap().state.session = None;
    s.apply_only(link(3), &release); // no-op before the in-flight native completion
    s.apply_only(link(3), &load);
    assert!(s.players[&link(3)].state.session.is_some());
    s.apply_only(link(3), &release);
    assert!(s.players[&link(3)].state.session.is_none());
}

#[test]
fn restart_replays_automatic_failed_receipt_without_reexecuting_local_load() {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.hold_status = true;
    s.players.get_mut(&link(2)).unwrap().fail_next_load =
        Some(Text::new("same local failure").unwrap());
    s.intent(1, 800, play(2));
    s.drain();
    assert!(matches!(
        s.players[&link(2)].state.last_intents[0].outcome,
        IntentOutcome::Failed { .. }
    ));
    let attempts = s.players[&link(2)].executions.clone();
    restart(&mut s);
    s.hold_status = false;
    s.replay_outbox();
    s.drain();
    assert_eq!(
        s.outcomes[&(link(1), uuid(800))],
        Status::Failed {
            reason: FailedReason::LoadFailed {
                detail: Text::new("same local failure").unwrap()
            }
        }
    );
    assert_eq!(s.players[&link(2)].executions, attempts);
    assert!(s.outbox.is_empty());
}

#[test]
fn unreferenced_floor_is_reclaimed_but_in_flight_load_floor_remains_reachable()
{
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.add(3, idle());
    s.intent(1, 800, play(2));
    s.traffic.clear();
    assert_eq!(s.hub.counts().1, 1);
    for id in 0..MAX_FLOORS * 2 {
        s.players.get_mut(&link(3)).unwrap().state.session =
            Some(session(20_000 + id as u128, Rendering::Paused));
        s.report(link(3));
        s.traffic.clear();
        assert_eq!(s.hub.counts().1, 2);
    }
    for _ in 0..4 {
        s.ping_all();
        s.advance(5_000_000);
        s.traffic.clear();
    }
    assert_eq!(
        s.hub.counts().1,
        1,
        "only the latest report remains after the pending load ends"
    );
    s.players.get_mut(&link(3)).unwrap().state.session = None;
    s.report(link(3));
    assert_eq!(s.hub.counts().1, 0);
    s.intent(1, 801, play(2));
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(801))], Status::Done);
}

#[test]
fn dropped_release_seed11_regression_reconciles_again_without_a_new_state_report()
 {
    // Minimized from the initial generated seed 11: a successful Load is observed,
    // but the first Release to the old renderer is lost. No further State arrives.
    let mut s = Sim::new();
    s.add(1, idle());
    let mut state = idle();
    state.session = Some(session(700, Rendering::Paused));
    s.add(2, state);
    s.add(3, idle());
    s.intent(1, 800, moving(3));
    let (l, load) = s.traffic.remove(0);
    s.traffic.clear();
    s.execute(l, load);
    while !s
        .traffic
        .iter()
        .any(|(_, c)| matches!(c.body, CommandBody::Release { .. }))
    {
        let (l, c) = s.traffic.remove(0);
        s.execute(l, c);
    }
    let release = s
        .traffic
        .iter()
        .find(|(_, c)| matches!(c.body, CommandBody::Release { .. }))
        .unwrap()
        .1
        .clone();
    s.traffic.clear(); // drop the entire first correction batch
    assert!(s.players[&link(2)].state.session.is_some());
    assert!(s.players[&link(3)].state.session.is_some());
    // A delivered command is not re-sent on every step of the same link...
    let e = s.step(Event::Tick);
    assert!(!commands(&e).iter().any(|(_, c)| c.id == release.id));
    // ...but a lost one is redelivered within the resend interval.
    let e = s.advance(1_000_000);
    assert!(commands(&e).iter().any(|(_, c)| c.id == release.id));
    s.drain();
    assert!(s.players[&link(2)].state.session.is_none());
    assert!(s.players[&link(3)].state.session.is_some());
}
#[test]
fn exhausted_owner_arithmetic_is_local_to_its_session_and_reclaimed_after_abandonment()
 {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.add(3, idle());
    let mut state = idle();
    state.session = Some(session(700, Rendering::Paused));
    let mut value = serde_json::to_value(state).unwrap();
    value["session"]["owner_rev"] = serde_json::json!(u64::MAX - 1);
    s.players.get_mut(&link(2)).unwrap().state =
        serde_json::from_value(value).unwrap();
    s.report(link(2));
    s.intent(1, 800, moving(3));
    s.drain();
    assert_eq!(
        s.outcomes[&(link(1), uuid(800))],
        Status::Failed {
            reason: FailedReason::Superseded
        }
    );
    assert!(!commands(&s.trace).iter().any(|(_,c)|matches!(c.body,CommandBody::Load{owner_rev,..}|CommandBody::Adopt{owner_rev,..} if owner_rev.get()==u64::MAX)));
    s.add(4, idle());
    s.add(5, idle());
    s.intent(4, 801, play(5));
    s.drain();
    assert_eq!(s.outcomes[&(link(4), uuid(801))], Status::Done);
    s.players.get_mut(&link(2)).unwrap().state.session = None;
    s.report(link(2));
    s.intent(4, 802, play(3));
    s.drain();
    assert_eq!(s.outcomes[&(link(4), uuid(802))], Status::Done);
}
