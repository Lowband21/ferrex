mod sim;
use ferrex_remote_core::{hub::*, wire::*};
use sim::*;

fn intent_key() -> IntentKey {
    IntentKey {
        controller: key(1),
        id: uuid(800),
    }
}
fn moving() -> Intent {
    Intent::Move {
        session: SessionId(uuid(700)),
        to: key(3),
        replace: false,
    }
}
fn setup(kind: ChannelKind, paused: bool) -> Sim {
    let mut s = Sim::new();
    s.add(1, idle());
    let mut source = idle();
    let mut current = session(
        700,
        if paused {
            Rendering::Paused
        } else {
            Rendering::Playing
        },
    );
    current.channel = Some(ChannelSession {
        channel_id: uuid(900),
        kind,
        title: Text::new("Evening films").unwrap(),
    });
    source.session = Some(current);
    s.add(2, source);
    s.add(3, idle());
    s.intent(1, 800, moving());
    s
}
fn take(s: &mut Sim, executor: LinkId, load: bool) -> Command {
    let index = s
        .traffic
        .iter()
        .position(|(l, c)| {
            *l == executor
                && if load {
                    matches!(c.body, CommandBody::LoadChannel { .. })
                } else {
                    matches!(c.body, CommandBody::ExitChannel { .. })
                }
        })
        .expect("expected channel phase");
    let (_, command) = s.traffic.remove(index);
    assert_eq!(
        command.intent,
        Some(intent_key()),
        "phase must retain exact Move relation"
    );
    command
}
fn reply(
    s: &mut Sim,
    executor: LinkId,
    command: &Command,
    result: CommandResult,
) {
    s.step(Event::Frame {
        link: executor,
        frame: ClientFrame::Result {
            command: command.id,
            result,
        },
    });
}
fn error(detail: &str) -> CommandResult {
    CommandResult::Err {
        detail: Text::new(detail).unwrap(),
    }
}
fn cancel(s: &mut Sim) {
    s.deliver_status(
        link(1),
        uuid(800),
        Status::Failed {
            reason: FailedReason::Superseded,
        },
    );
    s.report(link(1));
}
fn no_resume(s: &Sim) {
    assert!(
        !s.traffic
            .iter()
            .any(|(_, c)| matches!(c.body, CommandBody::LoadChannel { .. })),
        "unsettled Exit must not authorize Resume: {:?}",
        s.traffic
    );
}
fn terminal_statuses(s: &Sim) -> Vec<Status> {
    statuses(&s.trace)
        .into_iter()
        .filter_map(|(l, id, status)| {
            (l == link(1)
                && id == uuid(800)
                && matches!(status, Status::Done | Status::Failed { .. }))
            .then_some(status)
        })
        .collect()
}
fn assert_unable(status: &Status) {
    assert!(
        matches!(status, Status::Failed { reason: FailedReason::LoadFailed { detail } } if detail.as_str().contains("Could not resume on the original device")),
        "{status:?}"
    );
}
fn source_exited(s: &mut Sim) -> (Command, Command) {
    let exit = take(s, link(2), false);
    s.traffic.clear();
    s.execute(link(2), exit.clone());
    let load = take(s, link(3), true);
    s.traffic.clear();
    (exit, load)
}
fn failed_destination(s: &mut Sim) -> (Command, Command, Command) {
    let (exit, load) = source_exited(s);
    // A real adapter can reject native playback after its Resume HTTP committed.
    // This test controls that factual failure and the separate cleanup receipt.
    s.begin_channel_load(link(3), load.clone());
    reply(s, link(3), &load, error("This device cannot play HEVC."));
    let cleanup = take(s, link(3), false);
    no_resume(s);
    (exit, load, cleanup)
}
fn advance_to(s: &mut Sim, until: u64) {
    while s.now.us < until {
        s.ping_all();
        s.advance((until - s.now.us).min(5_000_000));
    }
}

#[test]
fn channel_exit_receipt_is_intermediate_and_destination_native_report_needs_exact_result()
 {
    for kind in [ChannelKind::Finite, ChannelKind::Personal] {
        let mut s = setup(kind, false);
        let (exit, load) = source_exited(&mut s);
        assert!(s.players[&link(2)].state.last_intents.is_empty());
        s.apply_only(link(3), &load);
        s.report(link(3));
        assert!(terminal_statuses(&s).is_empty());
        assert_eq!(
            s.players[&link(3)].state.last_intents[0],
            Remembered {
                intent: intent_key(),
                outcome: IntentOutcome::Done,
            }
        );
        // Neither an earlier phase result nor the right UUID from a wrong link advances it.
        reply(&mut s, link(2), &exit, CommandResult::Ok);
        reply(&mut s, link(2), &load, CommandResult::Ok);
        assert!(terminal_statuses(&s).is_empty());
        reply(&mut s, link(3), &load, CommandResult::Ok);
        assert_eq!(terminal_statuses(&s), [Status::Done]);
        assert_eq!(s.consumption_events, [intent_key()]);
    }
}

