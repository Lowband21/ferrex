use super::*;
use ferrex_remote_core::party_client::*;

fn hub() -> HubCore {
    versioned_hub(CHANNEL_VERSION)
}
fn versioned_hub(version: u16) -> HubCore {
    let mut hub = HubCore::new(uuid(999));
    for n in 1..=4 {
        let mut hello = hello(idle());
        hello.party_version = Some(version);
        hub.step(
            Event::Connect {
                link: link(n),
                key: device(n),
                hello,
            },
            now(0),
        );
    }
    hub
}

fn watch(alone: bool) -> PartyRequest {
    PartyRequest::WatchChannel {
        channel: uuid(88),
        alone,
    }
}

fn sample(launch: u128, playing: bool, position_us: u64) -> ChannelOutput {
    ChannelOutput {
        channel: uuid(88),
        launch: uuid(launch),
        target: grant(1).unwrap().media.unwrap().target(),
        position_us,
        playing,
    }
}

fn play(launch: u128, playing: bool, position_us: u64) -> PartyRequest {
    PartyRequest::ChannelPlayback {
        output: Some(sample(launch, playing, position_us)),
    }
}

fn approve(
    hub: &mut HubCore,
    n: u128,
    check: PartyCheck,
    occurrence: u128,
    us: u64,
) -> Vec<Effect> {
    let PartyLookup::Channel {
        channel, action, ..
    } = *check.lookup
    else {
        panic!()
    };
    let mut answer = grant(n).unwrap();
    let media = answer.media.take().unwrap();
    if occurrence == 0 {
        answer.live = Some(if matches!(action, ChannelCheck::Tune { .. }) {
            ChannelGrant::Local
        } else {
            ChannelGrant::Empty
        });
    } else {
        let presenter = match action {
            ChannelCheck::Follow { device, launch, .. } => {
                Some(ChannelPresenter {
                    device,
                    launch,
                    member: uuid(707),
                    name: Text::new("Host").unwrap(),
                })
            }
            _ => None,
        };
        let live = Box::new(LiveChannel {
            link: ChannelLink {
                next_turn: false,
                playlist: None,
                channel,
                previous: occurrence > 1,
                next: true,
            },
            title: Text::new("Friday").unwrap(),
            occurrence: uuid(occurrence),
            record_history: true,
            authority: presenter
                .map_or(ChannelAuthority::Shared, ChannelAuthority::Presenter),
        });
        answer.live = Some(ChannelGrant::Programme {
            live,
            media,
            position_us: 45_000_000,
        });
    }
    hub.step(
        Event::PartyAccess {
            link: link(n),
            check,
            grant: Some(answer),
        },
        now(us),
    )
}

#[test]
fn an_empty_shared_schedule_never_starts_the_viewers_individual_session() {
    let mut h = hub();
    let check = pending(&send(&mut h, 1, 5, watch(false), 1));
    let mut answer = grant(1).unwrap();
    answer.media = None;
    answer.live = Some(ChannelGrant::Empty);
    let reply = h.step(
        Event::PartyAccess {
            link: link(1),
            check,
            grant: Some(answer),
        },
        now(2),
    );
    refused(&reply, PartyProblem::NoProgramme);
    assert!(!reply.iter().any(|e| matches!(
        e,
        Effect::Send {
            frame: ServerFrame::Party(PartyEvent::ChannelReady { .. }),
            ..
        }
    )));
    assert!(h.channel_screen(device(1)).is_none());
    let retry = pending(&send(&mut h, 3, 6, watch(false), 3));
    assert!(matches!(
        *retry.lookup,
        PartyLookup::Channel {
            action: ChannelCheck::Tune { .. },
            ..
        }
    ));
}

#[test]
fn individual_channel_joins_paused_host_and_does_not_expose_a_code_or_controls()
{
    let mut h = hub();
    let a = pending(&send(&mut h, 1, 40, watch(false), 1));
    let first = approve(&mut h, 1, a, 0, 2);
    assert!(first.iter().any(|e|matches!(e,Effect::Send{frame:ServerFrame::Party(PartyEvent::ChannelReady{channel,..}),..} if *channel==uuid(88))));
    // A racing screen waits for confirmed output, never taking ownership.
    let waiting = send(&mut h, 3, 41, watch(false), 3);
    assert!(
        !waiting
            .iter()
            .any(|e| matches!(e, Effect::CheckParty { .. }))
    );
    let b = pending(&send(&mut h, 1, 42, play(100, false, 9_000_000), 4));
    assert!(
        matches!(*b.lookup,PartyLookup::Channel{action:ChannelCheck::Follow{device:d,..},..} if d==device(1))
    );
    let joined = approve(&mut h, 3, b, 1, 5);
    let seat = snapshot(&joined, 3);
    assert!(seat.code.is_none() && !seat.host() && !seat.can_control());
    assert_eq!(seat.members.len(), 2);
    assert_eq!(seat.timeline.position_at(500), 9_000_000);
    assert_eq!(
        h.channel_screen(device(3)),
        Some(ChannelParticipation {
            private_room: None,
            playlist: false,
            channel: uuid(88),
            shared: false,
            record_history: true,
            checkpoint: false
        })
    );
    assert_eq!(h.channel_screen(device(1)), None);
    assert!(joined.iter().any(|e| matches!(e,Effect::Send{link:l,frame:ServerFrame::Party(PartyEvent::ChannelAudience{viewers:1,..})} if *l==link(1))));
    refused(
        &send(&mut h, 3, 43, control(1, Action::Play), 6),
        PartyProblem::HostOnly,
    );
    refused(
        &send(&mut h, 3, 44, pick(1, true), 7),
        PartyProblem::HostOnly,
    );
    refused(&send(&mut h, 4, 45, join(), 8), PartyProblem::Unavailable);
    refused(
        &send(&mut h, 2, 46, PartyRequest::JoinOwn { room: seat.room }, 9),
        PartyProblem::Unavailable,
    );
    let c = pending(&send(&mut h, 2, 47, watch(false), 10));
    let own = approve(&mut h, 2, c, 1, 11);
    assert_eq!(snapshot(&own, 2).members.len(), 3);
    assert_eq!(
        h.channel_screen(device(2)),
        Some(ChannelParticipation {
            private_room: None,
            playlist: false,
            channel: uuid(88),
            shared: false,
            record_history: false,
            checkpoint: false
        })
    );
    let movement = send(&mut h, 1, 48, play(100, true, 44_000_000), 12);
    assert_eq!(
        snapshot(&movement, 3).timeline.position_at(1_000_012),
        45_000_000
    );
    let next = pending(&send(&mut h, 1, 49, play(101, true, 0), 13));
    let changed = approve(&mut h, 1, next, 2, 14);
    assert_eq!(snapshot(&changed, 2).occurrence(), Some(uuid(2)));
    assert_eq!(snapshot(&changed, 3).media, seat.media);
    let solo = pending(&send(&mut h, 4, 50, watch(true), 15));
    assert!(matches!(
        *solo.lookup,
        PartyLookup::Channel {
            action: ChannelCheck::Tune { alone: true },
            ..
        }
    ));
    approve(&mut h, 4, solo, 0, 16);
    assert_eq!(h.party_memberships().count(), 2);
    send(
        &mut h,
        1,
        51,
        PartyRequest::ChannelPlayback { output: None },
        17,
    );
    assert_eq!(h.party_memberships().count(), 0);
}

