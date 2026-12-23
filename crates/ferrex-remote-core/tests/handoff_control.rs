mod sim;
use ferrex_remote_core::{hub::*, wire::*};
use sim::*;

fn setup() -> Sim {
    let mut s = Sim::new();
    s.add(1, idle());
    let mut state = idle();
    let mut playing = session(700, Rendering::Playing);
    playing.queue = Limited::new(vec![item(501), item(502)]).unwrap();
    state.session = Some(playing);
    s.add(2, state);
    s.add(3, idle());
    s.add(4, idle());
    s
}
fn moving() -> Intent {
    Intent::Move {
        session: SessionId(uuid(700)),
        to: key(3),
        replace: false,
    }
}
fn seek() -> Intent {
    Intent::Control {
        session: SessionId(uuid(700)),
        action: Action::Seek {
            item: uuid(500),
            us: 42_000_000,
        },
    }
}
fn take(
    s: &mut Sim,
    predicate: impl Fn(&CommandBody) -> bool,
) -> (LinkId, Command) {
    let n = s
        .traffic
        .iter()
        .position(|(_, c)| predicate(&c.body))
        .expect("expected phase command");
    s.traffic.remove(n)
}
// Hold one issued phase's acknowledgement/report. Its native application still
// precedes later commands on that same FIFO link.
fn phase(s: &mut Sim, phase: usize) -> (LinkId, Command) {
    s.intent(1, 800, moving());
    let prepare = take(s, |b| {
        matches!(
            b,
            CommandBody::Load {
                start: Start::Prepare,
                ..
            }
        )
    });
    if phase == 0 {
        return prepare;
    }
    s.traffic.clear();
    s.execute(prepare.0, prepare.1);
    let follow = take(s, |b| matches!(b, CommandBody::Follow { .. }));
    s.traffic.clear();
    if phase == 1 {
        return follow;
    }
    if phase == 2 {
        s.execute(follow.0, follow.1);
        return take(s, |b| matches!(b, CommandBody::Adopt { .. }));
    }
    s.now.us = 4_000_001;
    s.step(Event::Tick);
    s.traffic
        .retain(|(_, c)| !matches!(c.body, CommandBody::Follow { .. }));
    let mut command = take(s, |b| {
        matches!(
            b,
            CommandBody::Control {
                action: Action::Pause,
                ..
            }
        )
    });
    for _ in 3..phase {
        s.traffic.clear();
        s.execute(command.0, command.1);
        command = s.traffic.remove(0);
    }
    command
}
fn seek_commands(effects: &[Effect]) -> Vec<(LinkId, Command)> {
    commands(effects)
        .into_iter()
        .filter(|(_, c)| {
            matches!(
                c.body,
                CommandBody::Control {
                    action: Action::Seek { us: 42_000_000, .. },
                    ..
                }
            )
        })
        .collect()
}

#[test]
fn human_seek_falls_back_once_from_every_handoff_phase_and_preserves_queue() {
    for phase_index in 0..8 {
        let mut s = setup();
        let held = phase(&mut s, phase_index);
        s.traffic.clear();
        s.apply_only(held.0, &held.1);
        let held_state = s.players[&held.0].state.clone();
        let effects = s.intent(1, 801, seek());
        assert_eq!(
            s.outcomes[&(link(1), uuid(800))],
            Status::Failed {
                reason: FailedReason::Superseded
            }
        );
        assert!(seek_commands(&effects).iter().all(|(l, _)| *l == link(2)));
        if matches!(held.1.body, CommandBody::Adopt { .. }) {
            assert!(
                seek_commands(&effects).is_empty(),
                "promotion requires factual source restoration"
            );
            let (_, restore) =
                take(&mut s, |b| matches!(b, CommandBody::Adopt { .. }));
            s.apply_only(link(2), &restore);
            assert!(
                seek_commands(&s.step(Event::Tick)).is_empty(),
                "application without report is insufficient"
            );
            s.report(link(2));
            s.step(Event::Tick);
        }
        // A delayed old phase report/result cannot revive the superseded Move.
        s.step(Event::Frame {
            link: held.0,
            frame: ClientFrame::State(held_state),
        });
        s.step(Event::Frame {
            link: held.0,
            frame: ClientFrame::Result {
                command: held.1.id,
                result: CommandResult::Ok,
            },
        });
        s.drain();
        assert_eq!(
            s.outcomes[&(link(1), uuid(801))],
            Status::Done,
            "phase {phase_index}"
        );
        let source = s.players[&link(2)].state.session.as_ref().unwrap();
        assert_eq!(
            source.timeline.position_us, 42_000_000,
            "phase {phase_index}"
        );
        assert_eq!(source.rendering, Rendering::Playing);
        assert_eq!(source.queue.to_vec(), vec![item(501), item(502)]);
        assert!(s.players[&link(3)].state.session.is_none());
        let sent = seek_commands(&s.trace);
        assert!(!sent.is_empty());
        assert!(sent.iter().all(|(l, _)| *l == link(2)));
        let id = sent[0].1.id;
        assert!(sent.iter().all(|(_, c)| c.id == id));
        assert_eq!(s.players[&link(2)].executions[&id], 1);
        s.intent(1, 801, seek());
        s.drain();
        assert_eq!(s.players[&link(2)].executions[&id], 1);
    }
}