#[test]
fn cancel_during_source_exit_retains_exact_phase_and_waits_for_its_release_receipt()
 {
    for kind in [ChannelKind::Finite, ChannelKind::Personal] {
        for paused in [false, true] {
            let mut s = setup(kind, paused);
            let exit = take(&mut s, link(2), false);
            s.traffic.clear();
            cancel(&mut s);
            cancel(&mut s);
            s.intent(1, 800, moving());
            no_resume(&s);
            // An empty source report can precede its HTTP result; it is not settlement.
            s.apply_only(link(2), &exit);
            s.report(link(2));
            reply(&mut s, link(3), &exit, CommandResult::Ok);
            no_resume(&s);
            s.advance(1_000_000);
            assert_eq!(
                take(&mut s, link(2), false),
                exit,
                "resend preserves original ID and payload"
            );
            reply(&mut s, link(2), &exit, CommandResult::Ok);
            let restore = take(&mut s, link(2), true);
            assert_ne!(restore.id, exit.id);
            assert!(
                matches!(restore.body, CommandBody::LoadChannel { start, .. } if start == if paused { Start::Paused } else { Start::Playing })
            );
            no_resume(&s);
            // A restoration report without its own accepted native phase result is not success.
            s.apply_only(link(2), &restore);
            s.report(link(2));
            assert!(terminal_statuses(&s).is_empty());
            assert!(s.players[&link(2)].state.last_intents.is_empty());
            reply(&mut s, link(2), &restore, CommandResult::Ok);
            assert_eq!(
                terminal_statuses(&s),
                [Status::Failed {
                    reason: FailedReason::Superseded
                }]
            );
            assert_eq!(s.consumption_events, [intent_key()]);
            assert!(s.players[&link(3)].state.session.is_none());
        }
    }
}

#[test]
fn source_exit_error_or_unknown_outcome_never_authorizes_source_or_destination_resume()
 {
    for cancelled in [false, true] {
        let mut s = setup(ChannelKind::Personal, false);
        let exit = take(&mut s, link(2), false);
        s.traffic.clear();
        if cancelled {
            cancel(&mut s);
        }
        reply(
            &mut s,
            link(2),
            &exit,
            error("Exit receipt is still unconfirmed."),
        );
        no_resume(&s);
        assert_eq!(terminal_statuses(&s).len(), 1);
        assert_unable(&terminal_statuses(&s)[0]);
        assert!(s.players[&link(2)].state.session.is_some());
        // A later positive receipt cannot revive the retired Move.
        reply(&mut s, link(2), &exit, CommandResult::Ok);
        s.intent(1, 800, moving());
        no_resume(&s);
        assert_eq!(s.consumption_events, [intent_key()]);
    }
}

#[test]
fn destination_cleanup_requires_exact_settlement_then_restoration_requires_native_and_receipt()
 {
    for kind in [ChannelKind::Finite, ChannelKind::Personal] {
        for paused in [false, true] {
            let mut s = setup(kind, paused);
            let (exit, load, cleanup) = failed_destination(&mut s);
            // The empty precommit mode/native snapshot is not an Exit receipt.
            s.report(link(3));
            reply(&mut s, link(3), &load, CommandResult::Ok);
            reply(&mut s, link(2), &cleanup, CommandResult::Ok);
            reply(&mut s, link(2), &exit, CommandResult::Ok);
            no_resume(&s);
            s.advance(1_000_000);
            assert_eq!(take(&mut s, link(3), false), cleanup);
            s.traffic.clear();
            s.execute(link(3), cleanup.clone());
            let restore = take(&mut s, link(2), true);
            assert_ne!(restore.id, load.id);
            assert_ne!(restore.id, cleanup.id);
            reply(&mut s, link(2), &restore, CommandResult::Ok);
            assert!(
                terminal_statuses(&s).is_empty(),
                "Result without native restoration is insufficient"
            );
            s.apply_only(link(2), &restore);
            s.report(link(2));
            assert_eq!(
                terminal_statuses(&s),
                [Status::Failed {
                    reason: FailedReason::LoadFailed {
                        detail: Text::new("This device cannot play HEVC.")
                            .unwrap()
                    }
                }]
            );
            assert_eq!(s.consumption_events, [intent_key()]);
            assert!(s.players[&link(2)].state.last_intents.is_empty());
        }
    }
}

