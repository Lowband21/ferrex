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

#[test]
fn buffering_without_first_frame_cannot_complete_play_or_release_source() {
    let mut s = setup();
    s.intent(
        1,
        901,
        Intent::Play {
            to: key(3),
            item: item(600),
            from: From::Start,
            mode: Mode::Now,
            replace: false,
        },
    );
    let (_, load) = take(&mut s, |b| matches!(b, CommandBody::Load { .. }));
    let CommandBody::Load {
        session: id,
        owner_rev,
        item: media,
        ..
    } = load.body
    else {
        panic!()
    };
    let mut actual = session(701, Rendering::Buffering);
    actual.id = id;
    actual.owner_rev = owner_rev;
    actual.item = media;
    s.players.get_mut(&link(3)).unwrap().state.session = Some(actual);
    s.report(link(3));
    assert!(s.outcomes.is_empty());
    s.traffic.clear();
    s.now.us = 20_000_001;
    s.step(Event::Tick);
    assert_eq!(
        s.outcomes[&(link(1), uuid(901))],
        Status::Failed {
            reason: FailedReason::Timeout
        }
    );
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
fn closed_destination_with_no_result_still_has_a_bounded_failure() {
    let mut s = setup();
    s.intent(
        1,
        902,
        Intent::Move {
            session: SessionId(uuid(700)),
            to: key(3),
            replace: false,
        },
    );
    let (target, load) =
        take(&mut s, |b| matches!(b, CommandBody::Load { .. }));
    s.begin_load(target, load);
    s.players.get_mut(&target).unwrap().state.session = None;
    s.report(target);
    s.traffic.clear();
    // begin_load reported real Loading, so its existing hard cap is45s.
    // Keep the controller link alive while the destination never answers.
    for _ in 0..9 {
        s.ping_all();
        s.advance(5_000_000);
    }
    s.ping_all();
    s.advance(1);
    assert_eq!(
        s.outcomes[&(link(1), uuid(902))],
        Status::Failed {
            reason: FailedReason::Timeout
        }
    );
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
fn offline_cache_expires_after_thirty_days_without_another_admission() {
    let mut s = setup();
    s.step(Event::Frame {
        link: link(3),
        frame: ClientFrame::Bye,
    });
    s.now.unix_ms += 30 * 24 * 60 * 60 * 1000;
    s.step(Event::Tick);
    assert!(s.rosters[&link(1)].devices.iter().all(|d| d.key != key(3)));
}

fn channel_setup() -> Sim {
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
        title: Text::new("Evening films").unwrap(),
    });
    s.report(link(2));
    s
}
fn cancel_move(s: &mut Sim) {
    s.players
        .get_mut(&link(1))
        .unwrap()
        .state
        .remember(Remembered {
            intent: IntentKey {
                controller: key(1),
                id: uuid(800),
            },
            outcome: IntentOutcome::Failed {
                reason: FailedReason::Superseded,
            },
        });
    s.report(link(1));
}
#[test]
fn channel_cancel_waits_for_inflight_source_exit_before_restoring_it() {
    let mut s = channel_setup();
    s.intent(
        1,
        800,
        Intent::Move {
            session: SessionId(uuid(700)),
            to: key(3),
            replace: false,
        },
    );
    let (source, exit) = take(&mut s, |body| {
        matches!(body, CommandBody::ExitChannel { .. })
    });
    s.traffic.clear();
    cancel_move(&mut s);
    assert!(
        !s.traffic
            .iter()
            .any(|(_, c)| matches!(c.body, CommandBody::LoadChannel { .. }))
    );
    // The original source Exit settles only after cancellation arrived.
    s.execute(source, exit);
    assert!(s.traffic.iter().any(|(l, c)| *l == link(2)
        && matches!(c.body, CommandBody::LoadChannel { .. })));
    assert!(!s.traffic.iter().any(|(l, c)| *l == link(3)
        && matches!(c.body, CommandBody::LoadChannel { .. })));
    s.drain();
    assert_eq!(
        s.players[&link(2)].state.session.as_ref().unwrap().id,
        SessionId(uuid(700))
    );
    assert!(s.players[&link(3)].state.session.is_none());
    assert_eq!(
        s.outcomes[&(link(1), uuid(800))],
        Status::Failed {
            reason: FailedReason::Superseded
        }
    );
}
#[test]
fn failed_channel_native_load_exits_destination_before_source_resume_and_reports_restore_error()
 {
    for fail_restore in [false, true] {
        let mut s = channel_setup();
        s.intent(
            1,
            800,
            Intent::Move {
                session: SessionId(uuid(700)),
                to: key(3),
                replace: false,
            },
        );
        let (l, exit) = take(&mut s, |body| {
            matches!(body, CommandBody::ExitChannel { .. })
        });
        s.traffic.clear();
        s.execute(l, exit);
        let (target, load) = take(&mut s, |body| {
            matches!(body, CommandBody::LoadChannel { .. })
        });
        s.traffic.clear();
        // Resume has committed at the destination, but its native load failed.
        s.apply_only(target, &load);
        s.step(Event::Frame {
            link: target,
            frame: ClientFrame::Result {
                command: load.id,
                result: CommandResult::Err {
                    detail: Text::new("This device cannot play HEVC.").unwrap(),
                },
            },
        });
        let (target, cleanup) = take(&mut s, |body| {
            matches!(body, CommandBody::ExitChannel { .. })
        });
        assert!(
            !s.traffic.iter().any(|(_, c)| matches!(
                c.body,
                CommandBody::LoadChannel { .. }
            )),
            "source Resume cannot race destination Exit HTTP"
        );
        // An unrelated controller retry cannot tear down the retained cleanup.
        s.intent(
            1,
            800,
            Intent::Move {
                session: SessionId(uuid(700)),
                to: key(3),
                replace: false,
            },
        );
        s.execute(target, cleanup);
        let (source, restore) = take(&mut s, |body| {
            matches!(body, CommandBody::LoadChannel { .. })
        });
        assert_eq!(source, link(2));
        if fail_restore {
            s.step(Event::Frame {
                link: source,
                frame: ClientFrame::Result {
                    command: restore.id,
                    result: CommandResult::Err {
                        detail: Text::new("Source disconnected.").unwrap(),
                    },
                },
            });
            assert!(
                matches!(&s.outcomes[&(link(1),uuid(800))],Status::Failed{reason:FailedReason::LoadFailed{detail}} if detail.as_str().contains("HEVC")&&detail.as_str().contains("Source disconnected"))
            );
        } else {
            s.execute(source, restore);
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
            assert_eq!(
                s.outcomes[&(link(1), uuid(800))],
                Status::Failed {
                    reason: FailedReason::LoadFailed {
                        detail: Text::new("This device cannot play HEVC.")
                            .unwrap()
                    }
                }
            );
        }
        assert!(s.players[&link(3)].state.session.is_none());
    }
}

#[test]
fn moving_playback_preserves_auto_and_explicit_subtitle_intent() {
    for subtitle_mode in
        [SubtitleMode::Auto, SubtitleMode::On, SubtitleMode::Off]
    {
        let mut s = setup();
        let intent = TrackIntent {
            subtitle_mode,
            audio_language: Some("ja".into()),
            subtitle_language: None,
        };
        s.players
            .get_mut(&link(2))
            .unwrap()
            .state
            .session
            .as_mut()
            .unwrap()
            .track_intent = Some(intent.clone());
        s.report(link(2));
        prepare(&mut s);
        assert_eq!(
            s.players[&link(3)]
                .state
                .session
                .as_ref()
                .unwrap()
                .track_intent,
            Some(intent)
        );
    }
}
