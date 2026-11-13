mod sim;
use ferrex_remote_core::{hub::*, timeline::needs_state, wire::*};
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
fn source(s: &mut Sim, rendering: Rendering) {
    let mut state = idle();
    state.session = Some(session(700, rendering));
    s.add(2, state);
}
fn terminal(e: &[Effect], id: u128) -> Option<Status> {
    statuses(e)
        .into_iter()
        .find(|(_, i, s)| {
            *i == uuid(id) && matches!(s, Status::Done | Status::Failed { .. })
        })
        .map(|(_, _, s)| s)
}

#[test]
fn presence_push_exact_major_and_stale_teardown() {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    let e = s.advance(15_000_000);
    assert!(
        e.iter()
            .any(|e| matches!(e, Effect::Close { link: l } if *l == link(2)))
    );
    s.add_key(key(2), link(22), idle());
    s.step(Event::Lost { link: link(2) });
    let e = s.step(Event::Frame {
        link: link(22),
        frame: ClientFrame::Ping {
            c0: 17,
            rtt_us: None,
        },
    });
    assert!(e.iter().any(|e| matches!(
        e,
        Effect::Send {
            frame: ServerFrame::Pong { c0: 17, .. },
            ..
        }
    )));
    s.step(Event::Frame {
        link: link(22),
        frame: ClientFrame::Bye,
    });
    s.add_key(key(1), link(11), idle());
    let roster = s
        .trace
        .iter()
        .rev()
        .find_map(|e| {
            if let Effect::Roster { roster, .. } = e {
                Some(roster)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(
        roster
            .devices
            .iter()
            .find(|d| d.key == key(2))
            .unwrap()
            .presence,
        Presence::Offline
    );
    let mut h = hello(idle());
    h.protocol = 2;
    let e = s.step(Event::Connect {
        key: key(3),
        link: link(3),
        hello: h,
    });
    assert!(matches!(
        e[0],
        Effect::Send {
            frame: ServerFrame::Error {
                code: ErrorCode::ProtocolMismatch
            },
            ..
        }
    ));
}
#[test]
fn background_ping_expiry_and_reconnecting_transition_are_active() {
    let mut s = Sim::new();
    s.add(1, idle());
    let mut state = idle();
    state.background = true;
    s.add(2, state);
    s.advance(44_000_000);
    assert!(
        !s.trace
            .iter()
            .any(|e| matches!(e, Effect::Close { link: l } if *l == link(2)))
    );
    s.advance(1_000_000);
    s.add_key(key(1), link(11), idle());
    let e = s.advance(10_000_000);
    let roster = e
        .iter()
        .find_map(|e| {
            if let Effect::Roster { roster, .. } = e {
                Some(roster)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(
        roster
            .devices
            .iter()
            .find(|d| d.key == key(2))
            .unwrap()
            .presence,
        Presence::Offline
    );
}
#[test]
fn target_reconnect_waits_without_admission_reads_then_completes() {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.step(Event::Lost { link: link(2) });
    assert!(commands(&s.intent(1, 800, play(2))).is_empty());
    s.advance(1_000_000);
    s.add(2, idle());
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(800))], Status::Done);
}
#[test]
fn busy_confirm_once_then_repeat_replace_and_duplicate_results() {
    let mut s = Sim::new();
    s.add(1, idle());
    source(&mut s, Rendering::Paused);
    let e = s.intent(1, 800, play(2));
    assert_eq!(
        statuses(&e)
            .iter()
            .filter(|(_, _, st)| matches!(st, Status::Confirm { .. }))
            .count(),
        1
    );
    assert!(statuses(&s.advance(1_000_000)).is_empty());
    let mut intent = play(2);
    if let Intent::Play { replace, .. } = &mut intent {
        *replace = true;
    }
    s.intent(1, 800, intent.clone());
    s.intent(1, 800, intent);
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(800))], Status::Done);
    assert!(s.players[&link(2)].executions.values().all(|n| *n == 1));
    let old = commands(&s.trace)
        .into_iter()
        .find(|(_, c)| matches!(c.body, CommandBody::Load { .. }))
        .unwrap()
        .1;
    assert!(
        terminal(
            &s.step(Event::Frame {
                link: link(2),
                frame: ClientFrame::Result {
                    command: old.id,
                    result: CommandResult::Err {
                        detail: Text::new("late").unwrap()
                    }
                }
            }),
            800
        )
        .is_none()
    );
}
#[test]
fn control_natural_keys_and_latest_live_local_state() {
    let mut s = Sim::new();
    s.add(1, idle());
    source(&mut s, Rendering::Playing);
    let e = s.intent(
        1,
        800,
        Intent::Control {
            session: SessionId(uuid(700)),
            action: Action::Seek {
                item: uuid(501),
                us: 0,
            },
        },
    );
    assert_eq!(
        terminal(&e, 800),
        Some(Status::Failed {
            reason: FailedReason::ItemMismatch
        })
    );
    s.intent(
        1,
        801,
        Intent::Control {
            session: SessionId(uuid(700)),
            action: Action::Pause,
        },
    );
    // A local item change is a new complete snapshot, not a global mutation fence.
    s.players
        .get_mut(&link(2))
        .unwrap()
        .state
        .session
        .as_mut()
        .unwrap()
        .item = item(502);
    s.report(link(2));
    s.drain();
    let e = s.intent(
        1,
        802,
        Intent::Control {
            session: SessionId(uuid(700)),
            action: Action::Seek {
                item: uuid(502),
                us: 3,
            },
        },
    );
    assert!(terminal(&e, 802).is_none());
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(802))], Status::Done);
}
#[test]
fn loading_progress_extends_only_on_report_and_never_past_45_seconds() {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.intent(1, 800, play(2));
    let c = s.traffic[0].1.clone();
    let CommandBody::Load {
        session: sid,
        owner_rev,
        ..
    } = c.body
    else {
        panic!()
    };
    let mut loading = session(700, Rendering::Loading);
    loading.id = sid;
    loading.owner_rev = owner_rev;
    s.players.get_mut(&link(2)).unwrap().state.session = Some(loading);
    for _ in 0..8 {
        s.ping_all();
        s.advance(5_000_000);
        s.report(link(2));
        assert!(!s.outcomes.contains_key(&(link(1), uuid(800))));
    }
    s.ping_all();
    let e = s.advance(5_000_000);
    assert_eq!(
        terminal(&e, 800),
        Some(Status::Failed {
            reason: FailedReason::Timeout
        })
    );
    assert!(!commands(&e).iter().any(|(_, command)| command.id == c.id));
    // A late State cannot change the bounded terminal outcome.
    s.players
        .get_mut(&link(2))
        .unwrap()
        .state
        .session
        .as_mut()
        .unwrap()
        .rendering = Rendering::Playing;
    s.report(link(2));
    assert_eq!(
        s.outcomes[&(link(1), uuid(800))],
        Status::Failed {
            reason: FailedReason::Timeout
        }
    );
}
#[test]
fn cached_loading_is_not_progress() {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.intent(1, 800, play(2));
    let c = s.traffic[0].1.clone();
    let CommandBody::Load {
        session: id,
        owner_rev,
        ..
    } = c.body
    else {
        panic!()
    };
    let mut loading = session(700, Rendering::Loading);
    loading.id = id;
    loading.owner_rev = owner_rev;
    s.players.get_mut(&link(2)).unwrap().state.session = Some(loading);
    s.report(link(2));
    for _ in 0..3 {
        s.ping_all();
        s.advance(5_000_000);
    }
    s.ping_all();
    assert_eq!(
        terminal(&s.advance(5_000_000), 800),
        Some(Status::Failed {
            reason: FailedReason::Timeout
        })
    );
}
#[test]
fn concurrent_moves_supersede_earlier_then_highest_revision_converges() {
    let mut s = Sim::new();
    s.add(1, idle());
    source(&mut s, Rendering::Paused);
    s.add(3, idle());
    s.add(4, idle());
    s.intent(1, 800, moving(3));
    let first = s.traffic.remove(0);
    s.begin_load(first.0, first.1.clone());
    let e = s.intent(1, 801, moving(4));
    assert_eq!(
        terminal(&e, 800),
        Some(Status::Failed {
            reason: FailedReason::Superseded
        })
    );
    s.drain();
    assert!(!s.complete_load(first.0, &first.1));
    s.drain();
    assert!(s.players[&link(3)].state.session.is_none());
    assert!(s.players[&link(4)].state.session.is_some());
}
#[test]
fn no_release_due_to_absence_or_loading_alone() {
    let mut s = Sim::new();
    s.add(1, idle());
    source(&mut s, Rendering::Paused);
    s.add(3, idle());
    s.intent(1, 800, moving(3));
    assert!(
        !commands(&s.trace)
            .iter()
            .any(|(_, c)| matches!(c.body, CommandBody::Release { .. }))
    );
    s.step(Event::Lost { link: link(3) });
    s.advance(10_000_000);
    assert!(
        !commands(&s.trace)
            .iter()
            .any(|(_, c)| matches!(c.body, CommandBody::Release { .. }))
    );
}
#[test]
fn same_id_from_distinct_controllers_is_not_conflated_and_account_injection_is_isolated()
 {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.add(3, idle());
    s.add(4, idle());
    s.intent(1, 800, play(2));
    s.intent(3, 800, play(4));
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(800))], Status::Done);
    assert_eq!(s.outcomes[&(link(3), uuid(800))], Status::Done);
    let foreign = DeviceKey {
        account_id: uuid(200),
        client_device_id: uuid(2),
    };
    s.add_key(foreign, link(5), idle());
    let e = s.intent(
        1,
        801,
        Intent::Volume {
            to: foreign,
            ppm: 0,
        },
    );
    assert_eq!(
        terminal(&e, 801),
        Some(Status::Failed {
            reason: FailedReason::DeviceOffline
        })
    );
    let valid_command = commands(&s.trace)
        .iter()
        .find(|(l, _)| *l == link(2))
        .unwrap()
        .1
        .id;
    assert!(
        statuses(&s.step(Event::Frame {
            link: link(5),
            frame: ClientFrame::Result {
                command: valid_command,
                result: CommandResult::Ok
            }
        }))
        .is_empty()
    );
}
#[test]
fn restart_rehydrates_reports_and_bounded_last_intents_without_store_access() {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.intent(1, 800, play(2));
    s.drain();
    assert_eq!(s.players[&link(2)].state.last_intents.len(), 1);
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
    let e = s.intent(1, 800, play(2));
    assert_eq!(terminal(&e, 800), Some(Status::Done));
    assert!(commands(&e).is_empty());
    assert!(s.now.us < 3_000_000);
    // The core has no store input: arbitrary external store failure produces the same decisions.
    let mut a = HubCore::new(uuid(999));
    let mut b = HubCore::new(uuid(999));
    for event in [
        Event::Connect {
            key: key(1),
            link: link(1),
            hello: hello(idle()),
        },
        Event::Connect {
            key: key(2),
            link: link(2),
            hello: hello(idle()),
        },
        Event::Frame {
            link: link(1),
            frame: ClientFrame::Intent {
                id: uuid(800),
                intent: play(2),
            },
        },
    ] {
        assert_eq!(a.step(event.clone(), s.now), b.step(event, s.now));
    }
}
#[test]
fn timeline_discontinuities_and_30_seconds_without_state() {
    let previous = session(700, Rendering::Playing);
    for seconds in 0..=30 {
        let mut current = previous.clone();
        current.timeline.anchor_us = seconds * 1_000_000;
        current.timeline.position_us += seconds * 1_000_000;
        assert!(!needs_state(&previous, &current, seconds * 1_000_000));
    }
    let mut variants = Vec::new();
    let mut s = previous.clone();
    s.id = SessionId(uuid(701));
    variants.push(s);
    let mut s = previous.clone();
    s.item = item(501);
    variants.push(s);
    let mut s = previous.clone();
    s.rendering = Rendering::Buffering;
    variants.push(s);
    let mut s = previous.clone();
    s.rendering = Rendering::Paused;
    variants.push(s);
    let mut s = previous.clone();
    s.timeline.rate_ppm = 2_000_000;
    variants.push(s);
    let mut s = previous.clone();
    s.timeline.position_us += 500_001;
    variants.push(s);
    for current in variants {
        assert!(needs_state(&previous, &current, 0));
    }
    let paused = session(700, Rendering::Paused);
    assert!(needs_state(&paused, &previous, 0));
    let mut timeline = previous.timeline;
    timeline.rate_ppm = -1_000_000;
    assert_eq!(timeline.position_at(u64::MAX), 0);
    assert_eq!(
        previous.timeline.reanchor(uuid(998), 0).position_us,
        previous.timeline.position_us
    );
}
#[test]
fn invalid_state_and_pending_work_caps_reset_only_offending_link() {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    let mut invalid = idle();
    invalid.volume_ppm = 1_000_001;
    let e = s.step(Event::Frame {
        link: link(2),
        frame: ClientFrame::State(invalid),
    });
    assert!(
        matches!(e[0], Effect::Send { link: l, frame: ServerFrame::Error { code: ErrorCode::InvalidData } } if l == link(2))
    );
    s.add(2, idle());
    for id in 0..256 {
        s.players.get_mut(&link(2)).unwrap().state.session =
            Some(session(10_000 + id as u128, Rendering::Paused));
        s.report(link(2));
    }
    s.players.get_mut(&link(2)).unwrap().state.session =
        Some(session(20_000, Rendering::Paused));
    let e = s.report(link(2));
    assert!(commands(&e).is_empty());
    assert_eq!(
        s.hub.counts().1,
        1,
        "only the current reported session remains reachable"
    );
    assert!(
        !e.iter()
            .any(|e| matches!(e, Effect::Close { link: l } if *l == link(1)))
    );
    let mut s = Sim::new();
    s.add(1, idle());
    source(&mut s, Rendering::Paused);
    for i in 0..MAX_PENDING {
        s.intent(1, 30_000 + i as u128, play(2));
    }
    let e = s.intent(1, 40_000, play(2));
    assert!(
        e.iter()
            .any(|e| matches!(e, Effect::Close { link: l } if *l == link(1)))
    );
    assert_eq!(s.hub.counts().2, MAX_PENDING);
}
#[test]
fn queue_overflow_and_invalid_decode_reset_are_explicit() {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    for event in [
        Event::Overflow { link: link(2) },
        Event::Invalid { link: link(1) },
    ] {
        let e = s.step(event);
        assert!(e.iter().any(|e| matches!(e, Effect::Close { .. })));
    }
}
/// Deterministic generative traces exercise the implementation through its public events.
/// Outcomes are stable within the hub's retained history; eventual completion is conditional
/// on the live hub, not an exactly-once physical execution guarantee under arbitrary partitions.
#[test]
fn fault_traces_drop_duplicate_reorder_restart_and_deadline_invariants() {
    for seed in 1..=64_u64 {
        let mut random = seed;
        let mut s = Sim::new();
        s.add(1, idle());
        source(&mut s, Rendering::Paused);
        s.add(3, idle());
        s.intent(1, 800, moving(3));
        for step in 0..60 {
            random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
            if !s.traffic.is_empty() {
                let index = random as usize % s.traffic.len();
                let message = s.traffic.remove(index);
                if random % 5 != 0 {
                    s.execute(message.0, message.1.clone());
                    if random % 3 == 0 {
                        s.execute(message.0, message.1);
                    }
                }
            }
            if step == 10 && seed % 2 == 0 {
                // Device histories and the controller's own outbox survive Welcome reset.
                // This scheduling delivers re-Hellos before queued outbox retries.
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
            }
            s.replay_outbox();
            s.ping_all();
            s.advance(500_000);
        }
        s.drain();
        assert_eq!(s.hub.counts().2, 0, "seed {seed}");
        let renderers = s
            .players
            .values()
            .filter(|p| {
                p.state
                    .session
                    .as_ref()
                    .is_some_and(|s| s.id == SessionId(uuid(700)))
            })
            .count();
        assert_eq!(renderers, 1, "quiescent renderer count, seed {seed}");
        assert!(
            s.players
                .values()
                .all(|p| p.executions.values().all(|n| *n == 1))
        );
        assert!(
            s.outcomes.contains_key(&(link(1), uuid(800))),
            "every submitted intent resolves, seed {seed}"
        );
        assert!(s.outbox.is_empty(), "terminal delivery clears the outbox");
    }
}

