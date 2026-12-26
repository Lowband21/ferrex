use super::*;

fn id(value: u128) -> Uuid {
    Uuid::from_u128(value)
}

// Two accounts may use the same natural client UUID. Their seats are distinct.
fn key(account: u128) -> DeviceKey {
    DeviceKey {
        account_id: id(account),
        client_device_id: id(40),
    }
}

fn link(account: u128) -> LinkId {
    LinkId(id(100 + account))
}

fn login(account: u128) -> Uuid {
    id(200 + account)
}

struct Party {
    core: HubCore,
    next: u64,
}

impl Party {
    fn new() -> Self {
        Self {
            core: HubCore::new(id(900)),
            next: 1,
        }
    }

    fn step(&mut self, e: Event) -> Vec<Effect> {
        self.next += 1;
        self.core.step(
            e,
            Now {
                us: self.next,
                unix_ms: 0,
            },
        )
    }

    fn send(&mut self, account: u128, request: PartyRequest) -> Vec<Effect> {
        self.step(Event::Frame {
            link: link(account),
            frame: ClientFrame::Intent {
                id: id(1000 + u128::from(self.next)),
                intent: Intent::Party { request },
            },
        })
    }

    fn admit(&mut self, account: u128) {
        let name = Text::new("Screen").unwrap();
        let hello = Hello {
            protocol: PROTOCOL,
            party_version: Some(PARTY_VERSION),
            run: id(account + 80),
            roles: Limited::new(vec![LinkRole::Controller, LinkRole::Output])
                .unwrap(),
            platform: name.clone(),
            caps: Caps {
                video: true,
                audio: true,
            },
            state: DeviceState {
                name: name.clone(),
                accepts_remote_start: true,
                background: false,
                volume_ppm: 1_000_000,
                session: None,
                last_intents: Limited::default(),
            },
        };
        self.step(Event::Connect {
            key: key(account),
            link: link(account),
            hello,
        });
        self.authorize(account, false);
    }

    fn authorize(&mut self, account: u128, resume: bool) {
        let name = Text::new("Screen").unwrap();
        let media = PartyMedia {
            item: id(500),
            file: id(501),
            episode: true,
            title: Text::new("Film").unwrap(),
            duration_us: Some(200_000_000),
        };
        let code = Text::new("ABCD23").unwrap();
        let request = if resume {
            PartyRequest::Resume { room: id(10) }
        } else if account == 2 {
            PartyRequest::Create {
                target: media.target(),
                position_us: 42_000_999,
                shared: false,
            }
        } else {
            PartyRequest::Join { code: code.clone() }
        };
        let check = self
            .send(account, request)
            .into_iter()
            .find_map(|e| match e {
                Effect::CheckParty { check, .. } => Some(check),
                _ => None,
            })
            .unwrap();
        if resume {
            assert!(self.snapshot(account).is_none());
        }
        self.step(Event::PartyAccess {
            link: link(account),
            check,
            grant: Some(Box::new(PartyGrant {
                live: None,
                can_host: true,
                can_join: true,
                member: id(300 + account),
                name,
                room: id(10),
                code,
                page: None,
                visible: vec![],
                channel: None,
                position_us: 0,
                media: Some(media),
            })),
        });
    }

    fn report(&mut self, account: u128, health: PartyHealth) {
        self.send(
            account,
            PartyRequest::Report {
                room: id(10),
                revision: self.revision(),
                health,
            },
        );
    }

    fn control(&mut self, action: Action) {
        self.send(
            2,
            PartyRequest::Control {
                room: id(10),
                revision: self.revision(),
                action,
            },
        );
    }

    fn revision(&self) -> u64 {
        self.core.parties.rooms[&id(10)].revision
    }

    fn ready() -> Self {
        let mut party = Self::new();
        for n in [2, 1] {
            party.admit(n);
            party.report(n, PartyHealth::Ready);
        }
        party
    }

    fn snapshot(&self, account: u128) -> Option<StoryParty> {
        self.core.story_party(key(account), self.next, |key, _| {
            Some(login(key.account_id.as_u128()))
        })
    }
}

