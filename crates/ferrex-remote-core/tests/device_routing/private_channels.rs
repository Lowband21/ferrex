//! Exercise the same roster and routing harness as ordinary videos. A
//! simulated content grant never supplies a channel ticket or host command.
use super::*;
use uuid::Uuid;

fn snapshot(effects: &[Effect], n: u128) -> PartySnapshot {
    events(effects, n)
        .into_iter()
        .rev()
        .find_map(|e| match e {
            PartyEvent::Changed { snapshot }
            | PartyEvent::Joined { snapshot, .. } => Some(snapshot),
            _ => None,
        })
        .expect("the screen received the current programme")
}

fn watch() -> PartyRequest {
    PartyRequest::WatchChannel {
        channel: uuid(1010),
        alone: false,
    }
}

fn report(
    w: &mut World,
    n: u128,
    s: &PartySnapshot,
    health: PartyHealth,
) -> Vec<Effect> {
    w.send(
        n,
        w.us as u128,
        PartyRequest::Report {
            room: s.room,
            revision: s.revision,
            health,
        },
    )
}

fn private() -> (World, Vec<Effect>) {
    let mut w = World::new();
    for n in [1, 2, 3, 4, 10] {
        w.connect(n, idle(), party_protocol());
    }
    w.connect(5, idle(), PRESENCE_VERSION);
    let request = w.send(1, 10, watch());
    let seats = w.access(1, &request);
    let first = snapshot(&seats, 1);
    assert!(first.host() && first.can_control() && first.code.is_none());
    assert_eq!(first.live().unwrap().channel, uuid(1010));
    let playing = report(&mut w, 1, &first, PartyHealth::Ready);
    (w, playing)
}

#[test]
fn add_via_the_real_destination_client_then_move_and_remove_the_host() {
    let (mut w, playing) = private();
    let first = snapshot(&playing, 1);
    let actions = choices(&playing, 1, 1, 2);
    assert!(actions.move_group.is_some() && actions.transfer.is_none());
    let route = actions.add.unwrap();
    assert!(
        matches!(route.source,DeviceSource::Group {room,occurrence:Some(play),..} if room==first.room && play==uuid(777))
    );
    let offer = w.send(1, 20, PartyRequest::Route { route });
    let mut client = PartyClient::new(uuid(505));
    client.step(
        PartyInput::Welcome {
            boot: uuid(999),
            version: Some(party_protocol()),
        },
        0,
    );
    let accepting = client.step(
        PartyInput::Prepare {
            prompt: prompt(&offer, 2),
            accepting: true,
            occupied: false,
            session: None,
            start: None,
        },
        1,
    );
    let admission = w.event(Event::Frame {
        link: link(2),
        frame: accepting.outgoing[0].clone(),
    });
    assert!(admission.iter().any(|e|matches!(e,Effect::CheckParty{check,..}
        if matches!(*check.lookup,PartyLookup::Channel{private_run:Some(r),
            action:ChannelCheck::Current{occurrence},..} if r==first.room && occurrence==uuid(777)))));
    let seats = w.access(2, &admission);
    let joined = events(&seats, 2)
        .into_iter()
        .find(|event| matches!(event, PartyEvent::Joined { .. }))
        .unwrap();
    let loaded = client.step(PartyInput::Received { event: joined }, 2);
    assert!(matches!(loaded.effect, Some(PartyEffect::Load { .. })));
    let second = loaded.view.current.unwrap();
    assert!(!second.host() && second.can_control() && second.can_stop());
    assert_eq!(second.occurrence(), first.occurrence());
    let synced = report(&mut w, 2, &second, PartyHealth::Ready);
    assert!(events(&synced, 1).contains(&PartyEvent::Routed {
        request: uuid(20),
        room: Some(first.room)
    }));
    let paused = w.send(
        2,
        21,
        PartyRequest::Control {
            room: first.room,
            revision: second.revision,
            action: Action::Pause,
        },
    );
    let held = snapshot(&paused, 1);
    assert_eq!(held.timeline.rate_ppm, 0);
    let route = choices(&paused, 2, 1, 3).move_group.unwrap();
    let offer = w.send(2, 22, PartyRequest::Route { route });
    let seats = w.answer(3, &offer, false);
    let third = snapshot(&seats, 3);
    assert_eq!(third.timeline.position_us, held.timeline.position_us);
    let loading = report(&mut w, 3, &third, PartyHealth::Buffering);
    assert!(
        !events(&loading, 1)
            .iter()
            .any(|e| matches!(e, PartyEvent::ReleaseDevice { .. }))
    );
    let moved = report(&mut w, 3, &third, PartyHealth::BestEffort);
    assert!(
        events(&moved, 1)
            .iter()
            .any(|e| matches!(e, PartyEvent::ReleaseDevice { stop: true, .. }))
    );
    let host = snapshot(&moved, 3);
    assert!(host.host());
    assert_eq!(host.members.len(), 2);
    assert!(w.hub.channel_screen(key(3)).unwrap().checkpoint);
    let resumed = w.send(
        2,
        23,
        PartyRequest::Control {
            room: first.room,
            revision: host.revision,
            action: Action::Play,
        },
    );
    let route = choices(&resumed, 2, 2, 3).remove.unwrap();
    let left = w.send(2, 24, PartyRequest::Route { route });
    let last = snapshot(&left, 2);
    assert!(last.host() && last.can_control());
    assert_eq!(last.timeline.rate_ppm, 1_000_000);
    assert_eq!(last.occurrence(), first.occurrence());
    assert_eq!(last.members.len(), 1);
    assert!(w.hub.channel_screen(key(2)).unwrap().checkpoint);
    assert!(choices(&left, 2, 2, 4).add.is_some());
    assert!(choices(&left, 2, 2, 2).remove.is_none());
    assert!(
        events(&w.send(2, 25, PartyRequest::Route { route }), 2)
            .iter()
            .any(|e| matches!(e, PartyEvent::Refused { .. }))
    );
}