#[test]
fn second_process_replaces_one_link_and_stale_close_does_not_offline_it() {
    let mut s = Sim::new();
    source(&mut s, Rendering::Playing);
    let e = {
        let state = s.players[&link(2)].state.clone();
        s.add_key(key(2), link(22), state);
        s.trace.clone()
    };
    assert!(
        e.iter()
            .any(|e| matches!(e, Effect::Close { link: l } if *l == link(2)))
    );
    let roster = e
        .iter()
        .rev()
        .find_map(|e| {
            if let Effect::Roster { roster, .. } = e {
                Some(roster)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(roster.devices.len(), 1);
    s.step(Event::Lost { link: link(2) });
    let e = s.step(Event::Frame {
        link: link(22),
        frame: ClientFrame::Ping {
            c0: 99,
            rtt_us: None,
        },
    });
    assert!(e.iter().any(|e| matches!(e, Effect::Send { link: l, frame: ServerFrame::Pong { c0: 99, .. } } if *l == link(22))));
    // This tests hub identity/link replacement; native single-instance/audio is M16 in Phase 1.
}
#[test]
fn terminal_timeout_does_not_pretend_to_cancel_an_in_flight_load() {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.intent(1, 800, play(2));
    let (l, c) = s.traffic.remove(0);
    s.traffic.clear();
    for _ in 0..4 {
        s.ping_all();
        s.advance(5_000_000);
        s.traffic.clear();
    }
    assert_eq!(
        s.outcomes[&(link(1), uuid(800))],
        Status::Failed {
            reason: FailedReason::Timeout
        }
    );
    s.execute(l, c);
    assert!(
        s.players[&l].state.session.is_some(),
        "P6 stops retransmits, not physical execution of a previously delivered Load"
    );
    assert_eq!(
        s.outcomes[&(link(1), uuid(800))],
        Status::Failed {
            reason: FailedReason::Timeout
        }
    );
}
#[test]
fn full_device_state_discontinuities_and_output_roles_are_observable() {
    use ferrex_remote_core::timeline::state_changed;
    let mut previous = idle();
    previous.session = Some(session(700, Rendering::Playing));
    let mut current = previous.clone();
    current.volume_ppm = 1;
    assert!(state_changed(&previous, &current, 0));
    current = previous.clone();
    current.accepts_remote_start = false;
    assert!(state_changed(&previous, &current, 0));
    current = previous.clone();
    current.session = None;
    assert!(state_changed(&previous, &current, 0));
    current = previous.clone();
    current.session.as_mut().unwrap().outputs = Limited::new(vec![Output {
        device: key(2),
        role: Role::Leader,
    }])
    .unwrap();
    assert!(state_changed(&previous, &current, 0));
    assert!(!state_changed(&previous, &previous, 30_000_000));
}
#[test]
fn cross_account_session_and_history_injection_cannot_steal_controls_or_outcomes()
 {
    let mut s = Sim::new();
    s.add(1, idle());
    source(&mut s, Rendering::Playing);
    let foreign = DeviceKey {
        account_id: uuid(200),
        client_device_id: uuid(1),
    };
    let mut state = idle();
    state.session = Some(session(700, Rendering::Paused));
    s.add_key(foreign, link(10), state);
    let e = s.intent(
        1,
        800,
        Intent::Control {
            session: SessionId(uuid(700)),
            action: Action::Pause,
        },
    );
    assert!(commands(&e).iter().all(|(l, _)| *l != link(10)));
    let mut state = idle();
    state.last_intents = Limited::new(vec![Remembered {
        intent: IntentKey {
            controller: key(1),
            id: uuid(800),
        },
        outcome: IntentOutcome::Done,
    }])
    .unwrap();
    let e = s.step(Event::Frame {
        link: link(10),
        frame: ClientFrame::State(state),
    });
    assert!(
        e.iter()
            .any(|e| matches!(e, Effect::Close { link: l } if *l == link(10)))
    );
}
#[test]
fn result_history_is_bounded_and_pending_command_ids_do_not_change_on_retransmit()
 {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    for id in 0..(MAX_RESULTS + 2) {
        s.intent(
            1,
            1000 + id as u128,
            Intent::Control {
                session: SessionId(uuid(8000)),
                action: Action::Pause,
            },
        );
    }
    assert_eq!(s.hub.counts().3, MAX_RESULTS);
    s.intent(1, 800, play(2));
    let original = s.traffic[0].1.id;
    s.traffic.clear();
    let e = s.advance(1_000_000);
    assert!(commands(&e).iter().any(|(_, c)| c.id == original));
    // Draining >64 command effects to one link resets only that link, with Error first.
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    for id in 0..65 {
        s.intent(
            1,
            50_000 + id,
            Intent::Volume {
                to: key(2),
                ppm: 100,
            },
        );
    }
    assert!(s.trace.iter().any(|e| matches!(e, Effect::Send { link: l, frame: ServerFrame::Error { code: ErrorCode::Overflow } } if *l == link(2))));
}

#[test]
fn control_wait_is_bounded_to_five_seconds_and_failures_follow_the_closed_set()
{
    let mut s = Sim::new();
    s.add(1, idle());
    source(&mut s, Rendering::Paused);
    s.intent(
        1,
        800,
        Intent::Control {
            session: SessionId(uuid(700)),
            action: Action::Play,
        },
    );
    s.traffic.clear();
    assert_eq!(
        terminal(&s.advance(5_000_000), 800),
        Some(Status::Failed {
            reason: FailedReason::Timeout
        })
    );
    let mut state = idle();
    state.accepts_remote_start = false;
    s.players.get_mut(&link(2)).unwrap().state = state;
    s.report(link(2));
    assert_eq!(
        terminal(&s.intent(1, 801, play(2)), 801),
        Some(Status::Failed {
            reason: FailedReason::NotAccepting
        })
    );
    let mut h = hello(idle());
    h.caps.video = false;
    s.step(Event::Connect {
        key: key(3),
        link: link(3),
        hello: h,
    });
    assert_eq!(
        terminal(&s.intent(1, 802, play(3)), 802),
        Some(Status::Failed {
            reason: FailedReason::NotCapable
        })
    );
}
#[test]
fn abrupt_restart_drops_pending_and_duplicate_old_results_cannot_finish_a_new_attempt()
 {
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    s.intent(1, 800, play(2));
    let old = s.traffic[0].1.clone();
    s.traffic.clear();
    s.hub = HubCore::new(uuid(998));
    for p in s.players.values().cloned().collect::<Vec<_>>() {
        s.step(Event::Connect {
            key: p.key,
            link: p.link,
            hello: hello(p.state),
        });
    }
    let e = s.intent(1, 800, play(2));
    let current = commands(&e)[0].1.clone();
    assert_ne!(old.id, current.id);
    let e = s.step(Event::Frame {
        link: link(2),
        frame: ClientFrame::Result {
            command: old.id,
            result: CommandResult::Ok,
        },
    });
    assert!(terminal(&e, 800).is_none());
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(800))], Status::Done);
}

