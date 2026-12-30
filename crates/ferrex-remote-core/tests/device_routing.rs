#[path = "device_routing/private_channels.rs"]
mod private_channels;
mod sim;

use ferrex_remote_core::{
    devices::*, hub::*, party::*, party_client::*, wire::*,
};
use sim::*;

fn key(n: u128) -> DeviceKey {
    DeviceKey {
        account_id: uuid(if n < 10 { 100 } else { 200 }),
        client_device_id: uuid(n),
    }
}

struct World {
    hub: HubCore,
    us: u64,
}

impl World {
    fn new() -> Self {
        Self {
            hub: HubCore::new(uuid(999)),
            us: 0,
        }
    }

    fn event(&mut self, event: Event) -> Vec<Effect> {
        self.us += 1000;
        self.hub.step(
            event,
            Now {
                us: self.us,
                unix_ms: self.us / 1000,
            },
        )
    }

    fn connect(
        &mut self,
        n: u128,
        state: DeviceState,
        version: u16,
    ) -> Vec<Effect> {
        let mut hello = hello(state);
        hello.party_version = Some(version);
        self.event(Event::Connect {
            link: link(n),
            key: key(n),
            hello,
        })
    }

    fn send(
        &mut self,
        n: u128,
        id: u128,
        request: PartyRequest,
    ) -> Vec<Effect> {
        self.event(Event::Frame {
            link: link(n),
            frame: ClientFrame::Intent {
                id: uuid(id),
                intent: Intent::Party { request },
            },
        })
    }

    fn access(&mut self, n: u128, effects: &[Effect]) -> Vec<Effect> {
        let check = effects
            .iter()
            .find_map(|e| match e {
                Effect::CheckParty { link: l, check } if *l == link(n) => {
                    Some(check.clone())
                }
                _ => None,
            })
            .unwrap();
        let mut reply = grant(n);
        if let PartyLookup::Channel {
            channel,
            private_run: Some(_),
            ..
        } = *check.lookup
        {
            reply.live = Some(ChannelGrant::Programme {
                live: Box::new(LiveChannel {
                    link: ChannelLink {
                        playlist: None,
                        next_turn: false,
                        channel,
                        previous: true,
                        next: true,
                    },
                    authority: ChannelAuthority::Private {
                        account: key(n).account_id,
                    },
                    title: Text::new("Weekend").unwrap(),
                    occurrence: uuid(777),
                    record_history: false,
                }),
                media: reply.media.take().unwrap(),
                position_us: 12_000_000,
            });
        }
        self.event(Event::PartyAccess {
            link: link(n),
            check,
            grant: Some(Box::new(reply)),
        })
    }

    fn answer(
        &mut self,
        n: u128,
        effects: &[Effect],
        hosting: bool,
    ) -> Vec<Effect> {
        let prompt = prompt(effects, n);
        assert_eq!(prompt.hosting, hosting);
        let host = hosting.then_some(DeviceStart {
            target: media().target(),
            position_us: 1_000_000,
            playing: true,
        });
        let check = self.send(
            n,
            self.us as u128,
            PartyRequest::AcceptDevice {
                ticket: prompt.ticket,
                host,
            },
        );
        self.access(n, &check)
    }

    fn ready(&mut self, n: u128, health: PartyHealth) -> Vec<Effect> {
        self.send(
            n,
            self.us as u128,
            PartyRequest::Report {
                room: uuid(888),
                revision: 1,
                health,
            },
        )
    }

    fn playing(&mut self) -> Vec<Effect> {
        let mut state = idle();
        state.session = Some(session(700, Rendering::Playing));
        self.connect(1, state, DEVICES_VERSION);
        self.connect(2, idle(), DEVICES_VERSION);
        self.connect(3, idle(), DEVICES_VERSION)
    }

    fn add(&mut self) -> Vec<Effect> {
        let roster = self.playing();
        let add = choices(&roster, 3, 1, 2).add.unwrap();
        let start = self.send(3, 20, PartyRequest::Route { route: add });
        let hosting = self.answer(1, &start, true);
        let joined = self.answer(2, &hosting, false);
        assert!(events(&joined, 2).iter().any(|e| matches!(e,
            PartyEvent::Joined { snapshot, .. } if snapshot.timeline.rate_ppm == 1_000_000 && snapshot.media == Some(media())
        )));
        assert!(events(&joined, 3).is_empty());
        let ready = self.ready(2, PartyHealth::Ready);
        assert!(
            events(&ready, 3)
                .contains(&PartyEvent::Routed { request: uuid(20) })
        );
        ready
    }
}