#[test]
fn a_second_screen_on_the_same_account_can_control_and_leave_without_moving_the_first()
 {
    assert_eq!(device(1).account_id, device(2).account_id);
    assert_ne!(device(1).client_device_id, device(2).client_device_id);
    let mut h = hub();
    let start = pending(&send(&mut h, 1, 50, watch(false), 1));
    let first = snapshot(&approve(&mut h, 1, start, 1, 2), 1);
    let follow = pending(&send(&mut h, 2, 51, watch(false), 3));
    assert!(matches!(*follow.lookup, PartyLookup::Channel{
        action: ChannelCheck::Current { occurrence }, ..
    } if Some(occurrence) == first.occurrence()));
    let second = snapshot(&approve(&mut h, 2, follow, 1, 4), 2);
    assert_eq!(second.room, first.room);
    assert_eq!(second.timeline, first.timeline);
    assert!(second.code.is_none() && second.can_control() && !second.host());
    assert_eq!(second.members.len(), 2);
    assert_eq!(second.members.iter().filter(|m| m.yours).count(), 1);
    let pause = send(&mut h, 2, 52, control(second.revision, Action::Pause), 5);
    let synced = snapshot(&pause, 1);
    assert!(synced.host() && synced.can_control());
    assert_eq!(synced.timeline.rate_ppm, 0);
    let left = send(&mut h, 2, 53, PartyRequest::Leave { room: first.room }, 6);
    let remaining = snapshot(&left, 1);
    assert_eq!(remaining.members.len(), 1);
    assert_eq!(remaining.occurrence(), first.occurrence());
    assert_eq!(remaining.timeline, synced.timeline);
    assert!(
        remaining.host() && h.channel_screen(device(1)).unwrap().checkpoint
    );
    assert!(h.channel_screen(device(2)).is_none());
}

#[test]
fn shared_channel_serializes_starts_and_title_changes_and_keeps_playing_on_host_exit()
 {
    let mut h = hub();
    let a = pending(&send(&mut h, 1, 50, watch(false), 1));
    let b = pending(&send(&mut h, 3, 51, watch(false), 2));
    let first = approve(&mut h, 1, a, 1, 3);
    let host = snapshot(&first, 1);
    assert!(host.code.is_none() && host.host() && host.shared);
    assert_eq!(host.timeline.position_us, 45_000_000);
    let retry = pending(&approve(&mut h, 3, b, 1, 4));
    assert!(
        matches!(*retry.lookup,PartyLookup::Channel{action:ChannelCheck::Current{occurrence},..} if occurrence==uuid(1))
    );
    let joined = approve(&mut h, 3, retry, 1, 5);
    let seat = snapshot(&joined, 3);
    assert!(seat.can_control() && !seat.host());
    assert_eq!(seat.timeline, host.timeline);
    assert_eq!(
        h.channel_screen(device(1)),
        Some(ChannelParticipation {
            private_room: None,
            playlist: false,
            channel: uuid(88),
            shared: true,
            record_history: true,
            checkpoint: true
        })
    );
    assert!(!h.channel_screen(device(3)).unwrap().checkpoint);
    let pause = send(&mut h, 3, 52, control(1, Action::Pause), 6);
    assert_eq!(snapshot(&pause, 1).timeline.rate_ppm, 0);
    refused(
        &send(
            &mut h,
            1,
            53,
            PartyRequest::Share {
                room: seat.room,
                revision: 2,
                shared: false,
            },
            7,
        ),
        PartyProblem::Changed,
    );
    let next = PartyRequest::ChannelStep {
        room: seat.room,
        revision: 2,
        occurrence: uuid(1),
        previous: false,
    };
    let check = pending(&send(&mut h, 3, 54, next.clone(), 8));
    refused(&send(&mut h, 1, 55, next, 9), PartyProblem::Changed);
    let changed = approve(&mut h, 3, check, 2, 10);
    assert_eq!(snapshot(&changed, 3).occurrence(), Some(uuid(2)));
    assert_eq!(snapshot(&changed, 1).occurrence(), Some(uuid(2)));
    let left = send(&mut h, 1, 56, PartyRequest::Leave { room: seat.room }, 11);
    let remaining = snapshot(&left, 3);
    assert!(
        remaining.host() && remaining.can_control() && remaining.code.is_none()
    );
    assert!(h.channel_screen(device(3)).unwrap().checkpoint);
    let finish = PartyRequest::Finished {
        room: seat.room,
        revision: remaining.revision,
        occurrence: uuid(2),
    };
    let check = pending(&send(&mut h, 3, 57, finish.clone(), 12));
    let stale = send(&mut h, 3, 58, finish, 13);
    assert!(!stale.iter().any(|e| matches!(e, Effect::CheckParty { .. })));
    approve(&mut h, 3, check, 0, 14);
    assert_eq!(h.party_memberships().count(), 0);
}

#[test]
fn a_connected_viewer_checkpoints_while_the_shared_host_reconnects() {
    let mut h = hub();
    for n in [1, 3, 4] {
        let check = pending(&send(&mut h, n, n, watch(false), 1));
        approve(&mut h, n, check, 1, 2);
    }
    let revision = h.party_membership_revision();
    let lost = h.step(Event::Lost { link: link(1) }, now(3));
    let room = snapshot(&lost, 3).room;
    assert!(h.party_membership_revision() > revision);
    let writers = |h: &HubCore| {
        [1, 3, 4]
            .into_iter()
            .filter(|n| h.channel_screen(device(*n)).unwrap().checkpoint)
            .collect::<Vec<_>>()
    };
    assert_eq!(writers(&h), [3]);
    h.step(Event::Lost { link: link(3) }, now(4));
    assert_eq!(writers(&h), [4]);
    let mut hello = hello(idle());
    hello.party_version = Some(CHANNEL_VERSION);
    h.step(
        Event::Connect {
            link: link(11),
            key: device(1),
            hello,
        },
        now(5),
    );
    let resume =
        pending(&send(&mut h, 11, 51, PartyRequest::Resume { room }, 6));
    assert_eq!(writers(&h), [4]);
    approve(&mut h, 11, resume, 1, 7);
    assert_eq!(writers(&h), [1]);
}

#[test]
fn joins_before_and_during_a_step_wait_for_the_new_occurrence_and_recheck_its_file()
 {
    let mut h = hub();
    let first = pending(&send(&mut h, 1, 101, watch(false), 1));
    let room = snapshot(&approve(&mut h, 1, first, 1, 2), 1);
    let old = pending(&send(&mut h, 3, 103, watch(false), 3));
    let step = pending(&send(
        &mut h,
        1,
        104,
        PartyRequest::ChannelStep {
            room: room.room,
            revision: room.revision,
            occurrence: uuid(1),
            previous: false,
        },
        4,
    ));
    let quiet = |effects: Vec<Effect>| {
        assert!(!effects.iter().any(|e| matches!(
            e,
            Effect::CheckParty { .. }
                | Effect::Send {
                    frame: ServerFrame::Party(
                        PartyEvent::Joined { .. } | PartyEvent::Refused { .. }
                    ),
                    ..
                }
        )))
    };
    quiet(send(&mut h, 4, 105, watch(false), 5));
    quiet(approve(&mut h, 3, old, 1, 6));
    let effects = approve(&mut h, 1, step, 2, 7);
    for guest in [3, 4] {
        let check = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::CheckParty {
                    link: screen,
                    check,
                } if *screen == link(guest) => Some(check.clone()),
                _ => None,
            })
            .unwrap();
        assert!(
            matches!(*check.lookup,PartyLookup::Channel{action:ChannelCheck::Current{occurrence},..} if occurrence==uuid(2))
        );
        let joined = snapshot(
            &approve(&mut h, guest, check, 2, 8 + guest as u64),
            guest,
        );
        assert_eq!(joined.occurrence(), Some(uuid(2)));
        assert_eq!(joined.room, room.room);
    }
}

