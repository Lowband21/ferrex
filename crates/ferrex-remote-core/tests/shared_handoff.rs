mod sim;
use ferrex_remote_core::{hub::*, timeline::*, wire::*};
use sim::*;
fn moving(to: u128) -> Intent {
    Intent::Move {
        session: SessionId(uuid(700)),
        to: key(to),
        replace: false,
    }
}
fn setup(rendering: Rendering) -> Sim {
    let mut s = Sim::new();
    s.add(1, idle());
    let mut state = idle();
    state.session = Some(session(700, rendering));
    s.add(2, state);
    s.add(3, idle());
    s.add(4, idle());
    s
}
fn take(s: &mut Sim, is: impl Fn(&CommandBody) -> bool) -> (LinkId, Command) {
    let n = s
        .traffic
        .iter()
        .position(|(_, c)| is(&c.body))
        .expect("expected command");
    s.traffic.remove(n)
}
fn prepare(s: &mut Sim) -> Command {
    s.intent(1, 800, moving(3));
    let (l, c) = take(s, |b| {
        matches!(
            b,
            CommandBody::Load {
                start: Start::Prepare,
                ..
            }
        )
    });
    s.traffic.clear();
    s.execute(l, c.clone());
    c
}
fn follow(s: &mut Sim) -> Command {
    let (_, c) = take(s, |b| matches!(b, CommandBody::Follow { .. }));
    s.traffic.clear();
    c
}
fn result(s: &mut Sim, command: &Command) -> Vec<Effect> {
    s.step(Event::Frame {
        link: link(3),
        frame: ClientFrame::Result {
            command: command.id,
            result: CommandResult::Ok,
        },
    })
}
fn no_promotion(e: &[Effect]) {
    assert!(!commands(e).iter().any(|(_, c)| matches!(
        c.body,
        CommandBody::Adopt { .. } | CommandBody::Release { .. }
    )));
}
#[test]
fn playing_and_paused_prepare_follow_promote_in_place_then_release() {
    for rendering in [Rendering::Playing, Rendering::Paused] {
        let mut s = setup(rendering);
        let original = s.players[&link(2)].state.clone();
        let prep = prepare(&mut s);
        assert!(prep.intent.is_none());
        assert_eq!(s.players[&link(2)].state, original);
        assert!(s.outcomes.is_empty());
        assert!(s.players[&link(3)].state.last_intents.is_empty());
        no_promotion(&s.trace);
        let f = follow(&mut s);
        assert!(f.intent.is_none());
        s.execute(link(3), f);
        let (_, adopt) =
            take(&mut s, |b| matches!(b, CommandBody::Adopt { .. }));
        assert!(s.outcomes.is_empty());
        assert_eq!(s.players[&link(2)].state, original);
        let before =
            s.players[&link(3)].state.session.as_ref().unwrap().clone();
        s.apply_only(link(3), &adopt);
        let after = s.players[&link(3)].state.session.as_ref().unwrap();
        assert_eq!(after.timeline, before.timeline);
        assert_eq!(after.rendering, rendering);
        assert_eq!(after.role, Role::Leader);
        assert!(
            !commands(&s.trace)
                .iter()
                .any(|(_, c)| matches!(c.body, CommandBody::Release { .. }))
        );
        s.report(link(3));
        assert_eq!(s.outcomes[&(link(1), uuid(800))], Status::Done);
        s.drain();
        assert!(s.players[&link(2)].state.session.is_none());
    }
}
#[test]
fn followers_never_tie_release_leaders_or_become_control_source() {
    let mut s = setup(Rendering::Playing);
    prepare(&mut s);
    s.traffic.clear();
    let follower = s
        .players
        .get_mut(&link(3))
        .unwrap()
        .state
        .session
        .as_mut()
        .unwrap();
    follower.rendering = Rendering::Playing; // even a malicious high Follower revision is not authority
    follower.owner_rev = serde_json::from_str("999999999").unwrap();
    no_promotion(&s.report(link(3)));
    no_promotion(&s.step(Event::Tick));
    s.intent(
        1,
        801,
        Intent::Control {
            session: SessionId(uuid(700)),
            action: Action::Pause,
        },
    );
    assert!(
        commands(&s.trace).iter().any(|(l, c)| *l == link(2)
            && matches!(c.body, CommandBody::Control { .. }))
    );
    assert_eq!(
        s.players[&link(2)].state.session.as_ref().unwrap().role,
        Role::Leader
    );
}
#[test]
fn ready_state_and_wrong_or_premature_result_cannot_complete_follow() {
    let mut s = setup(Rendering::Paused);
    prepare(&mut s);
    let f = follow(&mut s);
    no_promotion(&result(&mut s, &f)); // Result without a post-Follow State is insufficient
    assert!(s.outcomes.is_empty());
    s.apply_only(link(3), &f);
    no_promotion(&s.report(link(3))); // State alone insufficient
    let mut old = f.clone();
    old.id = uuid(111);
    no_promotion(&result(&mut s, &old));
    assert!(s.outcomes.is_empty());
    assert!(
        commands(&result(&mut s, &f))
            .iter()
            .any(|(_, c)| matches!(c.body, CommandBody::Adopt { .. }))
    );
}