fn media() -> PartyMedia {
    PartyMedia {
        item: uuid(500),
        file: uuid(501),
        episode: false,
        title: Text::new("Moonrise").unwrap(),
        duration_us: Some(500_000_000),
    }
}

fn grant(n: u128) -> PartyGrant {
    PartyGrant {
        live: None,
        can_host: true,
        can_join: true,
        member: uuid(300 + n),
        name: Text::new("Viewer").unwrap(),
        room: uuid(888),
        code: Text::new("ABCD23").unwrap(),
        page: None,
        visible: vec![],
        channel: None,
        position_us: 0,
        media: Some(media()),
    }
}

fn events(effects: &[Effect], n: u128) -> Vec<PartyEvent> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Send {
                link: l,
                frame: ServerFrame::Party(event),
            } if *l == link(n) => Some(event.clone()),
            _ => None,
        })
        .collect()
}

fn prompt(effects: &[Effect], n: u128) -> DevicePrompt {
    events(effects, n)
        .into_iter()
        .find_map(|event| match event {
            PartyEvent::PrepareDevice { prompt } => Some(prompt),
            _ => None,
        })
        .expect("device received its private prompt")
}

fn roster(effects: &[Effect], n: u128) -> &Roster {
    effects
        .iter()
        .find_map(|e| match e {
            Effect::Roster { link: l, roster } if *l == link(n) => Some(roster),
            _ => None,
        })
        .expect("updated roster")
}

fn choices(
    effects: &[Effect],
    viewer: u128,
    from: u128,
    to: u128,
) -> DeviceControls {
    let device = |n| {
        roster(effects, viewer)
            .devices
            .iter()
            .find(|d| d.key == key(n))
            .unwrap()
    };
    device_controls(key(viewer), Some(device(from)), device(to), false)
}

#[test]
fn one_press_adds_from_a_third_controller_and_remove_returns_to_solo_without_pausing()
 {
    let mut w = World::new();
    let added = w.add();
    let active = choices(&added, 3, 1, 2);
    assert!(active.active && active.add.is_none() && active.transfer.is_none());
    let route = active.remove.unwrap();
    let removed = w.send(3, 21, PartyRequest::Route { route });
    for n in 1..=2 {
        assert!(events(&removed, n).contains(&PartyEvent::ReleaseDevice {
            room: uuid(888),
            member: uuid(300 + n),
            stop: n == 2,
        }));
        assert!(
            roster(&removed, n)
                .devices
                .iter()
                .all(|d| d.group().is_none())
        );
    }
    assert_eq!(
        choices(&removed, 3, 1, 2).transfer,
        Some(SessionId(uuid(700)))
    );
    assert!(
        events(&w.send(3, 22, PartyRequest::Route { route }), 3)
            .iter()
            .any(|e| matches!(e, PartyEvent::Refused { .. }))
    );
}

#[test]
fn move_waits_for_sync_and_keeps_other_screens_and_hosting() {
    let mut w = World::new();
    let added = w.add();
    let route = choices(&added, 1, 1, 3).move_group.unwrap();
    let start = w.send(1, 21, PartyRequest::Route { route });
    w.answer(3, &start, false);
    let buffering = w.ready(3, PartyHealth::Buffering);
    assert!(!events(&buffering, 1).iter().any(|e| matches!(
        e,
        PartyEvent::ReleaseDevice { .. } | PartyEvent::Routed { .. }
    )));
    let synced = w.ready(3, PartyHealth::BestEffort);
    assert!(
        events(&synced, 1)
            .iter()
            .any(|e| matches!(e, PartyEvent::ReleaseDevice { stop: true, .. }))
    );
    assert!(events(&synced,3).iter().any(|e| matches!(e,PartyEvent::Changed { snapshot } if snapshot.host() && snapshot.members.len()==2)));
    assert!(choices(&synced, 1, 3, 2).active);
}