#[test]
fn a_new_move_waits_for_existing_native_control_and_uses_its_fresh_timeline() {
    let mut s = setup();
    s.intent(1, 801, seek());
    let (executor, control) =
        take(&mut s, |b| matches!(b, CommandBody::Control { .. }));
    let effects = s.intent(1, 800, moving());
    assert!(
        !commands(&effects)
            .iter()
            .any(|(_, c)| matches!(c.body, CommandBody::Load { .. }))
    );
    assert!(
        !commands(&s.step(Event::Tick))
            .iter()
            .any(|(_, c)| matches!(c.body, CommandBody::Load { .. }))
    );
    s.execute(executor, control);
    let (_, prepare) = take(&mut s, |b| matches!(b, CommandBody::Load { .. }));
    assert!(matches!(
        prepare.body,
        CommandBody::Load {
            from: From::At { us: 42_000_000 },
            ..
        }
    ));
    s.execute(link(3), prepare);
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(800))], Status::Done);
    assert_eq!(
        s.players[&link(3)]
            .state
            .session
            .as_ref()
            .unwrap()
            .timeline
            .position_us,
        42_000_000
    );
}

#[test]
fn eof_item_continuation_supersedes_every_phase_without_advancing_old_commands()
{
    for phase_index in 0..8 {
        let mut s = setup();
        let held = phase(&mut s, phase_index);
        s.traffic.clear();
        s.apply_only(held.0, &held.1);
        let source = s
            .players
            .get_mut(&link(2))
            .unwrap()
            .state
            .session
            .as_mut()
            .unwrap();
        source.item = item(501);
        source.timeline.position_us = 0;
        source.rendering = Rendering::Playing;
        source.timeline.rate_ppm = 1_000_000;
        source.queue = Limited::new(vec![item(502)]).unwrap();
        s.report(link(2));
        assert_eq!(
            s.outcomes[&(link(1), uuid(800))],
            Status::Failed {
                reason: FailedReason::Superseded
            }
        );
        let effects = s.step(Event::Frame {
            link: held.0,
            frame: ClientFrame::Result {
                command: held.1.id,
                result: CommandResult::Ok,
            },
        });
        assert!(commands(&effects).iter().all(|(_, c)| !matches!(c.body,
            CommandBody::Adopt { ref item, .. } if *item == item_old())));
        s.report(held.0);
        s.drain();
        let source = s.players[&link(2)].state.session.as_ref().unwrap();
        assert_eq!(source.item, item(501), "phase {phase_index}");
        assert_eq!(source.rendering, Rendering::Playing);
        assert_eq!(source.queue.to_vec(), vec![item(502)]);
        assert!(s.players[&link(3)].state.session.is_none());
    }
}
fn item_old() -> Item {
    item(500)
}