#[test]
fn follow_result_accepts_measured_half_second_bound_but_never_more() {
    for rendering in [Rendering::Playing, Rendering::Paused] {
        for error in [-500_001i64, -500_000, 500_000, 500_001] {
            let mut s = setup(rendering);
            prepare(&mut s);
            let f = follow(&mut s);
            s.apply_only(link(3), &f);
            let target = s
                .players
                .get_mut(&link(3))
                .unwrap()
                .state
                .session
                .as_mut()
                .unwrap();
            target.timeline.position_us =
                (target.timeline.position_us as i64 + error) as u64;
            no_promotion(&s.report(link(3)));
            let promoted = commands(&result(&mut s, &f))
                .iter()
                .any(|(_, c)| matches!(c.body, CommandBody::Adopt { .. }));
            assert_eq!(
                promoted,
                error.unsigned_abs() <= 500_000,
                "{rendering:?}, error {error}"
            );
            assert!(
                s.outcomes.is_empty(),
                "Adopt still requires its native Leader report"
            );
        }
    }
}
#[test]
fn source_seek_pause_rate_and_buffering_invalidate_current_alignment() {
    for change in 0..4 {
        let mut s = setup(Rendering::Playing);
        prepare(&mut s);
        let old = follow(&mut s);
        s.apply_only(link(3), &old);
        s.report(link(3));
        s.traffic.clear();
        let source = s
            .players
            .get_mut(&link(2))
            .unwrap()
            .state
            .session
            .as_mut()
            .unwrap();
        match change {
            0 => source.timeline.position_us += 1_000,
            1 => {
                source.rendering = Rendering::Paused;
                source.timeline.rate_ppm = 0;
            }
            2 => source.timeline.rate_ppm = 1_500_000,
            _ => {
                source.rendering = Rendering::Buffering;
                source.timeline.rate_ppm = 0;
            }
        }
        no_promotion(&s.report(link(2)));
        let new = follow(&mut s);
        assert_ne!(old.id, new.id);
        no_promotion(&result(&mut s, &old));
        assert!(s.outcomes.is_empty());
        if change == 3 {
            s.execute(link(3), new);
            assert!(s.outcomes.is_empty());
        } else {
            s.execute(link(3), new);
            s.drain();
            assert_eq!(s.outcomes[&(link(1), uuid(800))], Status::Done);
        }
    }
}
#[test]
fn delayed_old_state_before_replacement_prepare_requires_current_follow_result()
{
    let mut s = setup(Rendering::Paused);
    prepare(&mut s);
    let f1 = follow(&mut s);
    s.apply_only(link(3), &f1);
    let old_state = s.players[&link(3)].state.clone();
    let effects = s.intent(1, 801, moving(3));
    let stream = commands(&effects)
        .into_iter()
        .filter(|(l, _)| *l == link(3))
        .map(|(_, c)| c)
        .collect::<Vec<_>>();
    assert!(matches!(stream[0].body, CommandBody::Discard { .. }));
    assert!(matches!(
        stream[1].body,
        CommandBody::Load {
            start: Start::Prepare,
            ..
        }
    ));
    no_promotion(&s.step(Event::Frame {
        link: link(3),
        frame: ClientFrame::State(old_state.clone()),
    }));
    no_promotion(&result(&mut s, &f1));
    s.traffic.clear();
    s.execute(link(3), stream[0].clone());
    s.execute(link(3), stream[1].clone());
    let f2 = follow(&mut s);
    assert_ne!(f1.id, f2.id);
    no_promotion(&s.step(Event::Frame {
        link: link(3),
        frame: ClientFrame::State(old_state),
    }));
    no_promotion(&result(&mut s, &f1));
    assert!(!s.outcomes.contains_key(&(link(1), uuid(801))));
    s.execute(link(3), f2);
    s.drain();
    assert_eq!(
        s.outcomes[&(link(1), uuid(800))],
        Status::Failed {
            reason: FailedReason::Superseded
        }
    );
    assert_eq!(s.outcomes[&(link(1), uuid(801))], Status::Done);
}
#[test]
fn fifo_discard_cancels_ordinary_async_completion_before_replacement() {
    let mut s = setup(Rendering::Playing);
    s.intent(1, 800, moving(3));
    let (l, old) = take(&mut s, |b| matches!(b, CommandBody::Load { .. }));
    s.traffic.clear();
    s.begin_load(l, old.clone());
    let effects = s.intent(1, 801, moving(3));
    let stream = commands(&effects)
        .into_iter()
        .filter(|(l, _)| *l == link(3))
        .map(|(_, c)| c)
        .collect::<Vec<_>>();
    s.traffic.clear();
    s.execute(l, stream[0].clone());
    assert!(!s.complete_load(l, &old));
    s.begin_load(l, stream[1].clone());
    assert!(!s.complete_load(l, &old));
    assert!(s.complete_load(l, &stream[1]));
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(801))], Status::Done);
    assert_eq!(
        s.players
            .values()
            .filter(|p| p
                .state
                .session
                .as_ref()
                .is_some_and(|s| s.id == SessionId(uuid(700))))
            .count(),
        1
    );
}
#[test]
fn pre_promotion_failure_and_deadline_leave_source_unchanged_and_discard_only_follower()
 {
    for fail in [true, false] {
        let mut s = setup(Rendering::Playing);
        let original = s.players[&link(2)].state.clone();
        if fail {
            s.players.get_mut(&link(3)).unwrap().fail_next_load =
                Some(Text::new("local failure").unwrap());
        }
        prepare(&mut s);
        if !fail {
            s.traffic.clear();
            for _ in 0..4 {
                s.ping_all();
                s.advance(5_000_000);
                s.traffic.retain(|(_, c)| {
                    matches!(c.body, CommandBody::Discard { .. })
                });
            }
        }
        s.drain();
        assert!(matches!(
            s.outcomes[&(link(1), uuid(800))],
            Status::Failed { .. }
        ));
        if fail {
            assert_eq!(s.players[&link(2)].state, original);
        } else {
            let source = s.players[&link(2)].state.session.as_ref().unwrap();
            assert_eq!(source.id, original.session.as_ref().unwrap().id);
            assert_eq!(source.rendering, Rendering::Playing);
        }
        assert!(s.players[&link(3)].state.session.is_none());
        no_promotion(&s.trace);
    }
}
#[test]
fn unavailable_source_cannot_synchronize_and_fails_within_existing_bound() {
    let mut s = setup(Rendering::Playing);
    let original = s.players[&link(2)].state.clone();
    s.step(Event::Lost { link: link(2) });
    s.intent(1, 800, moving(3));
    assert!(s.traffic.is_empty());
    for _ in 0..4 {
        s.ping_all();
        s.advance(5_000_000);
    }
    assert_eq!(
        s.outcomes[&(link(1), uuid(800))],
        Status::Failed {
            reason: FailedReason::Timeout
        }
    );
    assert_eq!(s.players[&link(2)].state, original);
}
#[test]
fn local_new_session_takeover_cancels_async_follower_and_ignores_natural_key_cleanup()
 {
    let mut s = setup(Rendering::Paused);
    s.intent(1, 800, moving(3));
    let (l, c) = take(&mut s, |b| matches!(b, CommandBody::Load { .. }));
    s.traffic.clear();
    s.begin_load(l, c.clone());
    s.local_start(l, session(701, Rendering::Playing));
    assert!(!s.complete_load(l, &c));
    let discard = Command {
        id: uuid(55),
        intent: None,
        body: CommandBody::Discard {
            session: SessionId(uuid(700)),
            item: item(500),
        },
    };
    s.apply_only(l, &discard);
    assert_eq!(
        s.players[&l].state.session.as_ref().unwrap().id,
        SessionId(uuid(701))
    );
    for _ in 0..9 {
        s.ping_all();
        s.advance(5_000_000);
    }
    s.drain();
    assert_eq!(
        s.players[&l].state.session.as_ref().unwrap().id,
        SessionId(uuid(701))
    );
}
#[test]
fn target_loss_and_welcome_cancel_unpromoted_load_without_rollback() {
    for reset in [true, false] {
        let mut s = setup(Rendering::Playing);
        s.intent(1, 800, moving(3));
        let (l, c) = take(&mut s, |b| matches!(b, CommandBody::Load { .. }));
        s.traffic.clear();
        s.begin_load(l, c.clone());
        if reset {
            s.hub = HubCore::new(uuid(998));
            s.reconnect_link(l, link(33));
            assert!(s.players[&link(33)].state.session.is_none());
            assert!(!s.complete_load(l, &c));
        } else {
            s.step(Event::Overflow { link: l });
            assert!(s.players[&l].state.session.is_none());
            assert!(!s.complete_load(l, &c));
        }
        assert_eq!(
            s.players[&link(2)]
                .state
                .session
                .as_ref()
                .unwrap()
                .rendering,
            Rendering::Playing
        );
        no_promotion(&s.trace);
    }
}
#[test]
fn executed_promotion_lost_report_times_out_and_restores_original_source() {
    let mut s = setup(Rendering::Playing);
    prepare(&mut s);
    let f = follow(&mut s);
    s.execute(link(3), f);
    let (_, adopt) = take(&mut s, |b| matches!(b, CommandBody::Adopt { .. }));
    s.traffic.clear();
    s.apply_only(link(3), &adopt);
    for _ in 0..4 {
        s.ping_all();
        s.advance(5_000_000);
        // Hold retries of the original promotion, not failure cleanup.
        s.traffic.retain(|(_, c)| c.id != adopt.id);
    }
    let failure = Status::Failed {
        reason: FailedReason::Timeout,
    };
    assert_eq!(s.outcomes[&(link(1), uuid(800))], failure);
    s.drain();
    assert!(s.players[&link(3)].state.session.is_none());
    let restored = s.players[&link(2)].state.session.as_ref().unwrap();
    assert_eq!(restored.id, SessionId(uuid(700)));
    assert_eq!(restored.rendering, Rendering::Playing);
    let CommandBody::Adopt {
        owner_rev: issued, ..
    } = adopt.body
    else {
        panic!()
    };
    assert!(restored.owner_rev > issued);
    s.report(link(3));
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(800))], failure);
}