#[test]
fn a_cancelled_first_start_wakes_the_next_watcher_without_granting_a_stale_seat()
 {
    let mut h = hub();
    let first = pending(&send(&mut h, 1, 101, watch(false), 1));
    approve(&mut h, 1, first, 0, 2);
    send(&mut h, 3, 102, watch(false), 3);
    let retry = pending(&send(
        &mut h,
        1,
        103,
        PartyRequest::Cancel {
            admission: uuid(101),
        },
        4,
    ));
    assert!(matches!(
        *retry.lookup,
        PartyLookup::Channel {
            action: ChannelCheck::Tune { alone: false },
            ..
        }
    ));
    let ready = approve(&mut h, 3, retry, 0, 5);
    assert!(ready.iter().any(|e|matches!(e,Effect::Send{link:screen,frame:ServerFrame::Party(
        PartyEvent::ChannelReady{request,publish:true,..})} if *screen==link(3) && *request==uuid(102))));
    assert_eq!(h.party_memberships().count(), 0);
}

#[test]
fn startup_does_not_skip_the_opening_scene_and_late_arrivals_leave_the_clock_alone()
 {
    let mut h = hub();
    let first = pending(&send(&mut h, 1, 31, watch(false), 1));
    let opened = snapshot(&approve(&mut h, 1, first, 1, 2), 1);
    assert_eq!(opened.timeline.position_at(5_000_000), 45_000_000);
    let report = PartyRequest::Report {
        room: opened.room,
        revision: opened.revision,
        health: PartyHealth::Ready,
    };
    let running = snapshot(&send(&mut h, 1, 32, report, 5_000_000), 1);
    assert_eq!(running.timeline.position_at(7_000_000), 47_000_000);
    let second = pending(&send(&mut h, 3, 33, watch(false), 7_000_000));
    let late = snapshot(&approve(&mut h, 3, second, 1, 7_500_000), 3);
    assert_eq!(late.revision, running.revision);
    assert_eq!(late.timeline.position_us, 47_500_000);
    assert_eq!(
        late.timeline.position_at(8_000_000),
        running.timeline.position_at(8_000_000)
    );
    assert_eq!(late.timeline.position_at(8_000_000), 48_000_000);
}

#[test]
fn legacy_clients_and_rejected_or_cancelled_admissions_cannot_launch() {
    let mut h = hub();
    // The old client replaces the device on a fresh transport. Reusing
    // its live link ID would fail the handshake before negotiation.
    connect(&mut h, 4, 44, 1);
    refused(
        &send(&mut h, 44, 89, watch(false), 2),
        PartyProblem::Unavailable,
    );
    let a = pending(&send(&mut h, 1, 90, watch(false), 3));
    let denied = h.step(
        Event::PartyAccess {
            link: link(1),
            check: a,
            grant: None,
        },
        now(4),
    );
    refused(&denied, PartyProblem::Unavailable);
    let a = pending(&send(&mut h, 1, 91, watch(false), 5));
    send(
        &mut h,
        1,
        92,
        PartyRequest::Cancel {
            admission: uuid(91),
        },
        6,
    );
    assert!(approve(&mut h, 1, a, 1, 7).is_empty());
    assert_eq!(h.party_memberships().count(), 0);
}

#[test]
fn native_publisher_emits_changes_immediately_and_ignores_late_local_replies() {
    let mut client = PartyClient::new(uuid(417));
    client.step(
        PartyInput::Welcome {
            boot: uuid(999),
            version: Some(CHANNEL_VERSION),
        },
        0,
    );
    let tune = client.step(
        PartyInput::Request {
            request: watch(false),
        },
        1,
    );
    let ClientFrame::Intent { id, .. } = tune.outgoing[0] else {
        panic!()
    };
    let ready = PartyInput::Received {
        event: PartyEvent::ChannelReady {
            channel: uuid(88),
            request: id,
            publish: true,
            idle: false,
        },
    };
    assert_eq!(client.step(ready.clone(), 2).local_channel, Some(uuid(88)));
    assert_eq!(client.step(ready, 3).local_channel, None);
    let output = |n, playing, p| PartyInput::PublishChannel {
        output: Some(sample(n, playing, p)),
    };
    assert_eq!(client.step(output(1, true, 0), 4).outgoing.len(), 1);
    assert!(
        client
            .step(output(1, true, 1_000_000), 1_000_004)
            .outgoing
            .is_empty()
    );
    assert_eq!(
        client
            .step(output(1, false, 1_100_000), 1_100_004)
            .outgoing
            .len(),
        1
    );
    assert_eq!(
        client
            .step(output(1, false, 12_000_000), 1_200_004)
            .outgoing
            .len(),
        1
    );
    assert_eq!(
        client
            .step(output(2, false, 12_000_000), 1_300_004)
            .outgoing
            .len(),
        1
    );
    assert_eq!(
        client
            .step(PartyInput::PublishChannel { output: None }, 1_400_004)
            .outgoing
            .len(),
        1
    );
    assert!(
        client
            .step(output(1, true, 0), 2_000_000)
            .outgoing
            .is_empty()
    );
}

#[test]
fn revoked_viewers_and_in_flight_checks_cannot_survive_an_audience_edit() {
    let mut h = hub();
    for user in [1, 3] {
        let check = pending(&send(
            &mut h,
            user,
            90 + user,
            watch(false),
            user as u64 * 2,
        ));
        approve(&mut h, user, check, 1, user as u64 * 2 + 1);
    }
    let old = pending(&send(&mut h, 4, 94, watch(false), 10));
    let removed = h.step(
        Event::ChannelChanged {
            channel: uuid(88),
            shared: true,
            audience: Some(vec![device(1).account_id]),
        },
        now(11),
    );
    assert_eq!(h.party_memberships().count(), 1);
    assert!(h.channel_screen(device(3)).is_none());
    assert_eq!(snapshot(&removed, 1).members.len(), 1);
    assert!(removed.iter().any(|e| matches!(e,Effect::Send {link:dest, frame:ServerFrame::Party(PartyEvent::Left{..})} if *dest==link(3))));
    approve(&mut h, 4, old, 1, 12);
    assert!(h.channel_screen(device(4)).is_none());
    h.step(
        Event::ChannelChanged {
            channel: uuid(88),
            shared: false,
            audience: None,
        },
        now(13),
    );
    assert_eq!(h.party_memberships().count(), 0);
}

#[test]
fn cancelled_or_reconfigured_first_play_releases_the_native_reservation() {
    let mut h = hub();
    let first = pending(&send(&mut h, 1, 91, watch(false), 1));
    approve(&mut h, 1, first, 0, 2);
    send(
        &mut h,
        1,
        92,
        PartyRequest::Cancel {
            admission: uuid(91),
        },
        3,
    );
    let next = pending(&send(&mut h, 3, 93, watch(false), 4));
    assert!(matches!(
        *next.lookup,
        PartyLookup::Channel {
            action: ChannelCheck::Tune { alone: false },
            ..
        }
    ));
    approve(&mut h, 3, next, 0, 5);
    send(&mut h, 3, 94, play(100, true, 0), 6);
    let changed = h.step(
        Event::ChannelChanged {
            channel: uuid(88),
            shared: true,
            audience: None,
        },
        now(7),
    );
    assert!(changed.iter().any(|e|matches!(e,Effect::Send{link:dest,frame:ServerFrame::Party(PartyEvent::ChannelDetached{..})} if *dest==link(3))));
    send(&mut h, 3, 95, play(100, true, 100_000), 8);
    let new = pending(&send(&mut h, 1, 96, watch(false), 9));
    assert!(matches!(
        *new.lookup,
        PartyLookup::Channel {
            action: ChannelCheck::Tune { alone: false },
            ..
        }
    ));
    let shared = approve(&mut h, 1, new, 1, 10);
    assert!(snapshot(&shared, 1).shared);
}