#[test]
fn cleanup_error_reports_unable_to_restore_without_attempting_resume() {
    let mut s = setup(ChannelKind::Personal, false);
    let (_, _, cleanup) = failed_destination(&mut s);
    reply(
        &mut s,
        link(3),
        &cleanup,
        error("Could not confirm the cancelled Resume receipt."),
    );
    no_resume(&s);
    assert_unable(&terminal_statuses(&s)[0]);
    reply(&mut s, link(3), &cleanup, CommandResult::Ok);
    no_resume(&s);
    assert_eq!(s.consumption_events, [intent_key()]);
}

#[test]
fn repeated_cancel_during_cleanup_does_not_forget_or_restart_original_move() {
    let mut s = setup(ChannelKind::Personal, false);
    let (_, load, cleanup) = failed_destination(&mut s);
    for _ in 0..3 {
        cancel(&mut s);
        s.intent(1, 800, moving());
        s.advance(1_000_000);
        assert_eq!(take(&mut s, link(3), false), cleanup);
        assert!(!s.traffic.iter().any(|(_, c)| c.id == load.id));
        no_resume(&s);
    }
    s.execute(link(3), cleanup);
    let restore = take(&mut s, link(2), true);
    s.execute(link(2), restore);
    assert_eq!(terminal_statuses(&s).len(), 1);
    assert_eq!(s.consumption_events, [intent_key()]);
}

#[test]
fn newer_source_local_input_is_preserved_including_return_to_idle_or_same_channel()
 {
    for replacement in 0..3 {
        for back_to_idle in [false, true] {
            let mut s = setup(ChannelKind::Personal, false);
            let (_, _, cleanup) = failed_destination(&mut s);
            let mut local = session(
                if replacement == 0 { 700 } else { 999 },
                Rendering::Playing,
            );
            if replacement < 2 {
                local.channel = s.players[&link(2)]
                    .state
                    .session
                    .as_ref()
                    .and_then(|s| s.channel.clone())
                    .or_else(|| {
                        Some(ChannelSession {
                            channel_id: uuid(900),
                            kind: ChannelKind::Personal,
                            title: Text::new("Evening films").unwrap(),
                        })
                    });
            }
            s.local_start(link(2), local.clone());
            if back_to_idle {
                s.local_stop(link(2));
            }
            s.execute(link(3), cleanup);
            if back_to_idle || replacement == 0 {
                // The hub cannot infer post-Exit input from an idle or same-session
                // report. The native B continuation must reject this exact restore.
                let restore = take(&mut s, link(2), true);
                reply(
                    &mut s,
                    link(2),
                    &restore,
                    error("The source's post-Exit input changed."),
                );
            } else {
                no_resume(&s);
            }
            assert_unable(&terminal_statuses(&s)[0]);
            assert_eq!(
                s.players[&link(2)].state.session,
                if back_to_idle { None } else { Some(local) }
            );
            s.advance(1_000_000);
            no_resume(&s);
            assert_eq!(s.consumption_events, [intent_key()]);
        }
    }
}

#[test]
fn original_deadline_bounds_all_channel_recovery_phases_and_late_results_cannot_restore()
 {
    for phase in 0..4 {
        let mut s = setup(ChannelKind::Personal, false);
        let held = match phase {
            0 => {
                let exit = take(&mut s, link(2), false);
                cancel(&mut s);
                (link(2), exit)
            }
            1 => {
                let (_, load) = source_exited(&mut s);
                s.begin_channel_load(link(3), load.clone());
                (link(3), load)
            }
            2 | 3 => {
                let (_, _, cleanup) = failed_destination(&mut s);
                if phase == 2 {
                    (link(3), cleanup)
                } else {
                    s.execute(link(3), cleanup);
                    let restore = take(&mut s, link(2), true);
                    s.begin_channel_load(link(2), restore.clone());
                    (link(2), restore)
                }
            }
            _ => unreachable!(),
        };
        s.traffic.clear();
        advance_to(&mut s, 19_999_999);
        assert!(terminal_statuses(&s).is_empty());
        s.traffic.clear();
        s.advance(1);
        let terminal = terminal_statuses(&s);
        assert_eq!(terminal.len(), 1, "phase={phase}");
        assert_unable(&terminal[0]);
        no_resume(&s);
        if phase != 0 {
            let executor = if phase == 3 { link(2) } else { link(3) };
            // A cleanup already sent just before expiry retains its same UUID
            // and normal resend throttle; expiry need not duplicate it.
            let cleanup = if phase == 2 {
                held.1.clone()
            } else {
                take(&mut s, executor, false)
            };
            if phase != 2 {
                assert_ne!(cleanup.id, held.1.id);
            }
            s.execute(executor, cleanup);
        } else {
            // A late factual source Exit still cannot start a restoration after
            // the terminal user outcome and original deadline.
            s.execute(link(2), held.1.clone());
            assert!(s.players[&link(2)].state.session.is_none());
        }
        if matches!(held.1.body, CommandBody::LoadChannel { .. }) {
            assert!(
                matches!(
                    s.apply_only(held.0, &held.1),
                    CommandResult::Err { .. }
                ),
                "cancelled native admission must remain retired at phase={phase}"
            );
        }
        reply(&mut s, held.0, &held.1, CommandResult::Ok);
        s.report(held.0);
        s.intent(1, 800, moving());
        s.advance(1_000_000);
        no_resume(&s);
        assert!(s.players[&link(3)].state.session.is_none());
        assert_eq!(s.consumption_events, [intent_key()]);
        assert!(
            terminal_statuses(&s)
                .iter()
                .all(|status| !matches!(status, Status::Done))
        );
    }
}