#[test]
fn held_preferred_and_fallback_promotion_cancel_or_timeout_restores_source() {
    for fallback in [false, true] {
        for cancel in [false, true] {
            for target_replaced in [false, true] {
                let mut s = setup(Rendering::Playing);
                prepare(&mut s);
                if fallback {
                    s.now.us = 4_000_001;
                    s.step(Event::Tick);
                    s.traffic.retain(|(_, c)| {
                        !matches!(c.body, CommandBody::Follow { .. })
                    });
                    for _ in 0..12 {
                        if s.traffic.iter().any(|(_, c)| {
                            matches!(c.body, CommandBody::Adopt { .. })
                        }) {
                            break;
                        }
                        let (l, c) = s.traffic.remove(0);
                        s.execute(l, c);
                    }
                } else {
                    let f = follow(&mut s);
                    s.execute(link(3), f);
                }
                let (_, adopt) = take(&mut s, |body| {
                    matches!(body, CommandBody::Adopt { .. })
                });
                s.traffic.clear();
                s.apply_only(link(3), &adopt);
                let held = s.players[&link(3)].state.clone();
                if target_replaced {
                    s.players.get_mut(&link(3)).unwrap().state.session =
                        Some(session(999, Rendering::Playing));
                }
                let failure = if cancel {
                    let reason = FailedReason::Superseded;
                    s.players.get_mut(&link(1)).unwrap().state.remember(
                        Remembered {
                            intent: IntentKey {
                                controller: key(1),
                                id: uuid(800),
                            },
                            outcome: IntentOutcome::Failed {
                                reason: reason.clone(),
                            },
                        },
                    );
                    s.report(link(1));
                    Status::Failed { reason }
                } else {
                    while s.now.us < 20_000_000 {
                        s.ping_all();
                        s.advance(1_000_000);
                        s.traffic.retain(|(_, c)| c.id != adopt.id);
                    }
                    Status::Failed {
                        reason: FailedReason::Timeout,
                    }
                };
                // Deliver the held promoted report after failure and before its
                // cleanup. An unrelated local session instead reports its own key.
                s.step(Event::Frame {
                    link: link(3),
                    frame: ClientFrame::State(if target_replaced {
                        s.players[&link(3)].state.clone()
                    } else {
                        held
                    }),
                });
                s.step(Event::Frame {
                    link: link(3),
                    frame: ClientFrame::Result {
                        command: adopt.id,
                        result: CommandResult::Ok,
                    },
                });
                s.drain();
                assert_eq!(
                    s.outcomes[&(link(1), uuid(800))],
                    failure,
                    "fallback={fallback} cancel={cancel}"
                );
                let source =
                    s.players[&link(2)].state.session.as_ref().unwrap();
                assert_eq!(source.id, SessionId(uuid(700)));
                assert_eq!(source.rendering, Rendering::Playing);
                if target_replaced {
                    assert_eq!(
                        s.players[&link(3)].state.session.as_ref().unwrap().id,
                        SessionId(uuid(999))
                    );
                } else {
                    assert!(s.players[&link(3)].state.session.is_none());
                }
                s.apply_only(link(3), &adopt);
                s.report(link(3));
                s.drain();
                assert_eq!(s.outcomes[&(link(1), uuid(800))], failure);
                if target_replaced {
                    assert_eq!(
                        s.players[&link(3)].state.session.as_ref().unwrap().id,
                        SessionId(uuid(999))
                    );
                } else {
                    assert!(s.players[&link(3)].state.session.is_none());
                }
            }
        }
    }
}
#[test]
fn clock_reset_minimum_rtt_future_anchors_and_drift_policy_are_executable() {
    let mut clock = ClockSync::default();
    assert!(clock.observe(uuid(999), 100, 1100, 1100, 300));
    assert_eq!(clock.server_us(1000), Some(1900));
    assert_eq!(clock.uncertainty_us(), Some(100));
    assert!(clock.observe(uuid(999), 1000, 1900, 1900, 1100));
    assert!(clock.uncertainty_us().unwrap() <= 100);
    let leader = session(700, Rendering::Playing);
    let scheduled = clock.future(leader.timeline, 2000).unwrap();
    assert!(scheduled.anchor_us > clock.server_us(2000).unwrap());
    assert_eq!(
        scheduled.position_at(scheduled.anchor_us),
        leader.timeline.position_at(scheduled.anchor_us)
    );
    clock.reset(uuid(998));
    assert!(clock.server_us(10).is_none());
    assert!(clock.future(leader.timeline, 10).is_none());
    assert!(!clock.observe(uuid(998), 10, 30, 20, 40));
}
#[test]
fn shared_outputs_publish_discontinuities_and_fifteen_ms_drift() {
    for rendering in [Rendering::Playing, Rendering::Paused] {
        let leader = session(700, rendering);
        assert!(!shared_needs_state(&leader, &leader, 30_000_000, false));
        assert!(shared_needs_state(&leader, &leader, 1, true));
        let mut drift = leader.clone();
        drift.timeline.position_us += 15_000;
        assert!(shared_needs_state(&leader, &drift, 0, false));
    }
}

