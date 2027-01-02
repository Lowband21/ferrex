mod sim;
use ferrex_remote_core::{hub::*, party::*, wire::*};
use sim::*;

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
            Effect::CheckParty { check, .. } => Some(check.clone()),
            _ => None,
        })
        .unwrap()
}
fn grant(n: u128) -> Option<Box<PartyGrant>> {
    Some(Box::new(PartyGrant {
        live: None,
        can_host: true,
        can_join: true,
        member: uuid(300 + n),
        name: Text::new("Viewer").unwrap(),
        room: uuid(10),
        code: Text::new("ABCD23").unwrap(),
        page: None,
        visible: vec![],
        channel: None,
        position_us: 0,
        media: Some(PartyMedia {
            item: uuid(500),
            file: uuid(501),
            episode: true,
            title: Text::new("The Relay").unwrap(),
            duration_us: Some(500_000_000),
        }),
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
#[test]
fn the_party_labels_a_native_tv_without_sharing_its_device_name() {
    let mut hub = party();
    let mut tv = hello(idle());
    tv.platform = Text::new("tv").unwrap();
    tv.state.name = Text::new("LG TV").unwrap();
    hub.step(
        Event::Connect {
            link: link(5),
            key: device(5),
            hello: tv,
        },
        now(2),
    );
    let joined = admit(&mut hub, 5, 3, join());
    let host = snapshot(&joined, 1);
    let tv = host.members.iter().find(|m| m.id == uuid(305)).unwrap();
    assert_eq!(tv.platform.as_str(), "TV");
    assert_eq!(tv.name.as_str(), "Viewer");
}

/// Screens that can be heard together are told so, as they keep better time
/// then. Everybody else is left as they are.
#[test]
fn only_screens_close_to_each_other_are_told_so() {
    let located = |hub: &mut HubCore, n: u128, address: &str| {
        let address = address.parse().unwrap();
        let link = link(n);
        assert!(
            hub.step(Event::Located { link, address }, now(2))
                .is_empty()
        );
    };
    // The host is at home, and the guest has an account of their own.
    for (guest_at, close) in [
        (None, false),
        (Some("203.0.113.9"), false),
        (Some("192.168.1.77"), true),
    ] {
        let mut hub = HubCore::new(uuid(1));
        connect(&mut hub, 1, 1, 0);
        connect(&mut hub, 2, 2, 0);
        connect(&mut hub, 3, 3, 0);
        located(&mut hub, 1, "192.168.1.20");
        if let Some(address) = guest_at {
            located(&mut hub, 3, address);
        }
        let create = PartyRequest::Create {
            target: PartyTarget {
                item: uuid(500),
                file: uuid(501),
                episode: true,
            },
            position_us: 0,
            shared: true,
        };
        admit(&mut hub, 1, 3, create);
        let alone = admit(&mut hub, 3, 4, join());
        assert_eq!(snapshot(&alone, 1).near, close, "{guest_at:?}");
        assert_eq!(snapshot(&alone, 3).near, close, "{guest_at:?}");

        // The second screen of the host needs no address for it.
        let own = admit(&mut hub, 2, 5, join());
        assert!(snapshot(&own, 1).near && snapshot(&own, 2).near);
        assert_eq!(snapshot(&own, 3).near, close, "{guest_at:?}");
        let gone =
            send(&mut hub, 2, 60, PartyRequest::Leave { room: uuid(10) }, 6);
        assert_eq!(snapshot(&gone, 1).near, close, "{guest_at:?}");
    }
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
    wrong.media.as_mut().unwrap().file = uuid(9500);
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
fn buffering_cannot_move_the_shared_clock_or_override_an_explicit_pause() {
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
    let stalled =
        send(&mut hub, 3, 8, report(2, PartyHealth::Buffering), 2_200_000);
    let seen = snapshot(&stalled, 1);
    assert!(!seen.waiting);
    assert_eq!(seen.members[1].health, PartyHealth::Buffering);
    assert!(hub.step(Event::Tick, now(5_000_000)).is_empty());
    let recovered = send(
        &mut hub,
        3,
        9,
        report(2, PartyHealth::BestEffort),
        5_100_000,
    );
    let live = snapshot(&recovered, 1);
    assert_eq!(live.timeline, snapshot(&playing, 1).timeline);
    assert_eq!(live.revision, 2);
    assert_eq!(live.timeline.position_at(6_000_000), 47_999_900);
    send(
        &mut hub,
        3,
        11,
        report(2, PartyHealth::Buffering),
        6_000_000,
    );
    assert!(hub.step(Event::Tick, now(8_000_000)).is_empty());
    let pause = send(&mut hub, 1, 12, control(2, Action::Pause), 8_200_000);
    let ready = send(&mut hub, 3, 13, report(3, PartyHealth::Ready), 8_300_000);
    assert_eq!(snapshot(&ready, 1).timeline, snapshot(&pause, 1).timeline);
    assert_eq!(snapshot(&ready, 1).timeline.rate_ppm, 0);
    send(
        &mut hub,
        1,
        14,
        PartyRequest::Share {
            room: uuid(10),
            revision: 3,
            shared: false,
        },
        9_000_000,
    );
    refused(
        &send(&mut hub, 3, 15, control(4, Action::Play), 9_100_000),
        PartyProblem::HostOnly,
    );
    let seek = send(
        &mut hub,
        1,
        16,
        control(
            4,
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
    send(&mut hub, 1, 30, control(1, Action::Play), 2);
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
    let disconnected = client.step(PartyInput::Disconnected, 8);
    assert!(disconnected.view.reconnecting);
    assert_eq!(
        disconnected.effect, None,
        "keep the authorized output running"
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
    // This server keeps no party. Nobody asked for an end, so the film goes
    // on, and no panel opens.
    assert!(restarted.view.current.is_none());
    assert_eq!(restarted.effect, None);
    assert_eq!(restarted.restart, Some(PartyRestart::Lost));
    assert_eq!(restarted.view.problem, None);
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
                Some(check.clone())
            }
            _ => None,
        })
        .expect("guest access renewal");
    // An entry authorized for the whole room while renewal is in flight
    // must not disappear behind a redaction on the host's next snapshot.
    let host_check = renew
        .iter()
        .find_map(|e| match e {
            Effect::CheckParty { link: to, check } if *to == link(1) => {
                Some(check.clone())
            }
            _ => None,
        })
        .unwrap();
    let add = pending(&send(&mut hub, 1, 50, pick(1, false), 60_000_110));
    resolve(&mut hub, 1, add, 60_000_120);
    resolve(&mut hub, 1, host_check, 60_000_130);
    let expired = hub.step(
        Event::PartyAccess {
            link: link(3),
            check,
            grant: None,
        },
        now(60_000_200),
    );
    let remaining = snapshot(&expired, 1);
    assert_eq!(remaining.members.len(), 1);
    assert!(remaining.programme.unwrap().queue[0].title.is_some());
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

fn pick(revision: u64, play: bool) -> PartyRequest {
    PartyRequest::Choose {
        room: uuid(10),
        revision,
        play,
        choice: PartyChoice::Item {
            target: grant(1).unwrap().media.unwrap().target(),
        },
    }
}

fn resolve(
    hub: &mut HubCore,
    n: u128,
    check: PartyCheck,
    us: u64,
) -> Vec<Effect> {
    hub.step(
        Event::PartyAccess {
            link: link(n),
            check,
            grant: grant(n),
        },
        now(us),
    )
}

#[test]
fn shared_queue_survives_stop_idle_admission_and_a_repeated_file() {
    let mut hub = party();
    admit(&mut hub, 3, 2, join());
    refused(
        &send(&mut hub, 3, 41, pick(1, true), 3),
        PartyProblem::HostOnly,
    );
    let a = pending(&send(&mut hub, 3, 42, pick(1, false), 4));
    let b = pending(&send(&mut hub, 1, 43, pick(1, false), 5));
    resolve(&mut hub, 3, a, 6);
    let roster = snapshot(&resolve(&mut hub, 1, b, 7), 1);
    let p = roster.programme.unwrap();
    assert_ne!(p.queue[0].id, p.queue[1].id);
    refused(
        &send(&mut hub, 3, 42, pick(1, false), 8),
        PartyProblem::Changed,
    );
    let edit = PartyRequest::Edit {
        room: uuid(10),
        queue_revision: p.queue_revision,
        entry: p.queue[1].id,
        change: PartyEdit::Earlier,
    };
    refused(
        &send(&mut hub, 3, 45, edit.clone(), 9),
        PartyProblem::HostOnly,
    );
    send(&mut hub, 1, 46, edit.clone(), 10);
    refused(&send(&mut hub, 1, 47, edit, 11), PartyProblem::Changed);
    let stop = PartyRequest::Stop {
        room: uuid(10),
        revision: 1,
    };
    refused(
        &send(&mut hub, 3, 48, stop.clone(), 12),
        PartyProblem::HostOnly,
    );
    let in_flight = pending(&send(&mut hub, 1, 49, pick(1, true), 13));
    let stopped = snapshot(&send(&mut hub, 1, 50, stop, 14), 3);
    assert!(stopped.media.is_none() && !stopped.can_control());
    assert_eq!(stopped.members.len(), 2);
    assert_eq!(stopped.programme.unwrap().queue[0].id, p.queue[1].id);
    assert_eq!(hub.party_memberships().count(), 0);
    refused(&resolve(&mut hub, 1, in_flight, 15), PartyProblem::Changed);
    let idle = pending(&send(&mut hub, 2, 51, join(), 16));
    let mut seat = grant(2).unwrap();
    seat.media = None;
    let joined = hub.step(
        Event::PartyAccess {
            link: link(2),
            check: idle,
            grant: Some(seat),
        },
        now(17),
    );
    assert!(
        snapshot(&joined, 2).programme.unwrap().queue[0]
            .title
            .is_none()
    );
    let start = PartyRequest::Choose {
        room: uuid(10),
        revision: 2,
        play: true,
        choice: PartyChoice::Queued {
            entry: p.queue[1].id,
        },
    };
    let check = pending(&send(&mut hub, 1, 52, start, 18));
    let playing = snapshot(&resolve(&mut hub, 1, check, 19), 3);
    assert_eq!(playing.members.len(), 3);
    assert_eq!(playing.timeline.rate_ppm, 1_000_000);
    assert_eq!(playing.programme.as_ref().unwrap().queue.len(), 1);
    let occurrence = playing.occurrence().unwrap();
    assert_ne!(occurrence, uuid(10));
    assert_eq!(
        hub.party_memberships()
            .filter(|(_, id, _)| *id == occurrence)
            .count(),
        3
    );
}

#[test]
fn a_buffering_host_can_browse_while_guest_eof_advances_exactly_once() {
    let mut hub = party();
    admit(&mut hub, 3, 2, join());
    let append = pending(&send(&mut hub, 3, 40, pick(1, false), 3));
    resolve(&mut hub, 3, append, 4);
    send(&mut hub, 1, 41, control(1, Action::Play), 5);
    let seek = send(
        &mut hub,
        1,
        42,
        control(
            2,
            Action::Seek {
                item: uuid(500),
                us: 497_800_000,
            },
        ),
        6,
    );
    for (i, health) in [PartyHealth::Ready, PartyHealth::Buffering]
        .into_iter()
        .enumerate()
    {
        send(
            &mut hub,
            1,
            43 + i as u128,
            PartyRequest::Report {
                room: uuid(10),
                revision: 3,
                health,
            },
            7 + i as u64,
        );
    }
    assert!(hub.step(Event::Tick, now(2_000_009)).is_empty());
    let playing = snapshot(&seek, 3);
    let browse = PartyRequest::Watching {
        room: playing.room,
        occurrence: playing.occurrence().unwrap(),
        watching: false,
    };
    let live = snapshot(&send(&mut hub, 1, 45, browse, 2_000_010), 3);
    assert!(!live.waiting && live.members[0].host);
    assert_eq!(live.members[0].health, PartyHealth::Browsing);
    assert_eq!(live.timeline.rate_ppm, 1_000_000);
    let end = PartyRequest::Finished {
        room: playing.room,
        occurrence: playing.occurrence().unwrap(),
        revision: live.revision,
    };
    let auto = pending(&send(&mut hub, 3, 46, end.clone(), 2_200_010));
    assert!(send(&mut hub, 3, 47, end.clone(), 2_200_011).is_empty());
    let next = snapshot(&resolve(&mut hub, 3, auto, 2_200_012), 1);
    assert_eq!(next.target(), live.target());
    assert_ne!(next.occurrence(), live.occurrence());
    assert_eq!(next.timeline.position_us, 0);
    assert!(next.programme.as_ref().unwrap().queue.is_empty());
    assert_eq!(next.members[0].health, PartyHealth::Loading);
    refused(
        &send(&mut hub, 1, 48, end, 2_200_013),
        PartyProblem::Changed,
    );
    let finish = PartyRequest::Finished {
        room: next.room,
        occurrence: next.occurrence().unwrap(),
        revision: next.revision,
    };
    let done = snapshot(&send(&mut hub, 1, 49, finish, 2_200_014), 3);
    assert!(done.occurrence().is_none() && done.media.is_none());
    assert_eq!(done.members.len(), 2);
}

#[test]
fn the_last_screen_to_browse_parks_the_clock_and_retains_the_queue() {
    let mut hub = party();
    admit(&mut hub, 3, 2, join());
    let add = pending(&send(&mut hub, 3, 90, pick(1, false), 3));
    resolve(&mut hub, 3, add, 4);
    let playing =
        snapshot(&send(&mut hub, 1, 91, control(1, Action::Play), 5), 3);
    let watching = |watching| PartyRequest::Watching {
        room: playing.room,
        occurrence: playing.occurrence().unwrap(),
        watching,
    };
    let host_out =
        snapshot(&send(&mut hub, 1, 92, watching(false), 1_000_005), 3);
    assert_eq!(host_out.timeline, playing.timeline);
    let parked =
        snapshot(&send(&mut hub, 3, 93, watching(false), 2_000_005), 1);
    assert_eq!(parked.timeline.rate_ppm, 0);
    assert_eq!(parked.timeline.position_us, 44_000_000);
    let back = snapshot(&send(&mut hub, 1, 94, watching(true), 8_000_005), 1);
    assert_eq!(back.timeline.position_at(8_000_005), 44_000_000);
    assert_eq!(back.programme, playing.programme);
    assert_eq!(back.members.len(), 2);
}

#[test]
fn selection_cannot_cross_an_unchecked_join_or_disclose_an_unshareable_title() {
    let mut hub = party();
    let before = pending(&send(&mut hub, 1, 40, pick(1, true), 2));
    admit(&mut hub, 3, 3, join());
    refused(&resolve(&mut hub, 1, before, 4), PartyProblem::Changed);
    let check = pending(&send(&mut hub, 1, 41, pick(1, true), 5));
    let denied = hub.step(
        Event::PartyAccess {
            link: link(1),
            check,
            grant: None,
        },
        now(6),
    );
    refused(&denied, PartyProblem::CannotShare);
    let original =
        snapshot(&send(&mut hub, 3, 42, control(1, Action::Play), 7), 3);
    assert_eq!(original.occurrence(), Some(uuid(10)));
    assert_eq!(original.members.len(), 2);
}

#[test]
fn old_clients_keep_single_title_rooms_and_never_receive_an_idle_snapshot() {
    let mut hub = party();
    let mut legacy = hello(idle());
    legacy.party_version = None;
    let welcome = hub.step(
        Event::Connect {
            link: link(5),
            key: DeviceKey {
                account_id: device(1).account_id,
                ..device(5)
            },
            hello: legacy,
        },
        now(2),
    );
    assert!(welcome.iter().any(|e| matches!(
        e,
        Effect::Send {
            frame: ServerFrame::Welcome {
                party_version: Some(1),
                ..
            },
            ..
        }
    )));
    let discover = send(&mut hub, 5, 59, PartyRequest::Discover, 3);
    assert!(discover.iter().any(|e| matches!(e, Effect::Send {
        frame: ServerFrame::Party(PartyEvent::Rooms { rooms, .. }), ..
    } if rooms.is_empty())));
    refused(&send(&mut hub, 5, 60, join(), 3), PartyProblem::Unavailable);
    let target = grant(5).unwrap().media.unwrap().target();
    let check = pending(&send(
        &mut hub,
        5,
        61,
        PartyRequest::Create {
            target,
            position_us: 0,
            shared: true,
        },
        4,
    ));
    let mut old = grant(5).unwrap();
    old.room = uuid(20);
    old.code = Text::new("DEFG23").unwrap();
    let joined = hub.step(
        Event::PartyAccess {
            link: link(5),
            check,
            grant: Some(old),
        },
        now(5),
    );
    let snapshot = snapshot(&joined, 5);
    let json = serde_json::to_value(snapshot).unwrap();
    assert!(
        json.get("programme").is_none() && json["media"]["file"].is_string()
    );
    refused(
        &send(
            &mut hub,
            5,
            62,
            PartyRequest::Stop {
                room: uuid(20),
                revision: 1,
            },
            6,
        ),
        PartyProblem::Changed,
    );
}

#[test]
fn dismissed_output_follows_new_occurrences_but_not_roster_or_queue_edits() {
    use ferrex_remote_core::party_client::*;
    let mut hub = party();
    let mut client = PartyClient::new(uuid(600));
    client.step(
        PartyInput::Welcome {
            boot: uuid(999),
            version: Some(PARTY_VERSION),
        },
        0,
    );
    let admitted = client.step(PartyInput::Request { request: join() }, 1);
    let ClientFrame::Intent { id, .. } = admitted.outgoing[0] else {
        panic!()
    };
    let first = snapshot(&admit(&mut hub, 3, 2, join()), 3);
    client.step(
        PartyInput::Received {
            event: PartyEvent::Joined {
                request: id,
                snapshot: first,
            },
        },
        2,
    );
    let browse = client.step(PartyInput::Browse, 3);
    assert!(browse.view.browsing && browse.view.current.is_some());
    send(
        &mut hub,
        3,
        69,
        PartyRequest::Watching {
            room: uuid(10),
            occurrence: uuid(10),
            watching: false,
        },
        3,
    );
    assert_eq!(hub.party_memberships().count(), 1);
    let changed = |snapshot| PartyInput::Received {
        event: PartyEvent::Changed { snapshot },
    };
    let edit = pending(&send(&mut hub, 1, 42, pick(1, false), 4));
    let queue = snapshot(&resolve(&mut hub, 1, edit, 5), 3);
    assert!(client.step(changed(queue), 5).effect.is_none());
    let back = client.step(PartyInput::Watch, 6);
    assert!(back.effect.is_none() && back.view.joining && back.view.browsing);
    let ClientFrame::Intent { id, ref intent } = back.outgoing[0] else {
        panic!()
    };
    let Intent::Party { request } = intent else {
        panic!()
    };
    let replies = send(&mut hub, 3, id.as_u128(), request.clone(), 6);
    assert_eq!(hub.party_memberships().count(), 2);
    let ack = replies
        .into_iter()
        .find_map(|effect| match effect {
            Effect::Send {
                frame: ServerFrame::Party(event @ PartyEvent::Watching { .. }),
                ..
            } => Some(event),
            _ => None,
        })
        .unwrap();
    assert!(matches!(
        client.step(PartyInput::Received { event: ack }, 6).effect,
        Some(PartyEffect::Load {
            position_us: 42_000_000,
            ..
        })
    ));
    client.step(PartyInput::Browse, 7);
    let retry = client.step(PartyInput::Watch, 7);
    let ClientFrame::Intent { id, .. } = retry.outgoing[0] else {
        panic!()
    };
    let cancelled = client.step(PartyInput::Browse, 7);
    assert!(matches!(
        cancelled.outgoing.as_slice(),
        [ClientFrame::Intent {
            intent: Intent::Party {
                request: PartyRequest::Watching {
                    watching: false,
                    ..
                }
            },
            ..
        }]
    ));
    let late = client.step(
        PartyInput::Received {
            event: PartyEvent::Watching { request: id },
        },
        7,
    );
    assert!(late.effect.is_none() && late.view.browsing && !late.view.joining);
    let play = pending(&send(&mut hub, 1, 43, pick(1, true), 8));
    let restart = snapshot(&resolve(&mut hub, 1, play, 9), 3);
    assert!(matches!(
        client.step(changed(restart.clone()), 9).effect,
        Some(PartyEffect::Load { position_us: 0, .. })
    ));
    let idle = snapshot(
        &send(
            &mut hub,
            1,
            44,
            PartyRequest::Stop {
                room: uuid(10),
                revision: restart.revision,
            },
            10,
        ),
        3,
    );
    let stopped = client.step(changed(idle), 10);
    assert_eq!(stopped.effect, Some(PartyEffect::Stop));
    assert!(client.step(changed(restart), 11).effect.is_none());
    assert!(client.view().current.as_ref().unwrap().media.is_none());
}

#[test]
fn advance_rechecks_after_reporter_loss_and_cannot_win_over_a_seek() {
    let mut hub = party();
    admit(&mut hub, 3, 2, join());
    let append = pending(&send(&mut hub, 3, 40, pick(1, false), 3));
    resolve(&mut hub, 3, append, 4);
    send(&mut hub, 1, 41, control(1, Action::Play), 5);
    let finish = PartyRequest::Finished {
        room: uuid(10),
        occurrence: uuid(10),
        revision: 2,
    };
    let attempt = pending(&send(&mut hub, 1, 42, finish, 6));
    let sought = send(
        &mut hub,
        3,
        43,
        control(
            2,
            Action::Seek {
                item: uuid(500),
                us: 22_000_000,
            },
        ),
        7,
    );
    assert_eq!(snapshot(&sought, 3).timeline.position_us, 22_000_000);
    assert!(resolve(&mut hub, 1, attempt, 8).is_empty());
    // The renderer can end before the advertised file duration. Once the
    // host is browsing and the final output reaches EOF, no one is left to
    // report another EOF for this occurrence.
    let finish = PartyRequest::Finished {
        room: uuid(10),
        occurrence: uuid(10),
        revision: 3,
    };
    let second = pending(&send(&mut hub, 3, 44, finish, 9));
    let replacement =
        pending(&hub.step(Event::Lost { link: link(3) }, now(10)));
    assert_ne!(replacement.id, second.id);
    assert!(resolve(&mut hub, 3, second, 11).is_empty());
    let now_playing = snapshot(&resolve(&mut hub, 1, replacement, 12), 1);
    assert_ne!(now_playing.occurrence(), Some(uuid(10)));
    assert!(now_playing.programme.unwrap().queue.is_empty());
}

#[test]
fn inaccessible_next_item_remains_queued_in_an_idle_room() {
    let mut hub = party();
    let append = pending(&send(&mut hub, 1, 40, pick(1, false), 2));
    let queued = snapshot(&resolve(&mut hub, 1, append, 3), 1);
    let guard = pending(&send(
        &mut hub,
        1,
        41,
        PartyRequest::Finished {
            room: uuid(10),
            occurrence: uuid(10),
            revision: 1,
        },
        4,
    ));
    let denied = hub.step(
        Event::PartyAccess {
            link: link(1),
            check: guard,
            grant: None,
        },
        now(5),
    );
    let idle = snapshot(&denied, 1);
    assert_eq!(idle.code, queued.code);
    assert!(idle.media.is_none() && idle.timeline.rate_ppm == 0);
    let programme = idle.programme.unwrap();
    assert!(programme.blocked);
    assert_eq!(programme.queue, queued.programme.unwrap().queue);
}

/// Everybody stays connected and authorized until `until`.
fn stay(hub: &mut HubCore, from: u64, until: u64) -> Vec<Effect> {
    let mut seen = vec![];
    let mut us = from;
    while us < until {
        us = (us + 10_000_000).min(until);
        for n in 1..=4 {
            let frame = ClientFrame::Ping {
                c0: us,
                rtt_us: None,
            };
            let mut effects = hub.step(
                Event::Frame {
                    link: link(n),
                    frame,
                },
                now(us),
            );
            // Renewals of access come due once a minute.
            while let Some((to, check)) = effects.iter().find_map(|e| match e {
                Effect::CheckParty { link, check } => {
                    Some((*link, check.clone()))
                }
                _ => None,
            }) {
                effects.retain(|e| {
                    !matches!(e, Effect::CheckParty { check: c, .. } if *c == check)
                });
                effects.extend(hub.step(
                    Event::PartyAccess {
                        link: to,
                        check,
                        grant: grant(to.0.as_u128() - 1000),
                    },
                    now(us),
                ));
            }
            seen.extend(effects);
        }
    }
    seen
}

fn left(effects: &[Effect], n: u128) -> Option<Option<PartyProblem>> {
    effects.iter().find_map(|e| match e {
        Effect::Send {
            link: to,
            frame: ServerFrame::Party(PartyEvent::Left { reason, .. }),
        } if *to == link(n) => Some(*reason),
        _ => None,
    })
}

#[test]
fn a_party_closes_quietly_after_half_an_hour_with_nobody_watching() {
    const MINUTE: u64 = 60_000_000;
    let mut hub = party();
    let room = snapshot(&admit(&mut hub, 3, 2, join()), 1);
    let watching = |watching| PartyRequest::Watching {
        room: room.room,
        occurrence: room.occurrence().unwrap(),
        watching,
    };
    // The title is paused and stays open on both screens for two hours.
    let paused = stay(&mut hub, 2, 120 * MINUTE);
    assert!(left(&paused, 1).is_none() && left(&paused, 3).is_none());

    // One screen is enough.
    let mut t = 120 * MINUTE;
    send(&mut hub, 1, 60, watching(false), t);
    assert!(left(&stay(&mut hub, t, t + 40 * MINUTE), 1).is_none());

    // Whoever comes back starts the half hour again.
    t += 40 * MINUTE;
    send(&mut hub, 3, 61, watching(false), t);
    assert!(left(&stay(&mut hub, t, t + 29 * MINUTE), 1).is_none());
    t += 29 * MINUTE;
    send(&mut hub, 1, 62, watching(true), t);
    send(&mut hub, 1, 63, watching(false), t + 1);
    assert!(left(&stay(&mut hub, t + 1, t + 29 * MINUTE), 1).is_none());

    // Then it closes for both, with nothing to explain to either.
    let closed = stay(&mut hub, t + 29 * MINUTE, t + 31 * MINUTE);
    assert_eq!(left(&closed, 1), Some(None));
    assert_eq!(left(&closed, 3), Some(None));
    refused(
        &send(&mut hub, 3, 64, join(), t + 31 * MINUTE),
        PartyProblem::Unavailable,
    );
}

#[path = "party/channels.rs"]
mod channels;
#[path = "party/orders.rs"]
mod orders;
#[path = "party/restart.rs"]
mod restart;