#[test]
fn recovery_loading_does_not_extend_the_original_channel_loading_bound() {
    let mut s = setup(ChannelKind::Finite, false);
    let (_, load) = source_exited(&mut s);
    s.apply_only(link(3), &load);
    s.players
        .get_mut(&link(3))
        .unwrap()
        .state
        .session
        .as_mut()
        .unwrap()
        .rendering = Rendering::Loading;
    advance_to(&mut s, 16_000_000);
    s.report(link(3)); // The original target's real Loading extends20s to36s.
    reply(
        &mut s,
        link(3),
        &load,
        error("Destination native load failed."),
    );
    let cleanup = take(&mut s, link(3), false);
    s.execute(link(3), cleanup);
    let restore = take(&mut s, link(2), true);
    s.apply_only(link(2), &restore);
    s.players
        .get_mut(&link(2))
        .unwrap()
        .state
        .session
        .as_mut()
        .unwrap()
        .rendering = Rendering::Loading;
    s.report(link(2));
    s.traffic.clear();
    advance_to(&mut s, 35_000_000);
    s.report(link(2)); // Recovery Loading must not create another20/45s lifetime.
    assert!(terminal_statuses(&s).is_empty());
    s.advance(1_000_000);
    assert_eq!(terminal_statuses(&s).len(), 1);
    assert_unable(&terminal_statuses(&s)[0]);
}

#[test]
fn target_reconnect_replays_exact_cleanup_before_restoration() {
    for kind in [ChannelKind::Finite, ChannelKind::Personal] {
        for paused in [false, true] {
            for exit_committed in [false, true] {
                let mut s = setup(kind, paused);
                let (_, load, cleanup) = failed_destination(&mut s);
                if exit_committed {
                    assert_eq!(
                        s.apply_only(link(3), &cleanup),
                        CommandResult::Ok
                    );
                }
                s.step(Event::Lost { link: link(3) });
                assert_eq!(s.hub.counts().2, 1);
                assert!(terminal_statuses(&s).is_empty());
                s.advance(1_000_000);
                no_resume(&s);
                let reconnected = link(33);
                s.reconnect_link(link(3), reconnected);
                assert_eq!(take(&mut s, reconnected, false), cleanup);
                // An old link's receipt has no authority after replacement.
                reply(&mut s, link(3), &cleanup, CommandResult::Ok);
                no_resume(&s);
                assert!(!s.traffic.iter().any(|(_, c)| c.id == load.id));
                s.execute(reconnected, cleanup);
                let restore = take(&mut s, link(2), true);
                s.execute(link(2), restore);
                let current =
                    s.players[&link(2)].state.session.as_ref().unwrap();
                assert_eq!(current.id, SessionId(uuid(700)));
                assert_eq!(
                    current.rendering,
                    if paused {
                        Rendering::Paused
                    } else {
                        Rendering::Playing
                    }
                );
                assert!(s.players[&reconnected].state.session.is_none());
                assert_eq!(
                    terminal_statuses(&s),
                    [Status::Failed {
                        reason: FailedReason::LoadFailed {
                            detail: Text::new("This device cannot play HEVC.")
                                .unwrap()
                        }
                    }]
                );
                assert_eq!(s.consumption_events, [intent_key()]);
            }
        }
    }
}