#[test]
fn direct_join_correlates_the_channel_and_leaving_releases_the_player() {
    let mut h = hub();
    let mut client = PartyClient::new(uuid(417));
    client.step(
        PartyInput::Welcome {
            boot: uuid(999),
            version: Some(CHANNEL_VERSION),
        },
        0,
    );
    let start = client.step(
        PartyInput::Request {
            request: watch(false),
        },
        1,
    );
    let ClientFrame::Intent { id, .. } = start.outgoing[0] else {
        panic!()
    };
    let access = pending(&h.step(
        Event::Frame {
            link: link(1),
            frame: start.outgoing[0].clone(),
        },
        now(2),
    ));
    let current = snapshot(&approve(&mut h, 1, access, 1, 3), 1);
    let mut wrong = current.clone();
    wrong
        .programme
        .as_mut()
        .unwrap()
        .live
        .as_mut()
        .unwrap()
        .channel = uuid(606);
    let answer = |snapshot| PartyInput::Received {
        event: PartyEvent::Joined {
            request: id,
            snapshot,
        },
    };
    assert!(client.step(answer(wrong), 4).view.current.is_none());
    let result = client.step(answer(current), 5);
    assert!(matches!(
        result.effect,
        Some(PartyEffect::Load {
            position_us: 45_000_000,
            ..
        })
    ));
    assert!(result.local_channel.is_none());
    let closed = client.step(PartyInput::Browse, 6);
    assert_eq!(closed.effect, Some(PartyEffect::Stop));
    assert!(closed.view.current.is_none());
    assert!(matches!(
        closed.outgoing.as_slice(),
        [ClientFrame::Intent {
            intent: Intent::Party {
                request: PartyRequest::Leave { .. }
            },
            ..
        }]
    ));
}

#[test]
fn retained_host_resume_keeps_guest_delivery_and_stale_publishers_cannot_hold_a_channel()
 {
    let mut h = hub();
    let start = pending(&send(&mut h, 1, 11, watch(false), 1));
    approve(&mut h, 1, start, 0, 2);
    send(&mut h, 1, 12, play(11, false, 5_000_000), 3);
    let join = pending(&send(&mut h, 3, 13, watch(false), 4));
    let seat = snapshot(&approve(&mut h, 3, join, 7, 5), 3);
    send(
        &mut h,
        3,
        14,
        PartyRequest::Report {
            room: seat.room,
            revision: seat.revision,
            health: PartyHealth::Ready,
        },
        6,
    );
    let resume = pending(&send(&mut h, 1, 15, play(12, true, 5_000_000), 7));
    let resumed = snapshot(&approve(&mut h, 1, resume, 7, 8), 3);
    assert_eq!(resumed.occurrence(), seat.occurrence());
    assert_eq!(
        resumed.members.iter().find(|m| m.yours).unwrap().health,
        PartyHealth::Ready
    );
    assert_eq!(resumed.timeline.rate_ppm, 1_000_000);
    // Keep the connections healthy past the 15 s transport timeout.
    // Only the native playback report should go stale at 18 s.
    let c0 = 9_000_000;
    for n in 1..=4 {
        h.step(
            Event::Frame {
                link: link(n),
                frame: ClientFrame::Ping { c0, rtt_us: None },
            },
            now(c0),
        );
    }
    assert!(h.channel_screen(device(3)).is_some());
    h.step(Event::Tick, now(18_000_008));
    assert!(h.channel_screen(device(3)).is_none());
    let next = pending(&send(&mut h, 4, 16, watch(false), 18_000_009));
    assert!(matches!(
        *next.lookup,
        PartyLookup::Channel {
            action: ChannelCheck::Tune { alone: false },
            ..
        }
    ));
}

#[test]
fn first_tap_waits_for_negotiation_and_only_legacy_servers_start_locally_without_a_grant()
 {
    let mut client = PartyClient::new(uuid(123));
    let tune = PartyInput::Request {
        request: watch(false),
    };
    let waiting = client.step(tune.clone(), 0);
    assert!(
        waiting.view.joining
            && waiting.outgoing.is_empty()
            && waiting.local_channel.is_none()
    );
    let welcome = |version| PartyInput::Welcome {
        boot: uuid(999),
        version: Some(version),
    };
    let sent = client.step(welcome(CHANNEL_VERSION), 1);
    assert!(sent.view.joining && sent.local_channel.is_none());
    assert!(matches!(
        sent.outgoing.as_slice(),
        [ClientFrame::Intent {
            intent: Intent::Party {
                request: PartyRequest::WatchChannel { .. }
            },
            ..
        }]
    ));
    client.step(PartyInput::Withdraw, 2);
    client.step(PartyInput::Disconnected, 3);
    client.step(tune.clone(), 4);
    let expired = client.step(PartyInput::Tick, 15_000_005);
    assert!(!expired.view.joining && expired.local_channel.is_none());
    assert!(
        client
            .step(welcome(CHANNEL_VERSION), 15_000_006)
            .outgoing
            .iter()
            .all(|frame| !matches!(
                frame,
                ClientFrame::Intent {
                    intent: Intent::Party {
                        request: PartyRequest::WatchChannel { .. }
                    },
                    ..
                }
            ))
    );
    let mut client = PartyClient::new(uuid(124));
    client.step(tune, 0);
    let legacy = client.step(welcome(PARTY_VERSION), 1);
    assert!(!legacy.view.joining && legacy.outgoing.is_empty());
    assert_eq!(legacy.local_channel, Some(uuid(88)));
    assert!(
        client
            .step(welcome(PARTY_VERSION), 2)
            .local_channel
            .is_none()
    );
}

#[test]
fn any_shared_viewer_can_stop_the_group_but_a_follower_can_only_leave() {
    for shared in [true, false] {
        let mut h = hub();
        let first = pending(&send(&mut h, 1, 31, watch(false), 1));
        approve(&mut h, 1, first, u128::from(shared), 2);
        if !shared {
            send(&mut h, 1, 32, play(11, true, 0), 3);
        }
        let second = pending(&send(&mut h, 3, 33, watch(false), 4));
        let seat = snapshot(&approve(&mut h, 3, second, 1, 5), 3);
        assert_eq!(seat.can_stop(), shared);
        let stop = send(
            &mut h,
            3,
            34,
            PartyRequest::Stop {
                room: seat.room,
                revision: seat.revision,
            },
            6,
        );
        if shared {
            assert_eq!(h.party_memberships().count(), 0);
            assert_eq!(
                stop.iter()
                    .filter(|e| matches!(
                        e,
                        Effect::Send {
                            frame: ServerFrame::Party(PartyEvent::Left {
                                reason: None,
                                ..
                            }),
                            ..
                        }
                    ))
                    .count(),
                2
            );
        } else {
            refused(&stop, PartyProblem::HostOnly);
            assert!(h.channel_screen(device(3)).is_some());
        }
    }
}