#[test]
fn play_and_add_share_the_same_seat_and_authority_boundary() {
    let (mut w, playing) = private();
    let initial = snapshot(&playing, 1);
    assert!(live_channel_command(&initial, LiveNavigation::NextTurn).is_none());
    let skip = PartyRequest::NextTurn {
        room: initial.room,
        occurrence: initial.occurrence().unwrap(),
        revision: initial.revision,
    };
    let rejected = w.send(1, 28, skip);
    assert!(
        events(&rejected, 1)
            .iter()
            .any(|e| matches!(e, PartyEvent::Refused { .. }))
    );
    assert!(
        !rejected
            .iter()
            .any(|e| matches!(e, Effect::CheckParty { .. }))
    );
    let legacy = choices(&playing, 1, 1, 5);
    assert!(legacy.add.is_none() && legacy.move_group.is_none());
    let route = choices(&playing, 1, 1, 2).add.unwrap();
    for to in [5, 10] {
        let forged = DeviceRoute {
            to: key(to),
            ..route
        };
        let refused = w.send(1, 30 + to, PartyRequest::Route { route: forged });
        assert!(
            events(&refused, 1)
                .iter()
                .any(|e| matches!(e, PartyEvent::Refused { .. }))
        );
        assert!(events(&refused, to).is_empty());
    }
    let bypass = w.send(2, 50, PartyRequest::JoinOwn { room: initial.room });
    assert!(
        events(&bypass, 2)
            .iter()
            .any(|e| matches!(e, PartyEvent::Refused { .. }))
    );
    let request = w.send(2, 51, watch());
    let seats = w.access(2, &request);
    let joined = snapshot(&seats, 2);
    assert_eq!(joined.room, initial.room);
    assert!(joined.can_control());
    assert!(choices(&seats, 2, 2, 1).remove.is_some());
    assert!(choices(&seats, 2, 2, 3).move_group.is_some());
    report(&mut w, 2, &joined, PartyHealth::Ready);
    let left = w.send(1, 52, PartyRequest::Leave { room: initial.room });
    let successor = snapshot(&left, 2);
    assert!(successor.host());
    assert_eq!(successor.timeline.rate_ppm, 1_000_000);
    assert_eq!(successor.occurrence(), initial.occurrence());
    let writer = w.hub.channel_screen(key(2)).unwrap();
    assert!(writer.checkpoint && !writer.shared && !writer.record_history);
}

#[test]
fn an_unreachable_host_cannot_strand_the_remaining_screen() {
    let (mut w, _) = private();
    let request = w.send(2, 60, watch());
    let seats = w.access(2, &request);
    let joined = snapshot(&seats, 2);
    report(&mut w, 2, &joined, PartyHealth::Ready);
    w.event(Event::Lost { link: link(1) });
    assert!(w.hub.channel_screen(key(2)).unwrap().checkpoint);
    let mut latest = None;
    for _ in 0..32 {
        w.us += 1_000_000;
        let effects = w.event(Event::Frame {
            link: link(2),
            frame: ClientFrame::Ping {
                c0: w.us,
                rtt_us: None,
            },
        });
        for event in events(&effects, 2) {
            if let PartyEvent::Changed { snapshot } = event {
                latest = Some(snapshot);
            }
        }
    }
    let remaining = latest.unwrap();
    assert!(remaining.host() && remaining.can_control());
    assert_eq!(remaining.members.len(), 1);
    assert_eq!(remaining.occurrence(), joined.occurrence());
    assert_eq!(remaining.timeline.rate_ppm, 1_000_000);
}