#[test]
fn clock_window_reclaims_samples_and_estimates_slow_equal_rtt_drift() {
    let mut clock = ClockSync::default();
    for n in 0..40u64 {
        let c = n * 1_000_000;
        let offset = 1000 + n * 100; // synthetic 100 ppm drift, constant RTT
        assert!(clock.observe(
            uuid(999),
            c,
            c + offset + 50,
            c + offset + 50,
            c + 100
        ));
    }
    // A retained minimum-RTT sample alone would map this to <=50_003_400.
    assert!(clock.server_us(50_000_000).unwrap() > 50_004_000);
    assert_eq!(clock.uncertainty_us(), Some(50));
    let before = clock.server_us(50_000_000);
    // A ping that took 90 of its 100 ms on the way there.
    clock.observe(uuid(999), 50_000_000, 50_095_000, 50_095_000, 50_100_000);
    assert_eq!(clock.uncertainty_us(), Some(50));
    assert!(
        clock
            .server_us(50_000_000)
            .unwrap()
            .abs_diff(before.unwrap())
            < 100
    ); // bounded-window reclamation may advance the low-RTT reference
}
#[test]
fn move_loading_extends_to_existing_45s_cap_but_alignment_never_extends_it() {
    let mut s = setup(Rendering::Playing);
    s.intent(1, 800, moving(3));
    let (l, c) = take(&mut s, |b| matches!(b, CommandBody::Load { .. }));
    s.traffic.clear();
    s.begin_load(l, c);
    for _ in 0..8 {
        s.ping_all();
        s.advance(5_000_000);
        s.report(l);
        s.traffic.clear();
        assert!(s.outcomes.is_empty());
    }
    s.ping_all();
    s.advance(5_000_000);
    assert_eq!(
        s.outcomes[&(link(1), uuid(800))],
        Status::Failed {
            reason: FailedReason::Timeout
        }
    );
    s.drain();
    assert!(s.players[&l].state.session.is_none());
    assert_eq!(
        s.players[&link(2)]
            .state
            .session
            .as_ref()
            .unwrap()
            .rendering,
        Rendering::Playing
    );
}
#[test]
fn restart_cancels_follower_and_outbox_reprepares_without_remembering_partial_move()
 {
    let mut s = setup(Rendering::Playing);
    prepare(&mut s);
    let old = follow(&mut s);
    s.apply_only(link(3), &old);
    s.traffic.clear();
    assert!(s.players[&link(3)].state.last_intents.is_empty());
    s.hub = HubCore::new(uuid(998));
    let players = s.players.values().cloned().collect::<Vec<_>>();
    for p in players {
        s.reconnect_link(p.link, LinkId(uuid(p.link.0.as_u128() + 100_000)));
    }
    assert!(s.players[&s.active[&key(3)]].state.session.is_none());
    s.replay_outbox();
    s.drain();
    assert_eq!(
        s.consumed[&IntentKey {
            controller: key(1),
            id: uuid(800)
        }],
        IntentOutcome::Done
    );
    assert!(s.outbox.is_empty());
    assert_eq!(
        s.players
            .iter()
            .filter(|(l, _)| s.is_current(**l))
            .filter(|(_, p)| p
                .state
                .session
                .as_ref()
                .is_some_and(|s| s.id == SessionId(uuid(700))))
            .count(),
        1
    );
}
#[test]
fn promotion_before_replacement_prepare_never_demotes_higher_leader() {
    let mut s = setup(Rendering::Playing);
    prepare(&mut s);
    let f = follow(&mut s);
    s.execute(link(3), f);
    let (_, adopt) = take(&mut s, |b| matches!(b, CommandBody::Adopt { .. }));
    s.traffic.clear();
    let effects = s.intent(1, 801, moving(3));
    let stream = commands(&effects)
        .into_iter()
        .filter(|(l, _)| *l == link(3))
        .map(|(_, c)| c)
        .collect::<Vec<_>>();
    s.traffic.clear();
    s.apply_only(link(3), &adopt);
    let promoted = s.players[&link(3)].state.session.clone();
    s.execute(link(3), stream[0].clone());
    assert_eq!(s.players[&link(3)].state.session, promoted);
    s.execute(link(3), stream[1].clone());
    assert_eq!(s.players[&link(3)].state.session, promoted);
    s.drain();
    assert!(s.players[&link(2)].state.session.is_none());
    assert_eq!(
        s.outcomes[&(link(1), uuid(800))],
        Status::Failed {
            reason: FailedReason::Superseded
        }
    );
}