#[test]
fn disconnected_presenter_can_recover_without_replacing_another_viewer_or_restarting()
 {
    let mut client = PartyClient::new(uuid(102));
    let welcome = |server| PartyInput::Welcome {
        boot: uuid(server),
        version: Some(CHANNEL_VERSION),
    };
    client.step(welcome(999), 1);
    let first = client.step(
        PartyInput::Request {
            request: watch(false),
        },
        2,
    );
    let ClientFrame::Intent { id, .. } = first.outgoing[0] else {
        panic!()
    };
    client.step(
        PartyInput::Received {
            event: PartyEvent::ChannelReady {
                request: id,
                channel: uuid(88),
                publish: true,
                idle: false,
            },
        },
        3,
    );
    let output = sample(55, true, 10_000_000);
    let playing = PartyInput::PublishChannel {
        output: Some(output),
    };
    client.step(playing.clone(), 4);
    client.step(PartyInput::Disconnected, 5);
    let reconnected = client.step(welcome(998), 6);
    assert!(
        reconnected.outgoing.is_empty() && reconnected.local_channel.is_none()
    );
    let resumed = client.step(playing, 7);
    assert!(resumed.local_channel.is_none() && resumed.effect.is_none());
    assert!(matches!(
        &resumed.outgoing[..],
        [ClientFrame::Intent {
            intent: Intent::Party {
                request: PartyRequest::ResumeChannel { .. }
            },
            ..
        }]
    ));
    for racing in [false, true] {
        let mut h = hub();
        let check = pending(&send(
            &mut h,
            1,
            31,
            PartyRequest::ResumeChannel { output },
            8,
        ));
        assert!(
            matches!(*check.lookup,PartyLookup::Channel{action:ChannelCheck::Follow{device:d,..},..} if d==device(1))
        );
        if racing {
            let newcomer = pending(&send(&mut h, 3, 32, watch(false), 9));
            approve(&mut h, 3, newcomer, 0, 10);
            send(&mut h, 3, 33, play(33, false, 6_000_000), 11);
        }
        let restored = approve(&mut h, 1, check, 1, 12);
        assert_eq!(
            racing,
            restored.iter().any(|e| matches!(
                e,
                Effect::Send {
                    frame: ServerFrame::Party(
                        PartyEvent::ChannelDetached { .. }
                    ),
                    ..
                }
            ))
        );
        assert_eq!(h.party_memberships().count(), 0);
        let next = pending(&send(&mut h, 4, 34, watch(false), 13));
        let source = if racing { device(3) } else { device(1) };
        assert!(
            matches!(*next.lookup,PartyLookup::Channel{action:ChannelCheck::Follow{device:d,..},..} if d==source)
        );
    }
}

#[test]
fn solo_presence_is_private_rate_limited_and_tied_to_the_current_request() {
    for version in [CHANNEL_VERSION, PRESENCE_VERSION] {
        let mut client = PartyClient::new(uuid(310));
        let welcome = PartyInput::Welcome {
            boot: uuid(999),
            version: Some(version),
        };
        client.step(welcome.clone(), 0);
        let request = client.step(
            PartyInput::Request {
                request: watch(true),
            },
            1,
        );
        let ClientFrame::Intent { id, .. } = request.outgoing[0] else {
            panic!()
        };
        let reply = |request, channel| PartyInput::Received {
            event: PartyEvent::ChannelReady {
                request,
                channel,
                publish: false,
                idle: true,
            },
        };
        assert!(!client.step(reply(uuid(0), uuid(88)), 2).idle_channel);
        assert!(!client.step(reply(id, uuid(777)), 3).idle_channel);
        let ready = client.step(reply(id, uuid(88)), 4);
        assert_eq!(ready.local_channel, Some(uuid(88)));
        assert_eq!(ready.idle_channel, version == PRESENCE_VERSION);
        assert!(!client.step(reply(id, uuid(88)), 5).idle_channel);
        let paused = |id| PartyInput::PublishChannel {
            output: Some(sample(id, false, 9_000_000)),
        };
        let pulse = |step: PartyStep| {
            assert!(
                step.view.publishing.is_none() && step.view.current.is_none()
            );
            if version == PRESENCE_VERSION {
                assert!(matches!(&step.outgoing[..], [ClientFrame::Intent {
                    intent: Intent::Party { request: PartyRequest::ChannelPulse { channel, launch } }, ..
                }] if *channel == uuid(88) && (*launch == uuid(75) || *launch == uuid(76))));
                let body = serde_json::to_string(&step.outgoing[0]).unwrap();
                assert!(!body.contains("target") && !body.contains("position"));
            } else {
                assert!(step.outgoing.is_empty());
            }
        };
        pulse(client.step(paused(75), 6));
        assert!(client.step(paused(75), 4_000_005).outgoing.is_empty());
        pulse(client.step(paused(75), 4_000_006));
        pulse(client.step(paused(76), 4_000_007));
        client.step(PartyInput::Disconnected, 4_000_008);
        assert!(client.step(paused(76), 9_000_000).outgoing.is_empty());
        client.step(welcome, 9_000_001);
        pulse(client.step(paused(76), 9_000_002));
    }
}

fn grant_channel(
    hub: &mut HubCore,
    check: PartyCheck,
    decision: ChannelGrant,
    us: u64,
) -> Vec<Effect> {
    let mut answer = grant(1).unwrap();
    answer.media = None;
    answer.live = Some(decision);
    hub.step(
        Event::PartyAccess {
            link: link(1),
            check,
            grant: Some(answer),
        },
        now(us),
    )
}

fn presence_hub() -> HubCore {
    let mut h = HubCore::new(uuid(999));
    let mut hello = hello(idle());
    hello.party_version = Some(PRESENCE_VERSION);
    h.step(
        Event::Connect {
            link: link(1),
            key: device(1),
            hello,
        },
        now(0),
    );
    h
}

#[test]
fn reservation_is_neither_permission_to_move_nor_an_idle_decision() {
    let occupied = |stamp| ChannelGrant::Occupied {
        launch: uuid(55),
        stamp,
    };
    for expired in [true, false] {
        let mut h = presence_hub();
        let check = pending(&send(&mut h, 1, 81, watch(false), 1));
        assert!(grant_channel(&mut h, check, occupied(4), 2).is_empty());
        let read = pending(&h.step(Event::Tick, now(1_000_003)));
        assert!(grant_channel(&mut h, read, occupied(4), 1_000_004).is_empty());
        let read = pending(&h.step(Event::Tick, now(2_000_005)));
        let next = if expired {
            ChannelGrant::LocalIdle
        } else {
            occupied(8)
        };
        let reply = grant_channel(&mut h, read, next, 2_000_006);
        assert!(reply.iter().any(
            |e| matches!(e, Effect::Send { frame: ServerFrame::Party(
            PartyEvent::ChannelReady { idle, publish: true, request, .. }), .. }
            if *idle == expired && *request == uuid(81))
        ));
    }
}

#[test]
fn a_returning_presenter_wins_over_a_delayed_idle_read() {
    let mut h = presence_hub();
    let mut hello = hello(idle());
    hello.party_version = Some(PRESENCE_VERSION);
    h.step(
        Event::Connect {
            link: link(2),
            key: device(2),
            hello,
        },
        now(0),
    );
    let attempt = pending(&send(&mut h, 1, 80, watch(false), 1));
    grant_channel(
        &mut h,
        attempt,
        ChannelGrant::Occupied {
            launch: uuid(32),
            stamp: 1,
        },
        2,
    );
    let checking = pending(&h.step(Event::Tick, now(1_000_003)));
    let resume = pending(&send(&mut h, 2, 81, watch(false), 1_000_004));
    approve(&mut h, 2, resume, 0, 1_000_005);
    send(&mut h, 2, 82, play(32, true, 4_000_000), 1_000_006);
    let effects =
        grant_channel(&mut h, checking, ChannelGrant::LocalIdle, 1_000_007);
    assert!(!effects.iter().any(|e| matches!(
        e,
        Effect::Send {
            frame: ServerFrame::Party(PartyEvent::ChannelReady { .. }),
            ..
        }
    )));
    let fresh = pending(&effects);
    assert!(
        matches!(*fresh.lookup, PartyLookup::Channel { action: ChannelCheck::Follow { device: d, launch, .. }, .. }
        if d == device(2) && launch == uuid(32))
    );
    let guest = snapshot(&approve(&mut h, 1, fresh, 1, 1_000_008), 1);
    assert!(!guest.host() && !guest.can_control() && guest.code.is_none());
}