#[test]
fn story_party_requires_every_admitted_screen() {
    let mut party = Party::new();
    party.admit(2);
    party.report(2, PartyHealth::Ready);
    assert!(party.snapshot(2).is_none());
    party.admit(1);
    for health in [
        PartyHealth::Loading,
        PartyHealth::Aligning,
        PartyHealth::Buffering,
    ] {
        party.report(1, health);
        assert!(party.snapshot(2).is_none());
    }
    party.report(1, PartyHealth::BestEffort);
    let snapshot = party.snapshot(2).unwrap();
    assert_eq!(party.snapshot(1), Some(snapshot.clone()));
    assert_eq!(snapshot.members, vec![key(1), key(2)]);
    assert_eq!(snapshot.host, key(2));
    assert_eq!(snapshot.room, id(10));
    assert_eq!(snapshot.occurrence, id(10));
    assert_eq!(snapshot.file_id, id(501));
    assert_eq!(snapshot.position_ms, 42_000);
    assert_eq!(snapshot.clock_id, id(900));
    assert!(party.snapshot(3).is_none());
    assert!(
        party
            .core
            .story_party(key(1), party.next, |_, l| {
                (l != link(2)).then_some(login(1))
            })
            .is_none()
    );
    // A delayed tick does not extend presence.
    assert!(
        party
            .core
            .story_party(key(1), 16 * SECOND, |_, _| Some(login(1)))
            .is_none()
    );
    party.step(Event::Lost { link: link(2) });
    assert!(party.snapshot(1).is_none());
}

#[test]
fn story_party_binds_each_login_and_admission_without_exposing_session_ids() {
    let mut party = Party::ready();
    let initial = party.snapshot(2).unwrap();
    assert!(initial.admits(key(1), login(1)));
    assert!(initial.admits(key(2), login(2)));
    assert!(!initial.admits(key(1), login(2)));
    assert!(!initial.admits(key(3), login(1)));
    assert!(!format!("{initial:?}").contains(&login(1).to_string()));
    assert!(
        party
            .core
            .story_party(key(1), party.next, |_, _| Some(Uuid::nil()))
            .is_none()
    );
    let other = party
        .core
        .story_party(key(1), party.next, |k, _| {
            Some(if k == key(1) { login(3) } else { login(2) })
        })
        .unwrap();
    assert_eq!(initial.members, other.members);
    assert_ne!(initial, other);

    // A new admission can reuse the screen ID, socket, login, and timeline.
    party.authorize(1, true);
    party.report(1, PartyHealth::Ready);
    let resumed = party.snapshot(2).unwrap();
    assert_eq!(initial.revision, resumed.revision);
    assert_eq!(initial.members, resumed.members);
    assert_ne!(initial, resumed);
    let room = party.core.parties.rooms.get_mut(&id(10)).unwrap();
    room.host = key(1);
    assert_ne!(resumed, party.snapshot(2).unwrap());
}

#[test]
fn story_party_tracks_authoritative_pause_seek_and_occurrence() {
    let mut party = Party::ready();
    let before = party.snapshot(1).unwrap();
    assert_eq!(party.snapshot(1), Some(before.clone()));
    assert_eq!(party.revision(), before.revision);
    party.control(Action::Play);
    assert!(party.snapshot(1).is_none());
    party.control(Action::Pause);
    let paused = party.snapshot(1).unwrap();
    assert!(paused.revision > before.revision);
    party.control(Action::Seek {
        item: id(500),
        us: 80_500_002,
    });
    let sought = party.snapshot(1).unwrap();
    assert_eq!(sought.position_ms, 80_500);
    assert!(sought.revision > paused.revision);
    party
        .core
        .parties
        .rooms
        .get_mut(&id(10))
        .unwrap()
        .occurrence = Some(id(11));
    assert_eq!(party.snapshot(1).unwrap().occurrence, id(11));
}

#[test]
fn story_party_rejects_channel_and_browsing_seats() {
    let mut party = Party::ready();
    party.core.parties.rooms.get_mut(&id(10)).unwrap().channel =
        Some(PartyChannel {
            source: ChannelRef {
                owner: id(2),
                id: id(28),
                revision: 1,
            },
            title: Text::new("Channel").unwrap(),
            remaining: VecDeque::new(),
        });
    assert!(party.snapshot(1).is_none());
    party.core.parties.rooms.get_mut(&id(10)).unwrap().channel = None;
    assert!(party.snapshot(1).is_some());
    party.send(
        1,
        PartyRequest::Watching {
            room: id(10),
            occurrence: id(10),
            watching: false,
        },
    );
    assert!(party.snapshot(2).is_none());
}
