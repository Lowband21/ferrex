mod sim;
use ferrex_remote_core::{hub::*, party::*, wire::*};
use sim::*;
use uuid::Uuid;

fn now(us: u64) -> Now {
    Now {
        us,
        unix_ms: us / 1000,
    }
}
fn device(n: u128) -> DeviceKey {
    DeviceKey {
        account_id: uuid(if n < 3 { 100 } else { 101 + n }),
        client_device_id: uuid(n),
    }
}
fn connect(hub: &mut HubCore, device_id: u128, connection: u128, us: u64) {
    let mut state = idle();
    state.name = Text::new("Private bedroom").unwrap();
    state.session = Some(session(700 + device_id, Rendering::Paused));
    let effects = hub.step(
        Event::Connect {
            link: link(connection),
            key: device(device_id),
            hello: hello(state),
        },
        now(us),
    );
    assert!(effects.iter().all(|e| !matches!(
        e,
        Effect::Send {
            frame: ServerFrame::Party(_),
            ..
        }
    )));
    for e in effects {
        if let Effect::Roster { link: to, roster } = e {
            let expected = if to == link(connection) {
                device(device_id)
            } else {
                device(to.0.as_u128() - 1000)
            };
            assert!(
                roster
                    .devices
                    .iter()
                    .all(|d| d.key.account_id == expected.account_id)
            );
        }
    }
}

fn send(
    hub: &mut HubCore,
    n: u128,
    id: u128,
    request: PartyRequest,
    us: u64,
) -> Vec<Effect> {
    hub.step(
        Event::Frame {
            link: link(n),
            frame: ClientFrame::Intent {
                id: uuid(id),
                intent: Intent::Party { request },
            },
        },
        now(us),
    )
}