#[test]
fn slow_first_frame_joins_the_waiting_phone_or_rechecks_an_abandoned_opening() {
    for abandoned in [true, false] {
        let mut h = presence_hub();
        let mut hello = hello(idle());
        hello.party_version = Some(PRESENCE_VERSION);
        h.step(
            Event::Connect {
                link: link(2),
                key: device(2),
                hello,
            },
            now(0),
        );
        let first = pending(&send(&mut h, 1, 81, watch(false), 1));
        grant_channel(&mut h, first, ChannelGrant::LocalIdle, 2);
        send(&mut h, 2, 82, watch(false), 3);
        // Keep both links up past the ordinary 10s access and 18s output
        // deadlines. No local start is granted while the TV is opening.
        for c0 in [9_000_000, 18_000_000, 27_000_000, 36_000_000] {
            for n in [1, 2] {
                let events = h.step(
                    Event::Frame {
                        link: link(n),
                        frame: ClientFrame::Ping { c0, rtt_us: None },
                    },
                    now(c0),
                );
                assert!(!events.iter().any(|e| matches!(
                    e,
                    Effect::CheckParty { .. }
                        | Effect::Send {
                            frame: ServerFrame::Party(_),
                            ..
                        }
                )));
            }
        }
        if abandoned {
            let check = pending(&h.step(Event::Tick, now(45_000_004)));
            assert!(matches!(
                *check.lookup,
                PartyLookup::Channel {
                    action: ChannelCheck::Tune { alone: false },
                    ..
                }
            ));
            let retry = approve(&mut h, 2, check, 0, 45_000_005);
            assert!(retry.iter().any(|e| matches!(e, Effect::Send { link: screen, frame: ServerFrame::Party(
                PartyEvent::ChannelReady { request, .. }) } if *screen == link(2) && *request == uuid(82))));
        } else {
            let check = pending(&send(
                &mut h,
                1,
                83,
                play(99, false, 22_000_000),
                44_000_000,
            ));
            let phone = snapshot(&approve(&mut h, 2, check, 1, 44_000_001), 2);
            assert!(!phone.host() && !phone.can_control());
            assert_eq!(phone.timeline.position_at(44_000_002), 22_000_000);
        }
    }
}

#[test]
fn cancelled_or_legacy_admission_never_gets_a_delayed_idle_start() {
    let mut h = presence_hub();
    let check = pending(&send(&mut h, 1, 81, watch(false), 1));
    grant_channel(
        &mut h,
        check,
        ChannelGrant::Occupied {
            launch: uuid(55),
            stamp: 1,
        },
        2,
    );
    let read = pending(&h.step(Event::Tick, now(1_000_003)));
    send(
        &mut h,
        1,
        82,
        PartyRequest::Cancel {
            admission: uuid(81),
        },
        1_000_004,
    );
    assert!(
        grant_channel(&mut h, read, ChannelGrant::LocalIdle, 1_000_005)
            .is_empty()
    );
    let mut old = hub();
    let check = pending(&send(&mut old, 1, 81, watch(false), 1));
    let reply = grant_channel(&mut old, check, ChannelGrant::LocalIdle, 2);
    assert!(reply.iter().any(|e| matches!(
        e,
        Effect::Send {
            frame: ServerFrame::Party(PartyEvent::ChannelReady {
                idle: false,
                ..
            }),
            ..
        }
    )));
}

fn playlist_grant(
    h: &mut HubCore,
    n: u128,
    check: PartyCheck,
    occ: u128,
    entry: u128,
    shared: bool,
    at: u64,
) -> Vec<Effect> {
    listening_grant(h, n, check, occ, entry, shared, at, false)
}
fn listening_grant(
    h: &mut HubCore,
    n: u128,
    check: PartyCheck,
    occ: u128,
    entry: u128,
    shared: bool,
    at: u64,
    personal_queue: bool,
) -> Vec<Effect> {
    let mut answer = grant(n).unwrap();
    let mut media = answer.media.take().unwrap();
    media.episode = false;
    let music = PlaylistLink {
        personal_queue,
        library: uuid(801),
        entry: uuid(entry),
        rendition: uuid(802),
        individual: !shared,
        record_listens: false,
    };
    let live = LiveChannel {
        link: ChannelLink {
            playlist: Some(music),
            next_turn: false,
            channel: uuid(88),
            previous: occ > 1,
            next: true,
        },
        title: Text::new("Music").unwrap(),
        occurrence: uuid(occ),
        record_history: false,
        authority: ChannelAuthority::Playlist,
    };
    answer.live = Some(ChannelGrant::Programme {
        live: Box::new(live),
        media,
        position_us: 7_000_000,
    });
    h.step(
        Event::PartyAccess {
            link: link(n),
            check,
            grant: Some(answer),
        },
        now(at),
    )
}

#[test]
fn playlist_join_preserves_the_current_track_and_pick_is_a_separate_checked_action()
 {
    for shared in [false, true] {
        let mut h = versioned_hub(LISTENING_VERSION);
        let first = pending(&send(&mut h, 1, 31, watch(false), 1));
        let host =
            snapshot(&playlist_grant(&mut h, 1, first, 1, 901, shared, 2), 1);
        assert!(
            host.code.is_none()
                && host.host()
                && host.can_control()
                && host.can_stop()
        );
        assert_eq!(host.shared, shared);
        let check = pending(&send(&mut h, 3, 32, watch(false), 3));
        assert!(
            matches!(*check.lookup,PartyLookup::Channel{action:ChannelCheck::Current{occurrence},..} if occurrence==uuid(1))
        );
        let admitted = playlist_grant(&mut h, 3, check, 1, 901, shared, 4);
        let guest = snapshot(&admitted, 3);
        assert_eq!(guest.timeline, host.timeline);
        assert_eq!(guest.can_control(), shared);
        assert_eq!(guest.can_stop(), shared);
        assert!(live_channel_command(&host, LiveNavigation::Next).is_some());
        assert!(
            live_channel_command(&host, LiveNavigation::NextTurn).is_none()
        );
        assert_eq!(
            live_channel_command(&guest, LiveNavigation::Next).is_some(),
            shared
        );
        assert_eq!(guest.live().unwrap().playlist.unwrap().entry, uuid(901));
        assert!(h.channel_screen(device(1)).unwrap().checkpoint);
        let seat = h.channel_screen(device(3)).unwrap();
        assert!(seat.playlist && !seat.record_history && !seat.checkpoint);
        let browse = PartyRequest::Find {
            room: guest.room,
            catalog: PartyCatalog::Playlist {
                channel: uuid(88),
                occurrence: uuid(1),
            },
            offset: u32::MAX,
        };
        let check = pending(&send(&mut h, 3, 33, browse, 5));
        assert!(matches!(
            *check.lookup,
            PartyLookup::Catalog {
                catalog: PartyCatalog::Playlist { .. },
                ..
            }
        ));
        let command = |revision| PartyRequest::PlaylistPick {
            room: guest.room,
            revision,
            occurrence: uuid(1),
            entry: uuid(902),
        };
        if !shared {
            refused(
                &send(&mut h, 3, 34, command(guest.revision), 6),
                PartyProblem::HostOnly,
            );
        }
        let who = if shared { 3 } else { 1 };
        let stale = send(&mut h, who, 35, command(guest.revision + 1), 7);
        assert!(!stale.iter().any(|e| matches!(e, Effect::CheckParty { .. })));
        let checked =
            pending(&send(&mut h, who, 36, command(guest.revision), 8));
        assert!(matches!(*checked.lookup,PartyLookup::Channel{
            action:ChannelCheck::Pick{entry,occurrence},ref viewers,..
        } if entry==uuid(902) && occurrence==uuid(1) && viewers.len()==2));
        let busy = send(&mut h, who, 37, command(guest.revision), 9);
        assert!(!busy.iter().any(|e| matches!(e, Effect::CheckParty { .. })));
        let changed = playlist_grant(&mut h, who, checked, 2, 902, shared, 10);
        for screen in [1, 3] {
            let after = snapshot(&changed, screen);
            assert_eq!(after.occurrence(), Some(uuid(2)));
            assert_eq!(after.target(), guest.target());
            assert_eq!(
                after.live().unwrap().playlist.unwrap().entry,
                uuid(902)
            );
        }
        let repeated = send(&mut h, who, 38, command(guest.revision), 11);
        assert!(
            !repeated
                .iter()
                .any(|e| matches!(e, Effect::CheckParty { .. }))
        );
        send(&mut h, 1, 39, PartyRequest::Leave { room: guest.room }, 12);
        assert_eq!(h.party_memberships().count(), usize::from(shared));
        if shared {
            assert!(h.channel_screen(device(3)).unwrap().checkpoint);
        }
        h.step(
            Event::ChannelChanged {
                channel: uuid(88),
                shared,
                audience: Some(vec![]),
            },
            now(13),
        );
        assert_eq!(h.party_memberships().count(), 0);
    }
}