#[test]
fn source_item_session_or_stop_supersedes_handoff_without_undoing_local_input()
{
    for change in 0..3 {
        let mut s = setup(Rendering::Playing);
        prepare(&mut s);
        let _ = follow(&mut s);
        let state = &mut s.players.get_mut(&link(2)).unwrap().state;
        match change {
            0 => state.session.as_mut().unwrap().item = item(501),
            1 => state.session = Some(session(701, Rendering::Paused)),
            _ => state.session = None,
        }
        let local = state.clone();
        s.report(link(2));
        s.drain();
        assert_eq!(
            s.outcomes[&(link(1), uuid(800))],
            Status::Failed {
                reason: FailedReason::Superseded
            }
        );
        assert_eq!(s.players[&link(2)].state, local);
        assert!(s.players[&link(3)].state.session.is_none());
        no_promotion(&s.trace);
    }
}
#[test]
fn different_controller_supersession_is_serialized_and_volume_does_not_cancel_follow()
 {
    let mut s = setup(Rendering::Playing);
    prepare(&mut s);
    let old = follow(&mut s);
    s.intent(4, 801, moving(3));
    no_promotion(&result(&mut s, &old));
    s.drain();
    assert_eq!(
        s.outcomes[&(link(1), uuid(800))],
        Status::Failed {
            reason: FailedReason::Superseded
        }
    );
    assert_eq!(s.outcomes[&(link(4), uuid(801))], Status::Done);
    let mut s = setup(Rendering::Playing);
    prepare(&mut s);
    let current = follow(&mut s);
    s.intent(
        4,
        801,
        Intent::Volume {
            to: key(3),
            ppm: 123_456,
        },
    );
    let (l, c) = take(&mut s, |b| matches!(b, CommandBody::Volume { .. }));
    s.execute(l, c);
    s.execute(link(3), current);
    s.drain();
    assert_eq!(s.players[&link(3)].state.volume_ppm, 123_456);
    assert_eq!(s.outcomes[&(link(1), uuid(800))], Status::Done);
}