fn snapshot(effects: &[Effect], n: u128) -> PartySnapshot {
    effects
        .iter()
        .rev()
        .find_map(|e| match e {
            Effect::Send {
                link: dest,
                frame: ServerFrame::Party(PartyEvent::Changed { snapshot }),
            } if *dest == link(n) => Some(snapshot.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing screen {n} in {effects:?}"))
}

fn pending(effects: &[Effect]) -> PartyCheck {
    effects
        .iter()
        .find_map(|e| match e {
            Effect::CheckParty { check, .. } => Some(*check),
            _ => None,
        })
        .unwrap()
}
fn grant(n: u128) -> Option<Box<PartyGrant>> {
    Some(Box::new(PartyGrant {
        can_host: true,
        can_join: true,
        member: uuid(300 + n),
        name: Text::new("Viewer").unwrap(),
        room: uuid(10),
        code: Text::new("ABCD23").unwrap(),
        media: PartyMedia {
            item: uuid(500),
            file: uuid(501),
            episode: true,
            title: Text::new("The Relay").unwrap(),
            duration_us: Some(500_000_000),
        },
    }))
}
fn admit(
    hub: &mut HubCore,
    n: u128,
    us: u64,
    request: PartyRequest,
) -> Vec<Effect> {
    let check = pending(&send(hub, n, 30 + n, request, us));
    hub.step(
        Event::PartyAccess {
            link: link(n),
            check,
            grant: grant(n),
        },
        now(us),
    )
}
fn join() -> PartyRequest {
    PartyRequest::Join {
        code: Text::new("abc-d23").unwrap(),
    }
}
fn party() -> HubCore {
    let mut hub = HubCore::new(uuid(999));
    for n in 1..=4 {
        connect(&mut hub, n, n, 0);
    }
    admit(
        &mut hub,
        1,
        1,
        PartyRequest::Create {
            target: PartyTarget {
                item: uuid(500),
                file: uuid(501),
                episode: true,
            },
            position_us: 42_000_000,
            shared: true,
        },
    );
    hub
}
fn refused(effects: &[Effect], reason: PartyProblem) {
    assert!(
        matches!(effects, [Effect::Send { frame: ServerFrame::Party(PartyEvent::Refused { problem, .. }), .. }] if *problem == reason),
        "{effects:?}"
    );
}
fn control(revision: u64, action: Action) -> PartyRequest {
    PartyRequest::Control {
        room: uuid(10),
        revision,
        action,
    }
}

#[test]
fn same_account_screens_and_other_accounts_share_only_the_room() {
    let mut hub = party();
    let own = send(&mut hub, 2, 1, PartyRequest::Discover, 2);
    assert!(
        matches!(&own[..], [Effect::Send { frame: ServerFrame::Party(PartyEvent::Rooms{rooms,..}), .. }] if rooms.len() == 1)
    );
    let other = send(&mut hub, 3, 2, PartyRequest::Discover, 3);
    assert!(
        matches!(&other[..], [Effect::Send { frame: ServerFrame::Party(PartyEvent::Rooms{rooms,..}), .. }] if rooms.is_empty())
    );
    refused(
        &send(&mut hub, 3, 3, PartyRequest::JoinOwn { room: uuid(10) }, 4),
        PartyProblem::Unavailable,
    );
    admit(&mut hub, 2, 5, PartyRequest::JoinOwn { room: uuid(10) });
    let joined = admit(&mut hub, 3, 6, join());
    let host = snapshot(&joined, 1);
    assert!(host.host());
    assert_eq!(host.members.len(), 3);
    assert_eq!(host.members.iter().filter(|m| m.yours).count(), 1);
    assert!(!snapshot(&joined, 2).host());
    let guest = snapshot(&joined, 3);
    assert!(!guest.host());
    assert_ne!(
        host.members.iter().find(|m| m.yours).unwrap().id,
        guest.members.iter().find(|m| m.yours).unwrap().id
    );
    let bytes = serde_json::to_string(&guest).unwrap();
    assert!(
        !bytes.contains("Private bedroom")
            && !bytes.contains("ABCD23")
            && !bytes.contains("account_id")
    );
    assert!(
        !joined.iter().any(
            |e| matches!(e, Effect::Send { link: to, .. } if *to == link(4))
        )
    );
    let lost = hub.step(Event::Lost { link: link(1) }, now(7));
    assert_eq!(
        snapshot(&lost, 2).members[0].health,
        PartyHealth::Reconnecting
    );
    connect(&mut hub, 1, 11, 8);
    let resumed =
        admit(&mut hub, 11, 9, PartyRequest::Resume { room: uuid(10) });
    assert!(snapshot(&resumed, 11).host());
    assert_eq!(snapshot(&resumed, 2).members.len(), 3);
    assert!(
        send(&mut hub, 1, 44, PartyRequest::End { room: uuid(10) }, 10)
            .is_empty()
    );
    let leave =
        send(&mut hub, 11, 45, PartyRequest::Leave { room: uuid(10) }, 11);
    assert!(snapshot(&leave, 2).host());
    assert_eq!(snapshot(&leave, 3).members.len(), 2);
    let ended = send(&mut hub, 2, 46, PartyRequest::End { room: uuid(10) }, 12);
    assert_eq!(
        ended
            .iter()
            .filter(|e| matches!(
                e,
                Effect::Send {
                    frame: ServerFrame::Party(PartyEvent::Left { .. }),
                    ..
                }
            ))
            .count(),
        2
    );
    refused(
        &send(&mut hub, 3, 47, join(), 13),
        PartyProblem::Unavailable,
    );
}

#[test]
fn a_reclaimed_screen_survives_an_old_cancel_and_owns_the_new_admission() {
    let mut hub = party();
    let joined = admit(&mut hub, 3, 2, join());
    let seat = snapshot(&joined, 3).members[1].id;
    hub.step(Event::Lost { link: link(3) }, now(3));
    connect(&mut hub, 3, 13, 4);
    let resumed =
        admit(&mut hub, 13, 5, PartyRequest::JoinOwn { room: uuid(10) });
    assert_eq!(snapshot(&resumed, 13).members[1].id, seat);
    let cancel = |n: u128| PartyRequest::Cancel {
        admission: uuid(30 + n),
    };
    assert!(send(&mut hub, 13, 74, cancel(3), 6).is_empty());
    let play = send(&mut hub, 13, 75, control(1, Action::Play), 7);
    assert_eq!(snapshot(&play, 1).members.len(), 2);
    let left = send(&mut hub, 13, 76, cancel(13), 8);
    assert_eq!(snapshot(&left, 1).members.len(), 1);
    refused(
        &send(&mut hub, 13, 33, join(), 9),
        PartyProblem::Unavailable,
    );
}

#[test]
fn same_account_admission_expires_when_the_last_inviting_screen_leaves_during_authorization()
 {
    let mut hub = party();
    admit(&mut hub, 3, 2, join());
    let own = PartyRequest::JoinOwn { room: uuid(10) };
    let check = pending(&send(&mut hub, 2, 86, own, 3));
    let left = send(&mut hub, 1, 87, PartyRequest::Leave { room: uuid(10) }, 4);
    assert!(snapshot(&left, 3).host());
    let delayed = hub.step(
        Event::PartyAccess {
            link: link(2),
            check,
            grant: grant(2),
        },
        now(5),
    );
    refused(&delayed, PartyProblem::Unavailable);
}

#[test]
fn stale_wrong_file_and_revoked_admissions_never_publish_a_room() {
    let mut hub = party();
    let check = pending(&send(&mut hub, 3, 1, join(), 2));
    connect(&mut hub, 3, 13, 3);
    assert!(
        hub.step(
            Event::PartyAccess {
                link: link(3),
                check,
                grant: grant(3)
            },
            now(4)
        )
        .is_empty()
    );
    let check = pending(&send(&mut hub, 13, 2, join(), 5));
    let mut wrong = grant(3).unwrap();
    wrong.media.file = uuid(9500);
    refused(
        &hub.step(
            Event::PartyAccess {
                link: link(13),
                check,
                grant: Some(wrong),
            },
            now(6),
        ),
        PartyProblem::Unavailable,
    );
    let check = pending(&send(&mut hub, 13, 3, join(), 7));
    refused(
        &hub.step(
            Event::PartyAccess {
                link: link(13),
                check,
                grant: None,
            },
            now(8),
        ),
        PartyProblem::Unavailable,
    );
    admit(&mut hub, 13, 9, join());
    let revoked = hub.step(Event::Revoke { key: device(3) }, now(10));
    assert_eq!(snapshot(&revoked, 1).members.len(), 1);
    assert!(send(&mut hub, 13, 4, control(1, Action::Play), 11).is_empty());
    for id in 1..=12 {
        refused(
            &send(
                &mut hub,
                4,
                id,
                PartyRequest::Join {
                    code: Text::new("999999").unwrap(),
                },
                11,
            ),
            PartyProblem::Unavailable,
        );
    }
    connect(&mut hub, 4, 14, 12);
    refused(
        &send(&mut hub, 14, 50, join(), 13),
        PartyProblem::TooManyAttempts,
    );
}

#[test]
fn join_only_screens_cannot_receive_host_authority_or_inherit_invites() {
    let mut hub = party();
    let check = pending(&send(&mut hub, 3, 1, join(), 2));
    let mut viewer = grant(3).unwrap();
    viewer.can_host = false;
    let joined = hub.step(
        Event::PartyAccess {
            link: link(3),
            check,
            grant: Some(viewer),
        },
        now(3),
    );
    let host = snapshot(&joined, 1);
    let member = host.members.iter().find(|m| !m.yours).unwrap();
    assert!(!member.can_host);
    refused(
        &send(
            &mut hub,
            1,
            3,
            PartyRequest::Transfer {
                room: host.room,
                revision: host.revision,
                member: member.id,
            },
            4,
        ),
        PartyProblem::Changed,
    );
    admit(&mut hub, 2, 5, PartyRequest::JoinOwn { room: host.room });
    let next = send(&mut hub, 1, 6, PartyRequest::Leave { room: host.room }, 6);
    assert!(snapshot(&next, 2).host());
    assert!(!snapshot(&next, 3).host());
    let ended =
        send(&mut hub, 2, 7, PartyRequest::Leave { room: host.room }, 7);
    assert!(ended.iter().any(|effect| matches!(
        effect, Effect::Send { link: to, frame: ServerFrame::Party(PartyEvent::Left {reason: Some(PartyProblem::Ended), .. }) } if *to == link(3)
    )));
}

#[test]
fn control_races_stalls_and_host_override_share_one_clock() {
    let mut hub = party();
    admit(&mut hub, 3, 2, join());
    let playing = send(&mut hub, 3, 4, control(1, Action::Play), 100);
    assert_eq!(
        snapshot(&playing, 1).timeline.position_at(1_000_100),
        43_000_000
    );
    refused(
        &send(
            &mut hub,
            1,
            5,
            control(
                1,
                Action::Seek {
                    item: uuid(500),
                    us: 1,
                },
            ),
            200,
        ),
        PartyProblem::Changed,
    );
    let report = |revision, health| PartyRequest::Report {
        room: uuid(10),
        revision,
        health,
    };
    send(&mut hub, 3, 6, report(2, PartyHealth::Buffering), 300);
    assert!(
        hub.step(Event::Tick, now(2_050_000)).is_empty(),
        "late join doesn't stall the group"
    );
    send(&mut hub, 3, 7, report(2, PartyHealth::Ready), 2_100_000);
    send(&mut hub, 3, 8, report(2, PartyHealth::Buffering), 2_200_000);
    assert!(hub.step(Event::Tick, now(4_199_999)).is_empty());
    let paused = snapshot(&hub.step(Event::Tick, now(4_200_000)), 1);
    assert!(paused.waiting);
    assert_eq!(paused.timeline.position_at(8_000_000), 46_199_900);
    refused(
        &send(&mut hub, 3, 9, control(3, Action::Play), 4_300_000),
        PartyProblem::HostOnly,
    );
    let resumed =
        send(&mut hub, 3, 10, report(3, PartyHealth::Ready), 5_000_000);
    assert_eq!(
        snapshot(&resumed, 3).timeline.position_at(6_000_000),
        47_199_900
    );
    send(
        &mut hub,
        3,
        11,
        report(4, PartyHealth::Buffering),
        6_000_000,
    );
    hub.step(Event::Tick, now(8_000_000));
    send(&mut hub, 1, 12, control(5, Action::Pause), 8_200_000);
    let ready = send(&mut hub, 3, 13, report(6, PartyHealth::Ready), 8_300_000);
    assert_eq!(
        snapshot(&ready, 1).timeline.rate_ppm,
        0,
        "manual pause cancels auto-resume"
    );
    send(
        &mut hub,
        1,
        14,
        PartyRequest::Share {
            room: uuid(10),
            revision: 6,
            shared: false,
        },
        9_000_000,
    );
    refused(
        &send(&mut hub, 3, 15, control(7, Action::Play), 9_100_000),
        PartyProblem::HostOnly,
    );
    let seek = send(
        &mut hub,
        1,
        16,
        control(
            7,
            Action::Seek {
                item: uuid(500),
                us: 999_000_000,
            },
        ),
        9_200_000,
    );
    assert_eq!(snapshot(&seek, 3).timeline.position_us, 500_000_000);
}

#[test]
fn interrupted_join_reuses_the_original_request_and_late_admission_cannot_launch()
 {
    use ferrex_remote_core::party_client::*;
    let mut client = PartyClient::new(uuid(400));
    let welcome = PartyInput::Welcome {
        boot: uuid(999),
        version: Some(PARTY_VERSION),
    };
    client.step(welcome.clone(), 0);
    let sent = client.step(PartyInput::Request { request: join() }, 1);
    let mut hub = party();
    let ClientFrame::Intent { id, .. } = sent.outgoing[0] else {
        panic!()
    };
    let check = pending(&hub.step(
        Event::Frame {
            link: link(3),
            frame: sent.outgoing[0].clone(),
        },
        now(2),
    ));
    let events = hub.step(
        Event::PartyAccess {
            link: link(3),
            check,
            grant: grant(3),
        },
        now(3),
    );
    client.step(PartyInput::Disconnected, 4);
    let retry = client.step(welcome.clone(), 5);
    assert_eq!(retry.outgoing, sent.outgoing);
    let joined = PartyInput::Received {
        event: PartyEvent::Joined {
            request: id,
            snapshot: snapshot(&events, 3),
        },
    };
    let mut cancelled = PartyClient::new(uuid(400));
    cancelled.step(welcome.clone(), 0);
    cancelled.step(PartyInput::Request { request: join() }, 1);
    let withdrawn = cancelled.step(PartyInput::Withdraw, 2);
    // The writer accepted Cancel, but its socket vanished before sending.
    // An unknown admission can already hold a seat on the hub.
    assert_eq!(withdrawn.outgoing.len(), 1);
    cancelled.step(PartyInput::Disconnected, 3);
    let cleanup = cancelled.step(welcome.clone(), 4);
    let crossed = hub.step(
        Event::Frame {
            link: link(3),
            frame: cleanup.outgoing[0].clone(),
        },
        now(4),
    );
    assert_eq!(snapshot(&crossed, 1).members.len(), 1);
    let late = cancelled.step(joined.clone(), 5);
    assert!(late.effect.is_none());
    assert!(matches!(
        late.outgoing[0],
        ClientFrame::Intent {
            intent: Intent::Party {
                request: PartyRequest::Leave { .. }
            },
            ..
        }
    ));
    assert!(matches!(
        client.step(joined.clone(), 6).effect,
        Some(PartyEffect::Load { .. })
    ));
    assert_eq!(client.step(joined, 7).effect, None);
    assert_eq!(
        client.step(PartyInput::Disconnected, 8).effect,
        Some(PartyEffect::Pause)
    );
    let active = client.step(welcome, 9);
    assert!(matches!(
        active.outgoing[0],
        ClientFrame::Intent {
            intent: Intent::Party {
                request: PartyRequest::Resume { .. }
            },
            ..
        }
    ));
    let restarted = client.step(
        PartyInput::Welcome {
            boot: uuid(1000),
            version: Some(PARTY_VERSION),
        },
        10,
    );
    assert!(restarted.view.current.is_none());
    assert_eq!(restarted.view.problem, Some(PartyProblem::Ended));
    assert!(restarted.outgoing.is_empty());
}

#[test]
fn private_remote_follows_the_selected_screen_without_stealing_a_room_member() {
    let mut hub = party();
    admit(&mut hub, 3, 2, join());
    let remote = |hub: &mut HubCore, sender, id, intent, time| {
        hub.step(
            Event::Frame {
                link: link(sender),
                frame: ClientFrame::Intent {
                    id: uuid(id),
                    intent,
                },
            },
            now(time),
        )
    };
    let host = SessionId(uuid(701));
    let play = Intent::Control {
        session: host,
        action: Action::Play,
    };
    let first = remote(&mut hub, 2, 100, play.clone(), 100);
    assert_eq!(statuses(&first), [(link(2), uuid(100), Status::Done)]);
    assert!(commands(&first).is_empty());
    assert_eq!(snapshot(&first, 3).timeline.rate_ppm, 1_000_000);
    let again = remote(&mut hub, 2, 100, play.clone(), 120);
    assert_eq!(statuses(&again), statuses(&first));
    assert!(!again.iter().any(|e| matches!(
        e,
        Effect::Send {
            frame: ServerFrame::Party(_),
            ..
        }
    )));
    let denied = remote(&mut hub, 3, 101, play, 130);
    assert!(matches!(
        statuses(&denied).as_slice(),
        [(
            _,
            _,
            Status::Failed {
                reason: FailedReason::SessionGone
            }
        )]
    ));
    for (id, session, to) in [
        (102, host, device(2)),
        (103, SessionId(uuid(702)), device(1)),
    ] {
        let blocked = remote(
            &mut hub,
            2,
            id,
            Intent::Move {
                session,
                to,
                replace: true,
            },
            id as u64 + 40,
        );
        assert!(matches!(
            statuses(&blocked).as_slice(),
            [(_, _, Status::Failed { .. })]
        ));
        assert!(commands(&blocked).is_empty());
    }
    let local = remote(
        &mut hub,
        2,
        104,
        Intent::Volume {
            to: device(1),
            ppm: 550_000,
        },
        145,
    );
    let sent = commands(&local);
    assert!(
        matches!(sent.as_slice(), [(to, Command { body: CommandBody::Volume { ppm: 550_000 }, .. })] if *to == link(1))
    );
    assert!(!local.iter().any(|e| matches!(
        e,
        Effect::Send {
            frame: ServerFrame::Party(_),
            ..
        }
    )));
}

#[test]
fn renewal_drops_a_screen_whose_stream_is_no_longer_authorized() {
    let mut hub = party();
    admit(&mut hub, 3, 2, join());
    for step in 1..=5 {
        let c0 = step * 10_000_000;
        for n in 1..=4 {
            hub.step(
                Event::Frame {
                    link: link(n),
                    frame: ClientFrame::Ping { c0, rtt_us: None },
                },
                now(c0),
            );
        }
    }
    let renew = hub.step(Event::Tick, now(60_000_100));
    let check = renew
        .iter()
        .find_map(|e| match e {
            Effect::CheckParty { link: to, check } if *to == link(3) => {
                Some(*check)
            }
            _ => None,
        })
        .expect("guest access renewal");
    let expired = hub.step(
        Event::PartyAccess {
            link: link(3),
            check,
            grant: None,
        },
        now(60_000_200),
    );
    assert_eq!(snapshot(&expired, 1).members.len(), 1);
    assert!(expired.iter().any(|e| matches!(e, Effect::Send {
        link: to, frame: ServerFrame::Party(PartyEvent::Left {reason: Some(PartyProblem::Unavailable), .. })
    } if *to == link(3))));
    refused(
        &send(&mut hub, 3, 40, control(1, Action::Play), 60_000_250),
        PartyProblem::Unavailable,
    );
}

#[test]
fn competing_for_the_last_seat_and_reclaiming_it_after_a_delayed_ping_timeout()
{
    let mut hub = party();
    for n in 5..=11 {
        connect(&mut hub, n, n, 2);
    }
    for n in 2..=9 {
        admit(&mut hub, n, 3, join());
    }
    // Two reads are authorized while one seat remains. Finish out of order.
    let a = pending(&send(&mut hub, 10, 110, join(), 4));
    let b = pending(&send(&mut hub, 11, 111, join(), 5));
    let resolve = |n, check| Event::PartyAccess {
        link: link(n),
        check,
        grant: grant(n),
    };
    let admitted = hub.step(resolve(11, b), now(6));
    assert_eq!(snapshot(&admitted, 1).members.len(), 10);
    refused(&hub.step(resolve(10, a), now(7)), PartyProblem::Full);

    // The host misses its last foreground ping. All other screens have
    // background presence, so they can still be here when its grace elapses.
    for n in 2..=11 {
        let mut state = idle();
        state.background = true;
        hub.step(
            Event::Frame {
                link: link(n),
                frame: ClientFrame::State(state),
            },
            now(1_000_000),
        );
        hub.step(
            Event::Frame {
                link: link(n),
                frame: ClientFrame::Ping {
                    c0: 0,
                    rtt_us: None,
                },
            },
            now(2_000_000),
        );
    }
    let delayed = hub.step(Event::Tick, now(44_900_000));
    assert_eq!(
        snapshot(&delayed, 2).members[0].health,
        PartyHealth::Reconnecting
    );
    let last = pending(&send(&mut hub, 10, 112, join(), 44_910_000));
    refused(
        &hub.step(resolve(10, last), now(44_920_000)),
        PartyProblem::Full,
    );
    let expired = hub.step(Event::Tick, now(45_000_000));
    let successor = snapshot(&expired, 2);
    assert!(successor.host());
    assert_eq!(successor.members.len(), 9);
    let seats = admit(&mut hub, 10, 45_100_000, join());
    assert_eq!(snapshot(&seats, 10).members.len(), 10);
}