#[test]
fn playlist_device_routes_verify_the_destination_before_the_first_listener_moves()
 {
    use ferrex_remote_core::devices::*;
    fn roster(effects: &[Effect]) -> Vec<Device> {
        effects
            .iter()
            .rev()
            .find_map(|e| match e {
                Effect::Roster { link: to, roster } if *to == link(1) => {
                    Some(roster.devices.iter().cloned().collect())
                }
                _ => None,
            })
            .expect("account roster")
    }
    let ready = |s: &PartySnapshot| PartyRequest::Report {
        room: s.room,
        revision: s.revision,
        health: PartyHealth::Ready,
    };
    for add in [false, true] {
        let mut h = versioned_hub(LISTENING_VERSION);
        let first = pending(&send(&mut h, 1, 51, watch(false), 1));
        let host =
            snapshot(&playlist_grant(&mut h, 1, first, 1, 901, false, 2), 1);
        let playing = snapshot(&send(&mut h, 1, 52, ready(&host), 3), 1);
        let paused =
            send(&mut h, 1, 53, control(playing.revision, Action::Pause), 4);
        let frozen = snapshot(&paused, 1);
        assert_eq!(frozen.timeline.rate_ppm, 0);
        let targets = roster(&paused);
        assert!(
            targets
                .iter()
                .all(|d| d.key.account_id == device(1).account_id)
        );
        let get = |n| targets.iter().find(|d| d.key == device(n)).unwrap();
        let source = get(1);
        assert_eq!(source.group().unwrap().required_version, LISTENING_VERSION);
        let choices = device_controls(device(1), Some(source), get(2), false);
        let mut obsolete = get(2).clone();
        obsolete.routing.as_mut().unwrap().version = PRIVATE_CHANNEL_VERSION;
        assert!(
            device_controls(device(1), Some(source), &obsolete, false)
                .add
                .is_none()
        );
        let route = if add { choices.add } else { choices.move_group }.unwrap();
        let forged = DeviceRoute {
            to: device(3),
            ..route
        };
        refused(
            &send(&mut h, 1, 54, PartyRequest::Route { route: forged }, 5),
            PartyProblem::Changed,
        );
        let offered = send(&mut h, 1, 55, PartyRequest::Route { route }, 6);
        let prompt=offered.iter().find_map(|e|match e{
            Effect::Send{link:to,frame:ServerFrame::Party(PartyEvent::PrepareDevice{prompt})}
                if *to==link(2)=>Some(*prompt),_=>None
        }).unwrap();
        assert!(!prompt.hosting);
        let mut client = PartyClient::new(uuid(8123));
        let welcome = client.step(
            PartyInput::Welcome {
                boot: uuid(999),
                version: Some(LISTENING_VERSION),
            },
            0,
        );
        assert!(welcome.view.channels);
        let accept = client.step(
            PartyInput::Prepare {
                prompt,
                accepting: true,
                occupied: false,
                session: None,
                start: None,
            },
            7,
        );
        let check = pending(&h.step(
            Event::Frame {
                link: link(2),
                frame: accept.outgoing.into_iter().next().unwrap(),
            },
            now(8),
        ));
        assert!(
            matches!(*check.lookup,PartyLookup::Channel{action:ChannelCheck::Current{occurrence},..} if occurrence==uuid(1))
        );
        let admitted = playlist_grant(&mut h, 2, check, 1, 901, false, 9);
        let new = snapshot(&admitted, 2);
        assert_eq!(new.timeline, frozen.timeline);
        assert!(!new.host());
        let event=admitted.iter().find_map(|e|match e{
            Effect::Send{link:to,frame:ServerFrame::Party(event @ PartyEvent::Joined{..})}
                if *to==link(2)=>Some(event.clone()),_=>None
        }).unwrap();
        let received = client.step(PartyInput::Received { event }, 10);
        assert!(
            matches!(received.effect,Some(PartyEffect::Load{position_us,..}) if position_us==frozen.timeline.position_us)
        );
        assert!(h.channel_screen(device(1)).unwrap().checkpoint);
        let finished = send(&mut h, 2, 56, ready(&new), 11);
        let removed = if add {
            let both = roster(&finished);
            let one = both.iter().find(|d| d.key == device(1)).unwrap();
            let two = both.iter().find(|d| d.key == device(2)).unwrap();
            assert!(!h.channel_screen(device(2)).unwrap().checkpoint);
            let route = device_controls(device(2), Some(two), one, false)
                .remove
                .unwrap();
            send(&mut h, 2, 57, PartyRequest::Route { route }, 12)
        } else {
            finished
        };
        assert!(removed.iter().any(
            |e| matches!(e,Effect::Send{link:to,frame:ServerFrame::Party(
            PartyEvent::ReleaseDevice{stop:true,..})} if *to==link(1))
        ));
        assert!(h.channel_screen(device(1)).is_none());
        assert!(h.channel_screen(device(2)).unwrap().checkpoint);
        let replacement = snapshot(&removed, 2);
        assert!(replacement.host() && replacement.can_control());
        assert_eq!(replacement.timeline, frozen.timeline);
        assert_eq!(replacement.occurrence(), frozen.occurrence());
    }
}