#[test]
fn stale_adopt_after_local_new_session_cannot_remember_whole_move_done_on_restart()
 {
    let mut s = setup(Rendering::Playing);
    prepare(&mut s);
    let f = follow(&mut s);
    s.execute(link(3), f);
    let (_, adopt) = take(&mut s, |b| matches!(b, CommandBody::Adopt { .. }));
    s.traffic.clear();
    s.local_start(link(3), session(701, Rendering::Playing));
    let local = s.players[&link(3)].state.session.clone();
    s.apply_only(link(3), &adopt);
    assert_eq!(s.players[&link(3)].state.session, local);
    assert!(s.players[&link(3)].state.last_intents.is_empty());
    s.hub = HubCore::new(uuid(998));
    s.traffic.clear();
    for p in s.players.values().cloned().collect::<Vec<_>>() {
        s.reconnect_link(p.link, LinkId(uuid(p.link.0.as_u128() + 100_000)));
    }
    s.replay_outbox();
    assert!(!s.consumed.contains_key(&IntentKey {
        controller: key(1),
        id: uuid(800)
    }));
    for _ in 0..4 {
        s.ping_all();
        s.advance(5_000_000);
    }
    assert_eq!(
        s.consumed[&IntentKey {
            controller: key(1),
            id: uuid(800)
        }],
        IntentOutcome::Failed {
            reason: FailedReason::Timeout
        }
    );
}