#[test]
fn a_failed_or_late_target_cannot_silence_the_source() {
    let mut w = World::new();
    let added = w.add();
    let route = choices(&added, 1, 1, 3).move_group.unwrap();
    let start = w.send(1, 21, PartyRequest::Route { route });
    w.answer(3, &start, false);
    let disconnected = w.event(Event::Lost { link: link(3) });
    assert!(events(&disconnected,1).iter().any(|e| matches!(e,PartyEvent::Refused { request, .. } if *request == uuid(21))));
    assert!(
        !events(&disconnected, 1)
            .iter()
            .any(|e| matches!(e, PartyEvent::ReleaseDevice { .. }))
    );
    assert!(choices(&disconnected, 2, 1, 2).active);
    assert!(!choices(&disconnected, 2, 1, 3).active);
    let again = w.connect(3, idle(), DEVICES_VERSION);
    let route = choices(&again, 1, 1, 3).move_group.unwrap();
    let offered = w.send(1, 22, PartyRequest::Route { route });
    let ticket = prompt(&offered, 3).ticket;
    w.us += 10_000_000;
    let late = w.send(3, 99, PartyRequest::AcceptDevice { ticket, host: None });
    assert!(
        events(&late, 1)
            .iter()
            .any(|e| matches!(e, PartyEvent::Refused { .. }))
    );
    assert!(!late.iter().any(|e| matches!(e, Effect::CheckParty { .. })));
}

#[test]
fn capabilities_replacements_and_other_accounts_are_checked_before_routing() {
    let mut w = World::new();
    let playing = w.playing();
    let route = choices(&playing, 3, 1, 2).add.unwrap();
    let foreign = w.connect(10, idle(), DEVICES_VERSION);
    assert_eq!(roster(&foreign, 10).devices.len(), 1);
    for (controller, target) in [(10, 2), (3, 10)] {
        let forged = w.send(
            controller,
            71,
            PartyRequest::Route {
                route: DeviceRoute {
                    to: key(target),
                    ..route
                },
            },
        );
        assert!(matches!(
            &events(&forged, controller)[..],
            [PartyEvent::Refused { .. }]
        ));
        assert!(events(&forged, 1).is_empty());
    }
    let mut occupied = idle();
    occupied.session = Some(session(123, Rendering::Paused));
    let replacement = w.event(Event::Frame {
        link: link(2),
        frame: ClientFrame::State(occupied.clone()),
    });
    let replace = choices(&replacement, 3, 1, 2).add.unwrap();
    assert!(replace.replacing.is_some());
    assert!(matches!(
        &events(&w.send(3, 72, PartyRequest::Route { route }), 3)[..],
        [PartyEvent::Refused { .. }]
    ));
    let start = w.send(3, 73, PartyRequest::Route { route: replace });
    let waiting = w.answer(1, &start, true);
    assert_eq!(prompt(&waiting, 2).expected, replace.replacing);
    occupied.session.as_mut().unwrap().item = item(640);
    let stale = w.event(Event::Frame {
        link: link(2),
        frame: ClientFrame::State(occupied),
    });
    assert!(
        events(&stale, 1).iter().any(|e| matches!(
            e,
            PartyEvent::ReleaseDevice { stop: false, .. }
        ))
    );
    assert!(
        events(&stale, 3)
            .iter()
            .any(|e| matches!(e, PartyEvent::Refused { .. }))
    );
    let legacy = w.connect(4, idle(), PARTY_VERSION);
    let controls = choices(&legacy, 3, 1, 4);
    assert!(controls.add.is_none() && controls.transfer.is_some());
    assert!(
        roster(&legacy, 4)
            .devices
            .iter()
            .all(|d| d.routing.is_none())
    );
}