#[test]
fn playlist_queue_starts_paused_at_the_native_clock_and_rejects_unrelated_outputs()
 {
    let request = |playing| PartyRequest::PlayQueue {
        station: uuid(88),
        position_us: 24_500_000,
        playing,
    };
    for playing in [false, true] {
        let mut h = versioned_hub(LISTENING_VERSION);
        // Native catalog playback advertises an opaque rendering even
        // while the saved queue is ready. Its item must stay private.
        let mut renderer = idle();
        let mut local = session(
            711,
            if playing {
                Rendering::Playing
            } else {
                Rendering::Paused
            },
        );
        local.control_only = true;
        local.item.kind = Kind::Audio;
        renderer.session = Some(local);
        h.step(
            Event::Frame {
                link: link(1),
                frame: ClientFrame::State(renderer),
            },
            now(1),
        );
        refused(
            &send(&mut h, 1, 91, watch(false), 2),
            PartyProblem::Unavailable,
        );
        let mut client = PartyClient::new(uuid(8931));
        let welcome = |version| PartyInput::Welcome {
            boot: uuid(999),
            version: Some(version),
        };
        client.step(welcome(PRESENCE_VERSION), 0);
        let old = client.step(
            PartyInput::Request {
                request: request(playing),
            },
            1,
        );
        assert!(old.outgoing.is_empty());
        client.step(welcome(LISTENING_VERSION), 2);
        let asked = client.step(
            PartyInput::Request {
                request: request(playing),
            },
            3,
        );
        let check = pending(&h.step(
            Event::Frame {
                link: link(1),
                frame: asked.outgoing.into_iter().next().unwrap(),
            },
            now(4),
        ));
        let opened = listening_grant(&mut h, 1, check, 91, 801, false, 5, true);
        let host = snapshot(&opened, 1);
        assert_eq!(host.timeline.position_us, 24_500_000);
        assert_eq!(host.timeline.rate_ppm, 0);
        let event=opened.iter().find_map(|e|match e{
            Effect::Send{frame:ServerFrame::Party(event @ PartyEvent::Joined{..}),..}=>Some(event.clone()),
            _=>None
        }).unwrap();
        let installed = client.step(PartyInput::Received { event }, 6);
        assert!(matches!(
            installed.effect,
            Some(PartyEffect::Load {
                position_us: 24_500_000,
                ..
            })
        ));
        let ready = send(
            &mut h,
            1,
            66,
            PartyRequest::Report {
                room: host.room,
                revision: host.revision,
                health: PartyHealth::Ready,
            },
            7,
        );
        let ready = snapshot(&ready, 1);
        assert_eq!(
            ready.timeline.rate_ppm,
            if playing { 1_000_000 } else { 0 }
        );
        assert_eq!(ready.timeline.position_us, 24_500_000);
        let check = pending(&send(&mut h, 2, 67, watch(false), 8));
        let other = snapshot(
            &listening_grant(&mut h, 2, check, 91, 801, false, 9, true),
            2,
        );
        assert_eq!(other.occurrence(), ready.occurrence());
        assert_eq!(other.timeline.rate_ppm, ready.timeline.rate_ppm);
        assert!(other.timeline.position_us >= ready.timeline.position_us);
        // Resume only the room which already owns this device and
        // require a fresh authorization for it.
        refused(
            &send(&mut h, 1, 92, PartyRequest::Resume { room: uuid(404) }, 10),
            PartyProblem::Unavailable,
        );
        pending(&send(
            &mut h,
            1,
            93,
            PartyRequest::Resume { room: host.room },
            11,
        ));
    }
    let mut h = versioned_hub(LISTENING_VERSION);
    let check = pending(&send(&mut h, 1, 40, request(true), 1));
    refused(
        &playlist_grant(&mut h, 1, check, 1, 901, false, 2),
        PartyProblem::Unavailable,
    );
    assert_eq!(h.party_memberships().count(), 0);
}

#[test]
fn playlist_admission_requires_more_than_private_channel_support() {
    for version in [
        CHANNEL_VERSION,
        PRESENCE_VERSION,
        PRIVATE_CHANNEL_VERSION,
        LISTENING_VERSION,
    ] {
        let mut h = versioned_hub(version);
        let check = pending(&send(&mut h, 1, 81, watch(false), 1));
        let PartyLookup::Channel {
            listening,
            private_run,
            ..
        } = *check.lookup
        else {
            panic!()
        };
        assert_eq!(listening, version >= LISTENING_VERSION);
        assert_eq!(private_run.is_some(), version >= PRIVATE_CHANNEL_VERSION);
        let joined = playlist_grant(&mut h, 1, check, 1, 901, true, 2);
        if listening {
            assert!(snapshot(&joined, 1).live().unwrap().playlist.is_some());
        } else {
            refused(&joined, PartyProblem::Unavailable);
            assert_eq!(h.party_memberships().count(), 0);
        }
    }
}

#[test]
fn playlist_first_devices_tap_waits_for_handshake_or_cancellation() {
    let admission = PartyInput::Request {
        request: PartyRequest::PlayQueue {
            station: uuid(88),
            position_us: 630_000,
            playing: false,
        },
    };
    let welcome = |version| PartyInput::Welcome {
        boot: uuid(888),
        version: Some(version),
    };
    for version in [
        PARTY_VERSION,
        PRESENCE_VERSION,
        PRIVATE_CHANNEL_VERSION,
        LISTENING_VERSION,
    ] {
        let mut client = PartyClient::new(uuid(9081));
        let pending = client.step(admission.clone(), 0);
        assert!(
            pending.view.joining
                && pending.outgoing.is_empty()
                && pending.local_channel.is_none()
        );
        let ready = client.step(welcome(version), 1);
        assert!(ready.local_channel.is_none());
        if version == LISTENING_VERSION {
            assert!(ready.view.joining);
            assert!(matches!(
                ready.outgoing.as_slice(),
                [ClientFrame::Intent {
                    intent: Intent::Party {
                        request: PartyRequest::PlayQueue {
                            position_us: 630_000,
                            playing: false,
                            ..
                        }
                    },
                    ..
                }]
            ));
            client.step(PartyInput::Disconnected, 2);
            let downgrade = client.step(welcome(PRESENCE_VERSION), 3);
            assert!(downgrade.outgoing.is_empty() && !downgrade.view.joining);
        } else {
            assert!(ready.outgoing.is_empty() && !ready.view.joining);
            assert_eq!(ready.view.problem, Some(PartyProblem::Unavailable));
        }
    }
    for input in [PartyInput::Withdraw, PartyInput::Tick] {
        let mut client = PartyClient::new(uuid(9082));
        let time = if matches!(input, PartyInput::Withdraw) {
            1
        } else {
            15_000_001
        };
        client.step(admission.clone(), 0);
        let cancelled = client.step(input, time);
        assert!(!cancelled.view.joining);
        let next = client.step(welcome(LISTENING_VERSION), time + 1);
        assert!(next.local_channel.is_none() && next.outgoing.is_empty());
    }
}

#[test]
fn playlist_playing_queue_survives_a_cold_connect_without_seeking_back() {
    let mut client = PartyClient::new(uuid(9102));
    let welcome = || PartyInput::Welcome {
        boot: uuid(888),
        version: Some(LISTENING_VERSION),
    };
    let started = 1_000_000;
    let current = client.step(
        PartyInput::Request {
            request: PartyRequest::PlayQueue {
                station: uuid(88),
                position_us: 2_350_000,
                playing: true,
            },
        },
        started,
    );
    assert!(current.view.joining && current.outgoing.is_empty());
    let sent = client.step(welcome(), started + 7_000_000);
    let [
        ClientFrame::Intent {
            intent:
                Intent::Party {
                    request:
                        PartyRequest::PlayQueue {
                            position_us: at,
                            playing: true,
                            ..
                        },
                },
            ..
        },
    ] = sent.outgoing.as_slice()
    else {
        panic!("missing admission")
    };
    assert_eq!(*at, 9_350_000);
    assert!(remote_queue_start_matches(*at, 9_400_000, true));
    assert!(remote_queue_start_matches(*at, 9_351_000, false));
    assert!(!remote_queue_start_matches(*at, 2_350_000, true));
    assert!(!remote_queue_start_matches(*at, 10_300_000, false));
    client.step(PartyInput::Disconnected, started + 7_200_000);
    let retry = client.step(welcome(), started + 7_400_000);
    assert_eq!(sent.outgoing, retry.outgoing);
}