#[test]
fn target_loss_after_cleanup_does_not_cancel_source_restoration() {
    for kind in [ChannelKind::Finite, ChannelKind::Personal] {
        for paused in [false, true] {
            let mut s = setup(kind, paused);
            let (_, _, cleanup) = failed_destination(&mut s);
            s.execute(link(3), cleanup);
            let restore = take(&mut s, link(2), true);
            s.traffic.clear();
            s.begin_channel_load(link(2), restore.clone());
            s.step(Event::Lost { link: link(3) });
            assert_eq!(s.hub.counts().2, 1);
            assert!(terminal_statuses(&s).is_empty());
            s.advance(1_000_000);
            assert_eq!(take(&mut s, link(2), true), restore);
            // The former destination need not reconnect to finish the source's phase.
            s.execute(link(2), restore);
            assert_eq!(s.hub.counts().2, 0);
            assert_eq!(
                s.players[&link(2)]
                    .state
                    .session
                    .as_ref()
                    .unwrap()
                    .rendering,
                if paused {
                    Rendering::Paused
                } else {
                    Rendering::Playing
                }
            );
            assert_eq!(
                terminal_statuses(&s),
                [Status::Failed {
                    reason: FailedReason::LoadFailed {
                        detail: Text::new("This device cannot play HEVC.")
                            .unwrap()
                    }
                }]
            );
            assert_eq!(s.consumption_events, [intent_key()]);
        }
    }
}

#[test]
fn disconnected_channel_recovery_still_expires_at_the_original_deadline() {
    for restoring in [false, true] {
        let mut s = setup(ChannelKind::Personal, false);
        let (_, _, cleanup) = failed_destination(&mut s);
        let restore = if restoring {
            s.execute(link(3), cleanup.clone());
            let restore = take(&mut s, link(2), true);
            s.begin_channel_load(link(2), restore.clone());
            Some(restore)
        } else {
            assert_eq!(s.apply_only(link(3), &cleanup), CommandResult::Ok);
            None
        };
        s.traffic.clear();
        s.step(Event::Lost { link: link(3) });
        advance_to(&mut s, 19_999_999);
        assert_eq!(s.hub.counts().2, 1);
        assert!(terminal_statuses(&s).is_empty());
        s.traffic.clear();
        s.advance(1);
        assert_eq!(s.hub.counts().2, 0);
        assert_eq!(terminal_statuses(&s).len(), 1);
        assert_unable(&terminal_statuses(&s)[0]);
        no_resume(&s);
        if let Some(restore) = restore {
            let cancel_restore = take(&mut s, link(2), false);
            s.execute(link(2), cancel_restore);
            assert!(matches!(
                s.apply_only(link(2), &restore),
                CommandResult::Err { .. }
            ));
            reply(&mut s, link(2), &restore, CommandResult::Ok);
        }
        // The cached target Exit may still settle factual cleanup after expiry,
        // but reconnecting the same DeviceKey cannot revive source playback.
        s.reconnect_link(link(3), link(33));
        s.execute(link(33), cleanup);
        s.drain();
        assert!(s.players[&link(2)].state.session.is_none());
        assert!(s.players[&link(33)].state.session.is_none());
        assert_eq!(terminal_statuses(&s).len(), 1);
        assert_eq!(s.consumption_events, [intent_key()]);
    }
}

#[test]
fn definite_recovery_termination_retires_pending_source_acquisition() {
    for revoked in [false, true] {
        let mut s = setup(ChannelKind::Personal, false);
        let (_, _, cleanup) = failed_destination(&mut s);
        s.execute(link(3), cleanup);
        let restore = take(&mut s, link(2), true);
        s.traffic.clear();
        s.begin_channel_load(link(2), restore.clone());
        if revoked {
            s.step(Event::Revoke { key: key(3) });
        } else {
            reply(
                &mut s,
                link(2),
                &restore,
                error("Source restoration could not be confirmed."),
            );
        }
        assert_eq!(s.hub.counts().2, 0);
        assert_eq!(terminal_statuses(&s).len(), 1);
        assert_unable(&terminal_statuses(&s)[0]);
        let cancellation = take(&mut s, link(2), false);
        s.execute(link(2), cancellation);
        assert!(matches!(
            s.apply_only(link(2), &restore),
            CommandResult::Err { .. }
        ));
        reply(&mut s, link(2), &restore, CommandResult::Ok);
        s.advance(1_000_000);
        no_resume(&s);
        assert!(s.players[&link(2)].state.session.is_none());
        assert_eq!(terminal_statuses(&s).len(), 1);
        assert_eq!(s.consumption_events, [intent_key()]);
    }
}