#[test]
fn controller_only_output_requires_a_local_gesture_and_a_matching_native_player()
 {
    let mut client = PartyClient::new(uuid(2000));
    client.step(
        PartyInput::Welcome {
            boot: uuid(999),
            version: Some(DEVICES_VERSION),
        },
        0,
    );
    let mut w = World::new();
    let mut private = idle();
    private.accepts_remote_start = false;
    w.connect(1, private, DEVICES_VERSION);
    let connected = w.connect(2, idle(), DEVICES_VERSION);
    let devices = &roster(&connected, 1).devices;
    let route = device_controls(key(1), Some(&devices[0]), &devices[1], true)
        .move_group
        .unwrap();
    let prepared = w.send(1, 21, PartyRequest::Route { route });
    let prompt = prompt(&prepared, 1);
    let prepare = PartyInput::Prepare {
        prompt,
        accepting: false,
        occupied: true,
        session: None,
        start: Some(DeviceStart {
            target: media().target(),
            position_us: 100,
            playing: false,
        }),
    };
    let declined = client.step(prepare.clone(), 1);
    assert!(matches!(
        &declined.outgoing[..],
        [ClientFrame::Intent {
            intent: Intent::Party {
                request: PartyRequest::DeclineDevice { .. }
            },
            ..
        }]
    ));
    let request = client.step(
        PartyInput::Request {
            request: PartyRequest::Route { route },
        },
        2,
    );
    let ClientFrame::Intent { id, .. } = request.outgoing[0] else {
        panic!()
    };
    let declined = client.step(prepare.clone(), 3);
    assert!(
        !declined.view.joining,
        "an older request cannot opt in a later player"
    );
    let mut verified = prepare;
    let PartyInput::Prepare { prompt, .. } = &mut verified else {
        panic!()
    };
    prompt.local_request = Some(id);
    let accepted = client.step(verified, 4);
    assert!(accepted.view.joining && accepted.view.routing == Some(route));
    let reset = client.step(PartyInput::Disconnected, 5);
    assert!(!reset.view.joining && reset.view.routing.is_none());
    let retry = client.step(
        PartyInput::Welcome {
            boot: uuid(999),
            version: Some(PARTY_VERSION),
        },
        6,
    );
    assert!(retry.view.continuous && retry.view.available);
    assert!(!retry.outgoing.iter().any(|f| matches!(
        f,
        ClientFrame::Intent {
            intent: Intent::Party {
                request: PartyRequest::AcceptDevice { .. }
            },
            ..
        }
    )));
}

#[test]
fn paused_titles_and_guest_screens_survive_a_host_move() {
    let mut w = World::new();
    let initial = w.playing();
    let add = choices(&initial, 1, 1, 2).add.unwrap();
    let begin = w.send(1, 100, PartyRequest::Route { route: add });
    let ticket = prompt(&begin, 1).ticket;
    let start = DeviceStart {
        target: media().target(),
        position_us: 7_654_321,
        playing: false,
    };
    let waiting = w.send(
        1,
        101,
        PartyRequest::AcceptDevice {
            ticket,
            host: Some(start),
        },
    );
    let host = w.access(1, &waiting);
    let joined = w.answer(2, &host, false);
    assert!(events(&joined,2).iter().any(|e| matches!(e,
        PartyEvent::Joined { snapshot,.. } if snapshot.timeline.rate_ppm == 0 && snapshot.timeline.position_us == start.position_us
    )));
    w.ready(2, PartyHealth::Ready);
    w.connect(10, idle(), PARTY_VERSION);
    let invite = w.send(
        10,
        102,
        PartyRequest::Join {
            code: Text::new("ABCD23").unwrap(),
        },
    );
    let guest = w.access(10, &invite);
    let host_view = roster(&guest, 1);
    assert_eq!(host_view.devices.len(), 3);
    assert!(
        host_view
            .devices
            .iter()
            .all(|d| d.key.account_id == key(1).account_id)
    );
    let route = choices(&guest, 1, 1, 3).move_group.unwrap();
    let moved = w.send(1, 103, PartyRequest::Route { route });
    w.answer(3, &moved, false);
    let complete = w.ready(3, PartyHealth::Ready);
    assert!(events(&complete,10).iter().any(|e| matches!(e,
        PartyEvent::Changed { snapshot } if snapshot.members.len() == 3 && snapshot.members.iter().all(|s|s.id != uuid(301))
            && snapshot.timeline.rate_ppm == 0 && snapshot.timeline.position_us == start.position_us
    )));
    let leave = choices(&complete, 3, 3, 2).remove.unwrap();
    let with_guest = w.send(3, 104, PartyRequest::Route { route: leave });
    let remaining = choices(&with_guest, 3, 3, 3).remove.unwrap();
    let alone = w.send(3, 105, PartyRequest::Route { route: remaining });
    assert!(events(&alone,10).iter().any(|e| matches!(e,
        PartyEvent::Changed { snapshot } if snapshot.members.len() == 1 && snapshot.host()
    )));
    assert!(
        !events(&alone, 10)
            .iter()
            .any(|e| matches!(e, PartyEvent::ReleaseDevice { .. }))
    );
}