#[test]
fn only_concurrent_tunes_on_one_account_share_a_private_reservation() {
    fn reservation(effects: &[Effect]) -> Uuid {
        effects
            .iter()
            .find_map(|e| {
                if let Effect::CheckParty { check, .. } = e
                    && let PartyLookup::Channel { private_run, .. } =
                        *check.lookup
                {
                    private_run
                } else {
                    None
                }
            })
            .unwrap()
    }
    let mut w = World::new();
    for n in [1, 2, 3, 10] {
        w.connect(n, idle(), party_protocol());
    }
    let first = w.send(1, 200, watch());
    let play = reservation(&first);
    assert_eq!(reservation(&w.send(2, 201, watch())), play);
    let another = PartyRequest::WatchChannel {
        channel: uuid(2020),
        alone: false,
    };
    assert_eq!(reservation(&w.send(3, 202, another)), play);
    assert_ne!(reservation(&w.send(10, 203, watch())), play);
}

// The shape of the route differs for a standalone episode, but its device
// menu and a private channel should offer the same choices at each step.
#[test]
fn private_and_ordinary_playback_offer_the_same_screen_actions() {
    fn actions(row: DeviceControls) -> [bool; 4] {
        [
            row.active,
            row.add.is_some(),
            row.remove.is_some(),
            row.move_group.is_some() || row.transfer.is_some(),
        ]
    }
    let mut player = World::new();
    let single = player.playing();
    let (mut channel, first) = private();
    for controller in 1..=3 {
        for target in 1..=3 {
            assert_eq!(
                actions(choices(&single, controller, 1, target)),
                actions(choices(&first, controller, 1, target)),
                "one screen, controller {controller}, target {target}"
            );
        }
    }
    let group = World::new().add();
    let add = choices(&first, 3, 1, 2).add.unwrap();
    let prompt = channel.send(3, 220, PartyRequest::Route { route: add });
    let joined = channel.answer(2, &prompt, false);
    let second = snapshot(&joined, 2);
    let both = report(&mut channel, 2, &second, PartyHealth::Ready);
    for controller in 1..=3 {
        for source in 1..=2 {
            for target in 1..=3 {
                assert_eq!(
                    actions(choices(&group, controller, source, target)),
                    actions(choices(&both, controller, source, target)),
                    "two screens, controller {controller}, source {source}, target {target}"
                );
            }
        }
    }
}

#[test]
fn a_title_change_survives_the_reporting_screen_disconnecting() {
    fn check(effects: &[Effect], n: u128) -> PartyCheck {
        effects
            .iter()
            .find_map(|e| match e {
                Effect::CheckParty { link: l, check } if *l == link(n) => {
                    Some(check.clone())
                }
                _ => None,
            })
            .expect("remaining screen takes over the pending step")
    }
    let (mut w, _) = private();
    let tuning = w.send(2, 230, watch());
    let seats = w.access(2, &tuning);
    let joined = snapshot(&seats, 2);
    report(&mut w, 2, &joined, PartyHealth::Ready);
    let request = live_channel_command(&joined, LiveNavigation::Next).unwrap();
    let first = check(&w.send(1, 231, request), 1);
    let reassigned = check(&w.event(Event::Lost { link: link(1) }), 2);
    assert_ne!(first.id, reassigned.id);
    assert!(matches!(*reassigned.lookup, PartyLookup::Channel {
        action: ChannelCheck::Step { occurrence, step: LiveNavigation::Next }, private_run: Some(run), ..
    } if Some(occurrence) == joined.occurrence() && run == joined.room));
    let stale = w.event(Event::PartyAccess {
        link: link(1),
        check: first,
        grant: None,
    });
    assert!(
        !events(&stale, 2)
            .iter()
            .any(|e| matches!(e, PartyEvent::Left { .. }))
    );
    let mut reply = grant(2);
    reply.live = Some(ChannelGrant::Programme {
        live: Box::new(LiveChannel {
            link: joined.live().unwrap(),
            authority: ChannelAuthority::Private {
                account: key(2).account_id,
            },
            title: Text::new("Weekend").unwrap(),
            occurrence: uuid(778),
            record_history: false,
        }),
        media: reply.media.take().unwrap(),
        position_us: 0,
    });
    let installed = w.event(Event::PartyAccess {
        link: link(2),
        check: reassigned,
        grant: Some(Box::new(reply)),
    });
    assert_eq!(snapshot(&installed, 2).occurrence(), Some(uuid(778)));
}
