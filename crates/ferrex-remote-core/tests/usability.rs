mod sim;
use ferrex_remote_core::{hub::*, wire::*};
use sim::*;
fn setup() -> Sim {
    let mut s = Sim::new();
    s.add(1, idle());
    let mut source = idle();
    source.session = Some(session(700, Rendering::Playing));
    s.add(2, source);
    s.add(3, idle());
    s
}
fn take(
    s: &mut Sim,
    predicate: impl Fn(&CommandBody) -> bool,
) -> (LinkId, Command) {
    let n = s
        .traffic
        .iter()
        .position(|(_, c)| predicate(&c.body))
        .expect("expected command");
    s.traffic.remove(n)
}
fn prepare(s: &mut Sim) {
    s.intent(
        1,
        800,
        Intent::Move {
            session: SessionId(uuid(700)),
            to: key(3),
            replace: false,
        },
    );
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
    s.execute(l, c);
    s.traffic.clear();
}
#[test]
fn independent_local_sessions_never_order_each_other() {
    for same in [true, false] {
        let mut s = Sim::new();
        s.add(1, idle());
        s.add(2, idle());
        for n in [1, 2] {
            let mut state = idle();
            let mut current = session(700 + n, Rendering::Playing);
            if !same && n == 2 {
                current.item = item(501)
            }
            state.session = Some(current);
            s.players.get_mut(&link(n)).unwrap().state = state;
            assert!(commands(&s.report(link(n))).is_empty());
        }
        assert!(commands(&s.step(Event::Tick)).is_empty());
    }
}
#[test]
fn fallback_pauses_samples_seeks_resumes_and_promotes() {
    let mut s = setup();
    prepare(&mut s);
    s.now.us = 4_000_001;
    s.step(Event::Tick);
    let (l, c) = take(&mut s, |b| {
        matches!(
            b,
            CommandBody::Control {
                action: Action::Pause,
                ..
            }
        )
    });
    assert_eq!(l, link(2));
    s.traffic.clear();
    s.execute(l, c);
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(800))], Status::Done);
    assert!(s.players[&link(2)].state.session.is_none());
    let target = s.players[&link(3)].state.session.as_ref().unwrap();
    assert_eq!(target.rendering, Rendering::Playing);
    assert_eq!(target.role, Role::Leader);
    assert!(commands(&s.trace).iter().any(|(_, c)| matches!(
        c.body,
        CommandBody::Control {
            action: Action::Seek { .. },
            ..
        }
    )));
}
#[test]
fn fallback_failure_after_pause_resumes_source_and_preserves_reason() {
    let mut s = setup();
    prepare(&mut s);
    s.now.us = 4_000_001;
    s.step(Event::Tick);
    let (l, c) = take(&mut s, |b| {
        matches!(
            b,
            CommandBody::Control {
                action: Action::Pause,
                ..
            }
        )
    });
    s.traffic.clear();
    s.execute(l, c);
    let (l, c) = take(&mut s, |b| {
        matches!(
            b,
            CommandBody::Control {
                action: Action::Pause,
                ..
            }
        )
    });
    assert_eq!(l, link(3));
    s.step(Event::Frame {
        link: l,
        frame: ClientFrame::Result {
            command: c.id,
            result: CommandResult::Err {
                detail: Text::new("No picture: HEVC").unwrap(),
            },
        },
    });
    s.drain();
    assert_eq!(
        s.players[&link(2)]
            .state
            .session
            .as_ref()
            .unwrap()
            .rendering,
        Rendering::Playing
    );
    assert!(s.players[&link(3)].state.session.is_none());
    assert_eq!(
        s.outcomes[&(link(1), uuid(800))],
        Status::Failed {
            reason: FailedReason::LoadFailed {
                detail: Text::new("No picture: HEVC").unwrap()
            }
        }
    );
}
#[test]
fn convergence_budget_includes_roundtrip_and_rebuffer_but_is_capped() {
    let mut s = setup();
    s.step(Event::Frame {
        link: link(3),
        frame: ClientFrame::Ping {
            c0: 0,
            rtt_us: Some(500_000),
        },
    });
    prepare(&mut s);
    s.now.us = 4_000_001;
    assert!(
        !commands(&s.step(Event::Tick))
            .iter()
            .any(|(l, c)| *l == link(2)
                && matches!(
                    c.body,
                    CommandBody::Control {
                        action: Action::Pause,
                        ..
                    }
                ))
    );
    let target = s
        .players
        .get_mut(&link(3))
        .unwrap()
        .state
        .session
        .as_mut()
        .unwrap();
    target.rendering = Rendering::Buffering;
    s.report(link(3));
    s.now.us = 9_000_000;
    s.step(Event::Tick);
    assert!(s.outcomes.is_empty());
    s.now.us = 10_000_001;
    assert!(
        commands(&s.step(Event::Tick))
            .iter()
            .any(|(l, c)| *l == link(2)
                && matches!(
                    c.body,
                    CommandBody::Control {
                        action: Action::Pause,
                        ..
                    }
                ))
    );
}
#[test]
fn metadata_survives_state_and_revocation_removes_offline_device() {
    let mut s = setup();
    s.step(Event::Rename {
        key: key(3),
        name: Text::new("Living room").unwrap(),
    });
    s.report(link(3));
    assert_eq!(
        s.rosters[&link(1)]
            .devices
            .iter()
            .find(|d| d.key == key(3))
            .unwrap()
            .display_name,
        Some(Text::new("Living room").unwrap())
    );
    s.step(Event::Revoke { key: key(3) });
    assert!(s.rosters[&link(1)].devices.iter().all(|d| d.key != key(3)));
}
#[test]
fn channel_move_uses_exit_then_local_channel_load_and_preserves_identity() {
    let mut s = setup();
    s.players
        .get_mut(&link(2))
        .unwrap()
        .state
        .session
        .as_mut()
        .unwrap()
        .channel = Some(ChannelSession {
        channel_id: uuid(900),
        kind: ChannelKind::Personal,
        title: Text::new("Comedies").unwrap(),
    });
    s.report(link(2));
    s.intent(
        1,
        800,
        Intent::Move {
            session: SessionId(uuid(700)),
            to: key(3),
            replace: false,
        },
    );
    let (l, c) = take(&mut s, |b| matches!(b, CommandBody::ExitChannel { .. }));
    assert_eq!(l, link(2));
    assert!(
        !commands(&s.trace)
            .iter()
            .any(|(_, c)| matches!(c.body, CommandBody::Load { .. }))
    );
    s.execute(l, c);
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(800))], Status::Done);
    let dest = s.players[&link(3)].state.session.as_ref().unwrap();
    assert_eq!(dest.id, SessionId(uuid(700)));
    assert_eq!(dest.channel.as_ref().unwrap().channel_id, uuid(900));
}