#[test]
fn stalled_move_retires_only_the_new_screen_and_leaves_playback_intact() {
    let mut w = World::new();
    let added = w.add();
    let route = choices(&added, 2, 1, 3).move_group.unwrap();
    let start = w.send(2, 21, PartyRequest::Route { route });
    w.answer(3, &start, false);
    w.ready(3, PartyHealth::Aligning);
    for _ in 0..4 {
        w.us += 10_000_000;
        for n in 1..=3 {
            w.event(Event::Frame {
                link: link(n),
                frame: ClientFrame::Ping {
                    c0: 0,
                    rtt_us: None,
                },
            });
        }
    }
    w.us += 5_000_000;
    let expired = w.ready(3, PartyHealth::Ready);
    assert!(events(&expired, 2).iter().any(|e| matches!(e, PartyEvent::Refused { request, .. } if *request == uuid(21))));
    assert!(
        events(&expired, 3)
            .iter()
            .any(|e| matches!(e, PartyEvent::ReleaseDevice { stop: true, .. }))
    );
    assert!(choices(&expired, 2, 1, 2).active);
    assert!(choices(&expired, 2, 1, 3).move_group.is_some());
    assert!(events(&expired, 1).iter().any(|e| matches!(e, PartyEvent::Changed { snapshot } if snapshot.host() && snapshot.timeline.rate_ppm > 0)));
}

#[test]
fn a_decline_or_failed_library_check_unwinds_the_automatic_host() {
    for decline in [true, false] {
        let mut w = World::new();
        let initial = w.playing();
        let route = choices(&initial, 3, 1, 2).add.unwrap();
        let start = w.send(3, 20, PartyRequest::Route { route });
        let host = w.answer(1, &start, true);
        let ticket = prompt(&host, 2).ticket;
        let failed = if decline {
            w.send(2, 22, PartyRequest::DeclineDevice { ticket })
        } else {
            let effects = w.send(
                2,
                22,
                PartyRequest::AcceptDevice { ticket, host: None },
            );
            let check = effects
                .into_iter()
                .find_map(|e| match e {
                    Effect::CheckParty { check, .. } => Some(check),
                    _ => None,
                })
                .unwrap();
            w.event(Event::PartyAccess {
                link: link(2),
                check,
                grant: None,
            })
        };
        assert!(events(&failed, 1).iter().any(|e| matches!(
            e,
            PartyEvent::ReleaseDevice { stop: false, .. }
        )));
        assert!(events(&failed, 3).iter().any(|e| matches!(e, PartyEvent::Refused { request, .. } if *request == uuid(20))));
        assert!(
            roster(&failed, 3)
                .devices
                .iter()
                .all(|d| d.group().is_none())
        );
        assert!(choices(&failed, 3, 1, 2).add.is_some());
    }
}

#[test]
fn a_release_only_stops_its_own_rendering_membership() {
    let mut w = World::new();
    let added = w.add();
    let snapshot = events(&added, 2)
        .into_iter()
        .find_map(|e| match e {
            PartyEvent::Changed { snapshot } => Some(snapshot),
            _ => None,
        })
        .unwrap();
    for (browsing, stop) in [(false, true), (true, true), (false, false)] {
        let mut client = PartyClient::new(uuid(2000));
        client.step(
            PartyInput::Welcome {
                boot: uuid(999),
                version: Some(DEVICES_VERSION),
            },
            0,
        );
        let admission = client.step(
            PartyInput::Request {
                request: PartyRequest::JoinOwn {
                    room: snapshot.room,
                },
            },
            1,
        );
        let ClientFrame::Intent { id, .. } = admission.outgoing[0] else {
            panic!()
        };
        let joined = client.step(
            PartyInput::Received {
                event: PartyEvent::Joined {
                    request: id,
                    snapshot: snapshot.clone(),
                },
            },
            2,
        );
        assert!(matches!(joined.effect, Some(PartyEffect::Load { .. })));
        if browsing {
            client.step(PartyInput::Browse, 3);
        }
        let release = |n| PartyInput::Received {
            event: PartyEvent::ReleaseDevice {
                room: snapshot.room,
                member: uuid(n),
                stop,
            },
        };
        let other = client.step(release(301), 4);
        assert!(other.view.current.is_some() && other.effect.is_none());
        let released = client.step(release(302), 5);
        assert!(released.view.current.is_none());
        assert_eq!(
            released.effect,
            (stop && !browsing).then_some(PartyEffect::Stop)
        );
        assert!(client.step(release(302), 6).effect.is_none());
    }
}