#[test]
fn eof_during_unreported_restoration_refreshes_item_and_never_seeks_the_next_item()
 {
    let mut s = setup();
    let (target, adopt) = phase(&mut s, 2);
    s.apply_only(target, &adopt);
    s.traffic.clear();
    s.intent(1, 801, seek());
    let (_, obsolete_restore) =
        take(&mut s, |b| matches!(b, CommandBody::Adopt { .. }));
    let source = s
        .players
        .get_mut(&link(2))
        .unwrap()
        .state
        .session
        .as_mut()
        .unwrap();
    source.item = item(501);
    source.rendering = Rendering::Loading;
    source.queue = Limited::new(vec![item(502)]).unwrap();
    assert!(seek_commands(&s.report(link(2))).is_empty());
    s.apply_only(link(2), &obsolete_restore); // old item is deliberately a no-op
    s.players
        .get_mut(&link(2))
        .unwrap()
        .state
        .session
        .as_mut()
        .unwrap()
        .rendering = Rendering::Playing;
    s.report(link(2));
    s.report(target);
    s.drain();
    assert_eq!(
        s.outcomes[&(link(1), uuid(801))],
        Status::Failed {
            reason: FailedReason::ItemMismatch
        }
    );
    assert!(seek_commands(&s.trace).is_empty());
    assert_eq!(
        s.players[&link(2)].state.session.as_ref().unwrap().item,
        item(501)
    );
    assert!(s.players[&link(3)].state.session.is_none());
}

#[test]
fn unsent_control_binds_the_current_reported_renderer_after_restoration() {
    let mut s = setup();
    let (target, promote) = phase(&mut s, 2);
    s.apply_only(target, &promote);
    s.traffic.clear();
    s.intent(1, 801, seek());
    let (_, restore) = take(&mut s, |b| matches!(b, CommandBody::Adopt { .. }));
    s.apply_only(link(2), &restore);
    assert!(seek_commands(&s.report(link(2))).is_empty());
    let mut new_owner = s.players[&link(2)].state.clone();
    new_owner.session.as_mut().unwrap().owner_rev =
        serde_json::from_str("999999999").unwrap();
    s.players.get_mut(&link(4)).unwrap().state = new_owner;
    let effects = s.report(link(4));
    let sent = seek_commands(&effects);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, link(4));
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(801))], Status::Done);
    assert!(seek_commands(&s.trace).iter().all(|(l, _)| *l == link(4)));
    assert_eq!(s.players[&link(4)].executions[&sent[0].1.id], 1);
}

#[test]
fn possibly_applied_control_is_never_rebound_to_another_owner() {
    let mut s = setup();
    s.intent(1, 801, seek());
    let (executor, command) =
        take(&mut s, |b| matches!(b, CommandBody::Control { .. }));
    s.apply_only(executor, &command); // its State and Result are both delayed
    let mut new_owner = s.players[&link(2)].state.clone();
    new_owner.last_intents = Limited::default();
    new_owner.session.as_mut().unwrap().owner_rev =
        serde_json::from_str("999999999").unwrap();
    s.players.get_mut(&link(4)).unwrap().state = new_owner;
    s.report(link(4));
    s.advance(1_000_000);
    assert!(
        seek_commands(&s.trace)
            .iter()
            .all(|(l, c)| *l == executor && c.id == command.id)
    );
    s.step(Event::Frame {
        link: executor,
        frame: ClientFrame::Result {
            command: command.id,
            result: CommandResult::Ok,
        },
    });
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(801))], Status::Done);
    assert_eq!(s.players[&executor].executions[&command.id], 1);
    assert!(!s.players[&link(4)].executions.contains_key(&command.id));
}

#[test]
fn a_control_only_renderer_accepts_relative_transport_but_never_moves_its_item()
{
    let mut sim = Sim::new();
    sim.add(1, idle());
    let mut renderer = idle();
    let mut playing = session(700, Rendering::Playing);
    playing.control_only = true;
    renderer.session = Some(playing);
    sim.add(2, renderer);
    sim.add(3, idle());
    sim.traffic.clear();
    for (id, intent) in [
        (800, moving()),
        (
            801,
            Intent::Control {
                session: SessionId(uuid(700)),
                action: Action::Next {
                    from_item: uuid(500),
                },
            },
        ),
    ] {
        sim.intent(1, id, intent);
        assert_eq!(
            sim.outcomes[&(link(1), uuid(id))],
            Status::Failed {
                reason: FailedReason::NotCapable
            }
        );
        assert!(sim.traffic.is_empty());
    }
    let commands = seek_commands(&sim.intent(1, 802, seek()));
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].0, link(2));
    assert!(matches!(
        commands[0].1.body,
        CommandBody::Control {
            action: Action::Seek { us: 42_000_000, .. },
            ..
        }
    ));
}