#[test]
fn shared_play_session_traces_match_hub_assignment_without_wire_or_history_state()
 {
    #[derive(serde::Deserialize)]
    struct Trace {
        controller: DeviceKey,
        intent: uuid::Uuid,
        session: SessionId,
    }
    let traces: Vec<Trace> = serde_json::from_str(include_str!(
        "../../../fixtures/remote/play-session-v1.json"
    ))
    .unwrap();
    for trace in traces {
        assert_eq!(
            play_session(IntentKey {
                controller: trace.controller,
                id: trace.intent
            }),
            trace.session
        );
    }
    let mut s = Sim::new();
    s.add(1, idle());
    s.add(2, idle());
    let intent_key = IntentKey {
        controller: key(1),
        id: uuid(800),
    };
    let assigned = play_session(intent_key);
    s.intent(1, 800, play(2));
    s.drain();
    assert_eq!(
        s.players[&link(2)].state.session.as_ref().unwrap().id,
        assigned
    );
    // A latest-value report may now contain a later local session of the same
    // item. It cannot change the original authenticated Play's natural identity.
    s.players
        .get_mut(&link(2))
        .unwrap()
        .state
        .session
        .as_mut()
        .unwrap()
        .id = SessionId(uuid(999_999));
    s.report(link(2));
    let cached = s.intent(1, 800, play(2));
    assert_eq!(terminal(&cached, 800), Some(Status::Done));
    assert_eq!(play_session(intent_key), assigned);
    assert!(commands(&cached).is_empty());
    s.hub = HubCore::new(uuid(998));
    s.traffic.clear();
    for player in s.players.values().cloned().collect::<Vec<_>>() {
        s.step(Event::Connect {
            key: player.key,
            link: player.link,
            hello: hello(player.state),
        });
    }
    let rehydrated = s.intent(1, 800, play(2));
    assert_eq!(terminal(&rehydrated, 800), Some(Status::Done));
    assert_eq!(play_session(intent_key), assigned);
    assert!(commands(&rehydrated).is_empty());
}

#[test]
fn more_than_256_live_devices_retain_all_ownership_floors_and_wire_entries() {
    let mut hub = HubCore::new(uuid(999));
    let now = Now {
        us: 0,
        unix_ms: 1000,
    };
    let mut effects = Vec::new();
    for id in 1..=300 {
        let mut state = idle();
        state.session = Some(session(10_000 + id, Rendering::Paused));
        effects = hub.step(
            Event::Connect {
                key: key(id),
                link: link(id),
                hello: hello(state),
            },
            now,
        );
        assert!(!effects.iter().any(|e| matches!(e, Effect::Close { .. })));
    }
    assert_eq!(hub.counts().0, 300);
    assert_eq!(hub.counts().1, 300);
    let roster = effects
        .iter()
        .find_map(|e| match e {
            Effect::Roster { roster, .. } => Some(roster.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(roster.devices.len(), 300);
    let text =
        serde_json::to_string(&ServerFrame::Roster(roster.clone())).unwrap();
    assert!(text.len() < MAX_MESSAGE_BYTES);
    let ServerFrame::Roster(decoded) = serde_json::from_str(&text).unwrap()
    else {
        panic!("roster")
    };
    assert_eq!(decoded, roster);
}