#[test]
fn an_audio_only_output_keeps_native_handoff_without_video_group_actions() {
    let mut w = World::new();
    let initial = w.playing();
    let mut devices = roster(&initial, 3).devices.clone();
    devices[0].state.session.as_mut().unwrap().item.kind = Kind::Audio;
    devices[1].caps.video = false;
    let controls =
        device_controls(key(3), Some(&devices[0]), &devices[1], false);
    assert_eq!(controls.transfer, Some(SessionId(uuid(700))));
    assert!(controls.move_group.is_none() && controls.add.is_none());
}

#[test]
fn a_new_owner_invalidates_a_prompt_even_before_the_old_player_catches_up() {
    let mut w = World::new();
    let roster = w.playing();
    let route = choices(&roster, 3, 1, 2).add.unwrap();
    let start = w.send(3, 20, PartyRequest::Route { route });
    let ticket = prompt(&start, 1).ticket;
    let mut state = idle();
    let mut promoted = session(700, Rendering::Playing);
    promoted.owner_rev = serde_json::from_str("2").unwrap();
    state.session = Some(promoted);
    let changed = w.connect(4, state, DEVICES_VERSION);
    assert!(events(&changed, 3).contains(&PartyEvent::Refused {
        request: uuid(20),
        problem: PartyProblem::Changed
    }));
    let host = Some(DeviceStart {
        target: media().target(),
        position_us: 100,
        playing: true,
    });
    let answer = w.send(1, 42, PartyRequest::AcceptDevice { ticket, host });
    assert!(
        !answer
            .iter()
            .any(|e| matches!(e, Effect::CheckParty { .. }))
    );
}

#[test]
fn a_controller_follows_only_its_own_completed_screen_move() {
    let mut client = PartyClient::new(uuid(700));
    client.step(
        PartyInput::Welcome {
            boot: uuid(999),
            version: Some(DEVICES_VERSION),
        },
        0,
    );
    let mut w = World::new();
    w.connect(1, idle(), DEVICES_VERSION);
    let connected = w.connect(2, idle(), DEVICES_VERSION);
    let devices = &roster(&connected, 1).devices;
    let actions = device_controls(key(1), Some(&devices[0]), &devices[1], true);
    let add = actions.add.unwrap();
    let moving = actions.move_group.unwrap();
    let start = |client: &mut PartyClient, route, now| {
        let step = client.step(
            PartyInput::Request {
                request: PartyRequest::Route { route },
            },
            now,
        );
        assert_eq!(step.selected_device, None);
        let ClientFrame::Intent { id, .. } = step.outgoing[0] else {
            panic!()
        };
        id
    };
    let done = |request| PartyInput::Received {
        event: PartyEvent::Routed { request },
    };
    let first = start(&mut client, add, 1);
    assert_eq!(client.step(done(first), 2).selected_device, Some(add.from));
    let failed = start(&mut client, moving, 3);
    let refusal = client.step(
        PartyInput::Received {
            event: PartyEvent::Refused {
                request: failed,
                problem: PartyProblem::Changed,
            },
        },
        4,
    );
    assert_eq!(refusal.selected_device, None);
    let retry = start(&mut client, moving, 5);
    let late = client.step(done(failed), 6);
    assert_eq!(late.selected_device, None);
    assert_eq!(late.view.routing, Some(moving));
    assert_eq!(client.step(done(retry), 7).selected_device, Some(moving.to));
    assert_eq!(client.step(done(retry), 8).selected_device, None);
}
