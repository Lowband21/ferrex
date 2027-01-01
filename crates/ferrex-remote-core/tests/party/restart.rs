//! Parties that outlast their server, and seats that outlast a bad moment.
//! Every screen has the shared client, as each app does.
use super::*;
use ferrex_remote_core::{devices::DeviceStart, party_client::*};
use std::collections::{BTreeMap, VecDeque};

const SECOND: u64 = 1_000_000;
const MINUTE: u64 = 60 * SECOND;

/// What the server finds when it looks at the access of a screen.
#[derive(Clone, Copy, PartialEq)]
enum Access {
    Granted,
    Refused,
    Unknown,
    /// It still looks.
    Silent,
}

/// Who a group follows that watches or listens to a channel.
#[derive(Clone, Copy, PartialEq)]
enum Channel {
    /// Everybody has the controls, and the channel keeps the place.
    Shared,
    /// The devices of one account.
    Private,
    Playlist,
    /// The player of whoever put it on, who has no seat in the group.
    Hosted,
}

struct Screen {
    n: u128,
    version: u16,
    /// Other devices can steer its player and not take over what it plays.
    opaque: bool,
    client: PartyClient,
    /// Every connection has a name of its own.
    link: Option<u128>,
    links: u128,
    steps: Vec<PartyStep>,
}

impl Screen {
    fn new(n: u128) -> Self {
        Self {
            n,
            version: RETURN_VERSION,
            opaque: false,
            client: PartyClient::new(uuid(400 + n)),
            link: None,
            links: 0,
            steps: vec![],
        }
    }
}

/// A film, and every kind of group whose screens have the controls.
const TOGETHER: [Option<Channel>; 4] = [
    None,
    Some(Channel::Shared),
    Some(Channel::Private),
    Some(Channel::Playlist),
];

/// All times are of the wall clock. The clock of a server begins with it.
struct House {
    hub: HubCore,
    boot: u128,
    started: u64,
    /// Until when everything has happened, and whether a server is there.
    time: u64,
    running: bool,
    channel: Option<Channel>,
    access: Access,
    looking: Vec<(LinkId, PartyCheck)>,
    screens: Vec<Screen>,
    /// The player of the host of a channel. Each start has a name of its own.
    launch: u128,
    /// What the database has.
    saved: BTreeMap<uuid::Uuid, String>,
    /// How many rooms there were. Each has an id and a code of its own.
    rooms: u8,
}

fn title() -> PartyTarget {
    grant(1).unwrap().media.unwrap().target()
}

fn watch(channel: u128) -> PartyRequest {
    PartyRequest::WatchChannel {
        channel: uuid(channel),
        alone: false,
    }
}

impl House {
    fn new(screens: [u128; 2], channel: Option<Channel>) -> Self {
        let mut house = Self {
            channel,
            hub: HubCore::new(uuid(900)),
            boot: 900,
            started: 0,
            time: 0,
            running: true,
            access: Access::Granted,
            looking: vec![],
            launch: 66,
            screens: screens.map(Screen::new).into(),
            saved: BTreeMap::new(),
            rooms: 0,
        };
        house.connect(0, 0, None);
        house.connect(1, 0, None);
        house
    }

    /// A TV that hosts and a phone of somebody else, with one more title in
    /// the queue. It plays since second 0, from second 42 of the film.
    fn party() -> Self {
        let mut house = Self::new([1, 3], None);
        house.request(
            0,
            PartyRequest::Create {
                target: title(),
                position_us: 42 * SECOND,
                shared: true,
            },
            0,
        );
        house.request(1, join(), 0);
        let room = house.room(0).clone();
        house.request(0, pick(room.revision, false), 0);
        house.control(1, Action::Play, 0);
        for screen in &mut house.screens {
            assert!(screen.client.view().current.is_some());
            screen.steps.clear();
        }
        assert_eq!(house.scene(10 * SECOND), 52 * SECOND);
        house
    }

    /// Two screens on one channel, which plays like the party above.
    fn on_channel(channel: Channel) -> Self {
        let own = channel == Channel::Private;
        let mut house = Self::new([1, if own { 2 } else { 3 }], Some(channel));
        for screen in [0, 1] {
            house.request(screen, watch(88), 0);
            if screen == 0 && channel == Channel::Hosted {
                house.publish(0);
            } else if screen == 0 {
                house.ready(0, 0);
            }
        }
        for screen in &mut house.screens {
            screen.steps.clear();
        }
        let room = house.room(1);
        assert!(room.live().is_some() && room.timeline.rate_ppm > 0);
        house
    }

    fn together(channel: Option<Channel>) -> Self {
        channel.map_or_else(Self::party, Self::on_channel)
    }

    /// The player of a host tells where it is, as often as it likes.
    fn publish(&mut self, t: u64) {
        let output = Some(ChannelOutput {
            channel: uuid(88),
            launch: uuid(self.launch),
            target: title(),
            position_us: 42 * SECOND + t,
            playing: true,
        });
        let input = PartyInput::PublishChannel { output };
        let effects = self.input(0, input, t);
        self.settle(effects, t);
    }

    /// A screen has the film open at the place of the party.
    fn ready(&mut self, screen: usize, t: u64) {
        self.pass(t);
        let room = self.room(screen);
        let report = PartyRequest::Report {
            room: room.room,
            revision: room.revision,
            health: PartyHealth::Ready,
        };
        self.request(screen, report, t);
    }

    /// One account watches one private channel at a time.
    fn watches_alone(&self, account: uuid::Uuid) -> bool {
        self.hub.party_memberships().any(|(key, ..)| {
            key.account_id == account
                && self
                    .hub
                    .channel_screen(key)
                    .is_some_and(|seat| seat.private_room.is_some())
        })
    }

    fn programme(
        &self,
        n: u128,
        id: uuid::Uuid,
        action: ChannelCheck,
    ) -> ChannelGrant {
        let channel = self.channel.expect("a channel");
        let mut media = grant(n).unwrap().media.unwrap();
        let mut playlist = None;
        let authority = match (channel, action) {
            (Channel::Hosted, ChannelCheck::Follow { device, launch, .. }) => {
                ChannelAuthority::Presenter(ChannelPresenter {
                    device,
                    launch,
                    member: uuid(707),
                    name: Text::new("Host").unwrap(),
                })
            }
            (Channel::Hosted, _) => return ChannelGrant::Local,
            (Channel::Private, ChannelCheck::Tune { .. })
                if self.watches_alone(device(n).account_id) =>
            {
                return ChannelGrant::Busy;
            }
            (Channel::Shared, _) => ChannelAuthority::Shared,
            (Channel::Private, _) => ChannelAuthority::Private {
                account: device(n).account_id,
            },
            (Channel::Playlist, _) => {
                media.episode = false;
                playlist = Some(PlaylistLink {
                    library: uuid(70),
                    entry: uuid(71),
                    rendition: uuid(72),
                    individual: false,
                    record_listens: true,
                    personal_queue: false,
                });
                ChannelAuthority::Playlist
            }
        };
        let occurrence = match action {
            ChannelCheck::Current { occurrence } => occurrence,
            ChannelCheck::Finished { occurrence } => {
                uuid(occurrence.as_u128() + 100)
            }
            _ => uuid(689 + id.as_u128()),
        };
        ChannelGrant::Programme {
            live: Box::new(LiveChannel {
                link: ChannelLink {
                    channel: id,
                    previous: false,
                    next: true,
                    next_turn: false,
                    playlist,
                },
                authority,
                title: Text::new("Friday").unwrap(),
                occurrence,
                record_history: channel != Channel::Private,
            }),
            media,
            position_us: 42 * SECOND,
        }
    }

    fn now(&self, t: u64) -> Now {
        Now {
            us: t - self.started,
            unix_ms: 1_800_000_000_000 + t / 1000,
        }
    }

    fn room(&self, screen: usize) -> &PartySnapshot {
        let view = self.screens[screen].client.view();
        view.current.as_ref().expect("a party")
    }

    /// Where the film of the party is.
    fn scene(&self, t: u64) -> u64 {
        let views = self.screens.iter().map(|s| s.client.view());
        let room = views
            .filter(|v| !v.reconnecting)
            .find_map(|v| v.current.as_ref())
            .expect("a screen that is back");
        room.timeline.position_at(self.now(t).us)
    }

    fn hub_step(&mut self, event: Event, t: u64) -> Vec<Effect> {
        let now = self.now(t);
        let effects = self.hub.step(event, now);
        let changes = self.hub.changed_parties(now);
        self.write(changes);
        effects
    }

    fn write(&mut self, changes: Vec<(uuid::Uuid, Option<SavedParty>)>) {
        for (room, party) in changes {
            match party {
                Some(party) => {
                    let party = serde_json::to_string(&party).unwrap();
                    if self.saved.insert(room, party).is_none() {
                        self.rooms += 1;
                    }
                }
                None => {
                    self.saved.remove(&room);
                }
            }
        }
    }

    /// Carries messages and answers both ways until nobody has more to say.
    fn settle(&mut self, effects: Vec<Effect>, t: u64) {
        let mut effects = VecDeque::from(effects);
        while let Some(effect) = effects.pop_front() {
            match effect {
                Effect::CheckParty { link, check } => {
                    let to = Some(link.0.as_u128() - 1000);
                    let asked = self.screens.iter().find(|s| s.link == to);
                    // A connection that has just closed never answers.
                    let Some(n) = asked.map(|s| s.n) else {
                        continue;
                    };
                    let event = match self.access {
                        Access::Silent => {
                            self.looking.push((link, check));
                            continue;
                        }
                        Access::Unknown => {
                            Event::PartyUnchecked { link, check }
                        }
                        Access::Refused => Event::PartyAccess {
                            link,
                            check,
                            grant: None,
                        },
                        Access::Granted => {
                            let mut grant = grant(n).unwrap();
                            let code = format!("ABCD2{}", 3 + self.rooms);
                            grant.code = Text::new(code).unwrap();
                            grant.room = uuid(10 + u128::from(self.rooms));
                            if let PartyLookup::Admission {
                                target,
                                queued,
                                ..
                            } = check.lookup.as_ref()
                            {
                                if target.is_none() {
                                    grant.media = None;
                                }
                                grant.visible =
                                    queued.iter().map(|(id, _)| *id).collect();
                            }
                            if let PartyLookup::Channel {
                                channel,
                                action,
                                ..
                            } = *check.lookup
                            {
                                grant.media = None;
                                grant.live =
                                    Some(self.programme(n, channel, action));
                            }
                            Event::PartyAccess {
                                link,
                                check,
                                grant: Some(grant),
                            }
                        }
                    };
                    effects.extend(self.hub_step(event, t));
                }
                Effect::Send {
                    link,
                    frame: ServerFrame::Party(event),
                } => {
                    let to = link.0.as_u128() - 1000;
                    if let Some(i) =
                        self.screens.iter().position(|s| s.link == Some(to))
                    {
                        let input = PartyInput::Received { event };
                        effects.extend(self.input(i, input, t));
                    }
                }
                _ => {}
            }
        }
    }

    /// The server has found out what it looked for.
    fn answer(&mut self, access: Access, t: u64) {
        self.pass(t);
        self.access = access;
        let checks = std::mem::take(&mut self.looking).into_iter();
        let asked =
            checks.map(|(link, check)| Effect::CheckParty { link, check });
        self.settle(asked.collect(), t);
    }

    /// The app of a screen is closed and opened again. It knows nothing.
    fn relaunch(&mut self, screen: usize) {
        self.screens[screen].client = PartyClient::new(uuid(420));
        self.screens[screen].steps.clear();
        self.launch = 67;
    }

    /// The app of a screen does something, and sends what comes of it.
    fn input(
        &mut self,
        screen: usize,
        input: PartyInput,
        t: u64,
    ) -> Vec<Effect> {
        let s = &mut self.screens[screen];
        let step = s.client.step(input, t);
        s.steps.push(step.clone());
        let Some(to) = s.link else {
            return vec![];
        };
        step.outgoing
            .into_iter()
            .flat_map(|frame| {
                let link = link(to);
                self.hub_step(Event::Frame { link, frame }, t)
            })
            .collect()
    }

    fn act(&mut self, screen: usize, input: PartyInput, t: u64) {
        self.pass(t);
        let effects = self.input(screen, input, t);
        self.settle(effects, t);
    }

    fn request(&mut self, screen: usize, request: PartyRequest, t: u64) {
        self.act(screen, PartyInput::Request { request }, t);
    }

    fn control(&mut self, screen: usize, action: Action, t: u64) {
        self.pass(t);
        let (room, revision) =
            (self.room(screen).room, self.room(screen).revision);
        self.request(
            screen,
            PartyRequest::Control {
                room,
                revision,
                action,
            },
            t,
        );
    }

    /// `place` is where the film is on this screen, and whether it moves.
    fn connect(&mut self, screen: usize, t: u64, place: Option<(u64, bool)>) {
        self.pass(t);
        let s = &mut self.screens[screen];
        s.links += 1;
        let to = s.n + 100 * s.links;
        s.link = Some(to);
        let version = s.version;
        let mut state = idle();
        if s.opaque {
            let mut playing = session(700 + s.n, Rendering::Paused);
            playing.control_only = true;
            state.session = Some(playing);
        }
        let mut hello = hello(state);
        hello.party_version = Some(version);
        let key = device(s.n);
        let link = link(to);
        let seen = self.hub_step(Event::Connect { key, link, hello }, t);
        self.settle(seen, t);
        let start = place.map(|(position_us, playing)| DeviceStart {
            target: title(),
            position_us,
            playing,
        });
        self.act(screen, PartyInput::Place { start }, t);
        self.act(
            screen,
            PartyInput::Welcome {
                boot: uuid(self.boot),
                version: Some(version),
            },
            t,
        );
    }

    /// A connection breaks while the server stays.
    fn lose(&mut self, screen: usize, t: u64) {
        self.pass(t);
        let to = self.screens[screen].link.take().expect("a connection");
        self.looking.retain(|(asked, _)| *asked != link(to));
        self.act(screen, PartyInput::Disconnected, t);
        let effects = self.hub_step(Event::Lost { link: link(to) }, t);
        self.settle(effects, t);
    }

    /// The server goes away, as it does for an update. The films play on from
    /// what is loaded.
    fn stop(&mut self, t: u64) {
        self.pass(t);
        let last = self.hub.all_parties(self.now(t));
        self.write(last);
        self.crash(t);
    }

    /// The same without a last word.
    fn crash(&mut self, t: u64) {
        self.pass(t);
        self.running = false;
        self.looking.clear();
        for i in 0..self.screens.len() {
            // The host of a channel has no seat that it could wait for.
            let seated = self.screens[i].client.view().current.is_some();
            self.screens[i].link = None;
            self.act(i, PartyInput::Disconnected, t);
            assert_eq!(self.screens[i].client.view().reconnecting, seated);
        }
    }

    /// Another server reads what the one before it wrote.
    fn start(&mut self, t: u64) {
        self.boot += 1;
        self.started = t;
        self.hub = HubCore::new(uuid(self.boot));
        let saved = self
            .saved
            .values()
            .map(|party| serde_json::from_str(party).unwrap())
            .collect();
        self.running = true;
        self.time = t;
        let now = self.now(t);
        self.hub.restore_parties(saved, now);
        let effects = self.hub_step(Event::Tick, t);
        self.settle(effects, t);
    }

    /// Time goes by. Whoever is connected says so.
    fn pass(&mut self, until: u64) {
        while self.running && self.time < until {
            self.time = (self.time + SECOND).min(until);
            let t = self.time;
            for i in 0..self.screens.len() {
                if let Some(to) = self.screens[i].link {
                    let frame = ClientFrame::Ping {
                        c0: t,
                        rtt_us: None,
                    };
                    let link = link(to);
                    let effects =
                        self.hub_step(Event::Frame { link, frame }, t);
                    self.settle(effects, t);
                }
            }
            if self.channel == Some(Channel::Hosted)
                && self.screens[0].link.is_some()
            {
                self.publish(t);
            }
            let effects = self.hub_step(Event::Tick, t);
            self.settle(effects, t);
        }
        self.time = self.time.max(until);
    }

    /// What the app was told to do with its player since the last look.
    fn told(&mut self, screen: usize) -> (Vec<PartyEffect>, Vec<PartyRestart>) {
        let steps = std::mem::take(&mut self.screens[screen].steps);
        (
            steps.iter().filter_map(|s| s.effect.clone()).collect(),
            steps.iter().filter_map(|s| s.restart).collect(),
        )
    }
}

#[test]
fn a_party_goes_on_after_the_server_restarts() {
    let mut house = House::party();
    let before = house.room(0).clone();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.connect(0, 145 * SECOND, Some((187 * SECOND, true)));
    house.connect(1, 150 * SECOND, Some((192 * SECOND, true)));
    for screen in [0, 1] {
        let room = house.room(screen).clone();
        assert_eq!(room.room, before.room);
        assert_eq!(room.media, before.media);
        assert_eq!(room.occurrence(), before.occurrence());
        assert_eq!(room.programme, before.programme);
        assert_eq!(room.members.len(), 2);
        assert_eq!(room.timeline.clock_id, uuid(901));
        let view = house.screens[screen].client.view().clone();
        assert!(!view.reconnecting && !view.joining && view.problem.is_none());
        // The player never hears of it.
        assert_eq!(house.told(screen), (vec![], vec![PartyRestart::Kept]));
    }
    assert_eq!(house.room(0).code, before.code);
    assert_eq!(house.scene(150 * SECOND), 192 * SECOND);
    // And it is an ordinary party again.
    house.control(1, Action::Pause, 160 * SECOND);
    assert_eq!(house.room(0).timeline.rate_ppm, 0);
    house.pass(10 * MINUTE);
    assert_eq!(house.room(1).members.len(), 2);
}

#[test]
fn the_first_screen_back_says_where_the_film_is() {
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    // The phone had loaded less, and stood still after 20 seconds.
    house.connect(1, 145 * SECOND, Some((162 * SECOND, false)));
    house.connect(0, 150 * SECOND, Some((192 * SECOND, true)));
    assert_eq!(house.scene(150 * SECOND), 167 * SECOND);

    // Nobody goes back for a screen that returns later.
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.connect(0, 145 * SECOND, Some((187 * SECOND, true)));
    house.connect(1, 150 * SECOND, Some((162 * SECOND, false)));
    assert_eq!(house.scene(150 * SECOND), 192 * SECOND);

    // One that shows something else, or nothing, does not know. The film
    // waits for the other where the server saw it last.
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.connect(0, 145 * SECOND, None);
    assert_eq!(house.scene(149 * SECOND), 142 * SECOND);
    house.connect(1, 150 * SECOND, Some((162 * SECOND, false)));
    assert_eq!(house.scene(150 * SECOND), 162 * SECOND);
    assert_eq!(house.scene(155 * SECOND), 167 * SECOND);

    // Nor does one that stood still since long before, as in a call.
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.connect(1, 145 * SECOND, Some((60 * SECOND, false)));
    assert_eq!(house.scene(149 * SECOND), 142 * SECOND);
    house.connect(0, 150 * SECOND, Some((192 * SECOND, true)));
    assert_eq!(house.scene(150 * SECOND), 192 * SECOND);
    assert!(house.told(0).0.is_empty());

    // No player got further than time went on.
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.connect(0, 145 * SECOND, Some((400 * SECOND, true)));
    assert_eq!(house.scene(145 * SECOND), 187 * SECOND);
}

#[test]
fn a_film_that_nobody_showed_meanwhile_goes_on_from_where_it_was() {
    // Both apps were closed while the server was away for ten minutes. It
    // also crashed, or started twice before anybody was back.
    for crashed in [false, true] {
        for channel in [None, Some(Channel::Shared), Some(Channel::Playlist)] {
            let mut house = House::together(channel);
            let before = house.room(0).room;
            let seen = if crashed {
                // At most a minute is lost.
                house.crash(119 * SECOND);
                102 * SECOND
            } else {
                house.stop(100 * SECOND);
                142 * SECOND
            };
            house.start(700 * SECOND);
            house.start(710 * SECOND);
            house.relaunch(1);
            house.connect(1, 730 * SECOND, None);
            let again = if channel.is_some() { watch(88) } else { join() };
            house.request(1, again, 731 * SECOND);
            assert_eq!(house.room(1).room, before);
            assert_eq!(house.room(1).members.len(), 2);
            assert_eq!(house.scene(735 * SECOND), seen);
            house.ready(1, 735 * SECOND);
            assert_eq!(house.scene(740 * SECOND), seen + 5 * SECOND);
            // Nobody skips a scene for a screen that returns later.
            house.connect(0, 740 * SECOND, Some((172 * SECOND, false)));
            assert_eq!(house.scene(740 * SECOND), seen + 5 * SECOND);
            assert_eq!(house.told(0).1, [PartyRestart::Kept]);
        }
    }
}

#[test]
fn a_paused_party_stays_where_it_was() {
    let mut house = House::party();
    house.control(0, Action::Pause, 60 * SECOND);
    house.screens.iter_mut().for_each(|s| s.steps.clear());
    house.stop(100 * SECOND);
    house.start(40 * MINUTE);
    house.connect(0, 41 * MINUTE, Some((102 * SECOND, false)));
    house.connect(1, 41 * MINUTE, Some((102 * SECOND, false)));
    assert_eq!(house.scene(50 * MINUTE), 102 * SECOND);
    assert_eq!(house.room(1).timeline.rate_ppm, 0);
}

#[test]
fn seats_wait_two_minutes_for_their_screens() {
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    assert_eq!(house.saved.len(), 1);
    house.pass(259 * SECOND);
    assert_eq!(house.saved.len(), 1);
    house.pass(260 * SECOND);
    assert!(house.saved.is_empty());
    // Whoever comes later hears that it is over, and plays on alone.
    house.screens.iter_mut().for_each(|s| s.steps.clear());
    house.connect(0, 300 * SECOND, Some((200 * SECOND, true)));
    assert_eq!(house.told(0), (vec![], vec![PartyRestart::Lost]));
    let view = house.screens[0].client.view();
    assert!(view.current.is_none() && view.problem.is_none());
    assert!(!view.reconnecting && !view.joining);

    // The one that is back keeps the party, and hosts it from then on.
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.connect(1, 145 * SECOND, Some((187 * SECOND, true)));
    assert_eq!(house.room(1).members.len(), 2);
    assert!(!house.room(1).host());
    house.pass(261 * SECOND);
    assert_eq!(house.room(1).members.len(), 1);
    assert!(house.room(1).host());

    // An app that is there again and does not ask for its seat was started
    // anew. Its screen is free for something else as soon as ever.
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.relaunch(0);
    house.connect(1, 145 * SECOND, Some((187 * SECOND, true)));
    house.connect(0, 150 * SECOND, None);
    house.pass(179 * SECOND);
    assert_eq!(house.room(1).members.len(), 2);
    house.pass(180 * SECOND);
    assert_eq!(house.room(1).members.len(), 1);
    assert!(house.room(1).host());

    // One that asks, and loses its connection before the answer, is still on
    // its way.
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.access = Access::Silent;
    house.connect(0, 145 * SECOND, Some((187 * SECOND, true)));
    house.lose(0, 146 * SECOND);
    house.access = Access::Granted;
    house.connect(0, 200 * SECOND, Some((242 * SECOND, true)));
    assert_eq!(house.told(0), (vec![], vec![PartyRestart::Kept]));
}

#[test]
fn a_film_plays_on_where_the_party_cannot() {
    // The app is older than this, or the server is.
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.screens[1].version = LISTENING_VERSION;
    house.screens.iter_mut().for_each(|s| s.steps.clear());
    house.connect(0, 145 * SECOND, Some((187 * SECOND, true)));
    house.connect(1, 145 * SECOND, Some((187 * SECOND, true)));
    assert_eq!(house.told(0), (vec![], vec![PartyRestart::Kept]));
    assert_eq!(house.told(1), (vec![], vec![PartyRestart::Lost]));
    let view = house.screens[1].client.view();
    assert!(view.current.is_none() && view.problem.is_none());
    assert_eq!(house.room(0).members.len(), 1);

    // The database is gone.
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.saved.clear();
    house.start(140 * SECOND);
    house.screens.iter_mut().for_each(|s| s.steps.clear());
    house.connect(0, 145 * SECOND, Some((187 * SECOND, true)));
    assert_eq!(house.told(0), (vec![], vec![PartyRestart::Lost]));

    // The server is there and never answers.
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.screens.iter_mut().for_each(|s| s.steps.clear());
    house.screens[0].link = None;
    let welcome = PartyInput::Welcome {
        boot: uuid(901),
        version: Some(RETURN_VERSION),
    };
    house.act(0, welcome, 145 * SECOND);
    house.act(0, PartyInput::Tick, 174 * SECOND);
    assert_eq!(house.told(0), (vec![], vec![]));
    house.act(0, PartyInput::Tick, 175 * SECOND);
    assert_eq!(house.told(0), (vec![], vec![PartyRestart::Lost]));
    assert!(house.screens[0].client.view().problem.is_none());
}

#[test]
fn a_seat_that_its_app_forgot_is_in_nobodys_way() {
    // The app is older than this and gave its party up, or it was started
    // anew while the server was away.
    for older in [true, false] {
        for again in [true, false] {
            let mut house = House::party();
            let before = house.room(0).room;
            house.stop(100 * SECOND);
            house.start(140 * SECOND);
            if older {
                house.screens[0].version = LISTENING_VERSION;
            } else {
                house.relaunch(0);
            }
            house.connect(1, 145 * SECOND, Some((187 * SECOND, true)));
            assert_eq!(house.room(1).members.len(), 2);
            house.connect(0, 146 * SECOND, None);
            let waiting = if older { 1 } else { 2 };
            assert_eq!(house.room(1).members.len(), waiting);
            let request = if again {
                join()
            } else {
                PartyRequest::Create {
                    target: title(),
                    position_us: 0,
                    shared: true,
                }
            };
            house.request(0, request, 147 * SECOND);
            assert_eq!(house.room(0).room == before, again);
            let other = house.room(1);
            assert_eq!(other.room, before);
            assert_eq!(other.members.len(), if again { 2 } else { 1 });
            // By its code an app gets the very seat back that it forgot.
            assert_eq!(other.host(), older || !again);

            // A seat in use is not given up like that.
            let link = link(house.screens[1].link.unwrap());
            let intent = Intent::Party {
                request: PartyRequest::Open { shared: true },
            };
            let id = uuid(990);
            let frame = ClientFrame::Intent { id, intent };
            let told =
                house.hub_step(Event::Frame { link, frame }, 148 * SECOND);
            assert!(told.iter().any(|effect| matches!(
                effect,
                Effect::Send {
                    frame: ServerFrame::Party(PartyEvent::Refused {
                        problem: PartyProblem::Busy,
                        ..
                    }),
                    ..
                }
            )));
            assert_eq!(house.room(1).room, before);
        }
    }
}

#[test]
fn a_code_that_leads_nowhere_costs_no_seat() {
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.relaunch(0);
    house.connect(1, 145 * SECOND, Some((187 * SECOND, true)));
    house.connect(0, 146 * SECOND, None);
    let code = Text::new("zzz-z99").unwrap();
    house.request(0, PartyRequest::Join { code }, 147 * SECOND);
    let view = house.screens[0].client.view();
    assert_eq!(view.problem, Some(PartyProblem::Unavailable));
    assert_eq!(house.room(1).members.len(), 2);
    house.request(0, join(), 148 * SECOND);
    assert!(house.room(0).host());
    assert_eq!(house.scene(150 * SECOND), 192 * SECOND);
}

#[test]
fn a_party_that_is_over_is_not_taken_for_a_refusal() {
    // Nobody can take over what this player shows.
    let mut house = House::party();
    house.screens[0].opaque = true;
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.pass(270 * SECOND);
    house.connect(0, 300 * SECOND, None);
    assert_eq!(house.told(0), (vec![], vec![PartyRestart::Lost]));

    // The host ends it while the server still looks at the other screen.
    for answer in [true, false] {
        let mut house = House::party();
        house.stop(100 * SECOND);
        house.start(140 * SECOND);
        house.connect(0, 145 * SECOND, Some((187 * SECOND, true)));
        house.access = Access::Silent;
        house.connect(1, 146 * SECOND, Some((188 * SECOND, true)));
        let room = house.room(0).room;
        house.request(0, PartyRequest::End { room }, 147 * SECOND);
        if answer {
            house.answer(Access::Granted, 148 * SECOND);
        } else {
            house.pass(157 * SECOND);
        }
        assert_eq!(house.told(1), (vec![], vec![PartyRestart::Lost]));
    }

    // A look may take longer than the seat was to wait.
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.access = Access::Silent;
    house.connect(1, 255 * SECOND, Some((297 * SECOND, true)));
    house.answer(Access::Granted, 262 * SECOND);
    assert_eq!(house.told(1), (vec![], vec![PartyRestart::Kept]));
    assert_eq!(house.room(1).members.len(), 1);
}

#[test]
fn a_restart_gives_no_access_back() {
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.screens.iter_mut().for_each(|s| s.steps.clear());
    house.access = Access::Refused;
    house.connect(1, 145 * SECOND, Some((187 * SECOND, true)));
    assert_eq!(house.told(1), (vec![PartyEffect::Pause], vec![]));
    let view = house.screens[1].client.view();
    assert_eq!(view.problem, Some(PartyProblem::Unavailable));
    house.access = Access::Granted;
    house.connect(0, 145 * SECOND, Some((187 * SECOND, true)));
    assert_eq!(house.room(0).members.len(), 1);
}

#[test]
fn a_connection_lost_on_the_way_back_asks_again_from_where_it_is_then() {
    for again in [155, 200] {
        lose_the_connection_until(again);
    }
}

fn lose_the_connection_until(again: u64) {
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    // The request leaves, and the connection with it.
    let start = |at: u64| {
        Some(DeviceStart {
            target: title(),
            position_us: at * SECOND,
            playing: true,
        })
    };
    let welcome = PartyInput::Welcome {
        boot: uuid(901),
        version: Some(RETURN_VERSION),
    };
    let client = &mut house.screens[0].client;
    client.step(PartyInput::Place { start: start(187) }, 145 * SECOND);
    let sent = client.step(welcome, 145 * SECOND).outgoing;
    assert!(matches!(
        &sent[..],
        [ClientFrame::Intent {
            intent: Intent::Party {
                request: PartyRequest::Return { start: Some(s), .. }
            },
            ..
        }] if s.position_us == 187 * SECOND
    ));
    client.step(PartyInput::Disconnected, 146 * SECOND);
    let waiting = client.step(PartyInput::Tick, (again - 1) * SECOND);
    assert!(waiting.view.reconnecting && waiting.restart.is_none());
    let film = Some(((again + 42) * SECOND, true));
    house.connect(0, again * SECOND, film);
    house.connect(1, again * SECOND, film);
    assert_eq!(house.scene(again * SECOND), (again + 42) * SECOND);
    assert_eq!(house.told(0).1, [PartyRestart::Kept]);

    // The server restarts again at once.
    house.stop((again + 5) * SECOND);
    house.start((again + 45) * SECOND);
    let film = Some(((again + 92) * SECOND, true));
    house.connect(1, (again + 50) * SECOND, film);
    house.connect(0, (again + 50) * SECOND, film);
    assert_eq!(house.scene((again + 50) * SECOND), (again + 92) * SECOND);
    assert_eq!(house.told(0), (vec![], vec![PartyRestart::Kept]));
}

#[test]
fn a_seat_that_nobody_gave_back_yet_is_asked_for_again() {
    // The connection breaks before the answer, or the server stops.
    for restarts in [false, true] {
        let mut house = House::party();
        house.lose(0, 100 * SECOND);
        house.access = Access::Silent;
        house.connect(0, 102 * SECOND, None);
        house.access = Access::Granted;
        if restarts {
            house.stop(105 * SECOND);
            house.start(125 * SECOND);
        } else {
            house.lose(0, 105 * SECOND);
        }
        house.act(0, PartyInput::Tick, 126 * SECOND);
        house.connect(0, 128 * SECOND, Some((170 * SECOND, true)));
        let (effects, restart) = house.told(0);
        assert_eq!(effects, []);
        assert_eq!(restart.len(), usize::from(restarts));
        assert_eq!(house.room(0).members.len(), 2);
        assert_eq!(house.scene(130 * SECOND), 172 * SECOND);
    }
}

#[test]
fn an_end_that_others_went_back_from_ends_nothing() {
    let item = title().item;
    let us = 30 * SECOND;
    for channel in TOGETHER {
        for (restarts, action) in [
            (false, Action::Seek { item, us }),
            (false, Action::Pause),
            (true, Action::Seek { item, us }),
            (true, Action::Pause),
        ] {
            let mut house = House::together(channel);
            let before = house.room(1).clone();
            // The host plays to the end from what it has loaded.
            if restarts {
                house.stop(440 * SECOND);
                house.start(444 * SECOND);
                let place = Some((487 * SECOND, true));
                let place =
                    place.filter(|_| channel != Some(Channel::Playlist));
                house.connect(1, 445 * SECOND, place);
            } else {
                house.lose(0, 440 * SECOND);
            }
            house.control(1, action.clone(), 450 * SECOND);
            house.act(0, PartyInput::Finished, 458 * SECOND);
            house.screens.iter_mut().for_each(|s| s.steps.clear());
            house.connect(0, 460 * SECOND, None);
            house.pass(465 * SECOND);
            let paused = action == Action::Pause;
            let scene = if paused { 492 } else { 45 };
            assert_eq!(house.scene(465 * SECOND), scene * SECOND);
            if channel.is_some() {
                // Whoever still watches saves the place.
                let saves = [0, 1].map(|i| {
                    let key = device(house.screens[i].n);
                    house.hub.channel_screen(key).unwrap().checkpoint
                });
                assert_eq!(saves, [false, true]);
            }
            // The same once more.
            house.control(1, Action::Pause, 466 * SECOND);
            house.lose(0, 467 * SECOND);
            house.control(1, Action::Play, 468 * SECOND);
            house.connect(0, 470 * SECOND, None);
            for screen in [0, 1] {
                let room = house.room(screen);
                assert_eq!(room.occurrence(), before.occurrence());
                assert_eq!(room.media, before.media);
                assert_eq!(room.members.len(), 2);
                assert_eq!(house.told(screen).0, []);
            }
            // Now it is over for both, a little before its file says so.
            let end = if paused { 472 } else { 900 };
            house.act(1, PartyInput::Finished, end * SECOND);
            for screen in [0, 1] {
                let room = house.room(screen);
                assert!(room.media.is_some());
                assert_ne!(room.occurrence(), before.occurrence());
                let effects = house.told(screen).0;
                assert!(matches!(effects[..], [PartyEffect::Load { .. }]));
            }
        }
    }
}

#[test]
fn an_end_counts_if_nobody_did_anything_since() {
    // It comes a little before the file says so.
    for channel in TOGETHER {
        for restarts in [false, true] {
            let mut house = House::together(channel);
            let before = house.room(1).occurrence();
            if restarts {
                house.stop(440 * SECOND);
                house.act(0, PartyInput::Finished, 445 * SECOND);
                house.start(446 * SECOND);
            } else {
                house.lose(0, 440 * SECOND);
                house.act(0, PartyInput::Finished, 445 * SECOND);
            }
            house.connect(0, 448 * SECOND, None);
            assert!(house.room(0).media.is_some());
            assert_ne!(house.room(0).occurrence(), before);
        }
    }

    // The app of the host is too old to come back, and one screen stays away.
    let mut house = House::party();
    house.screens.push(Screen::new(4));
    house.connect(2, 10 * SECOND, None);
    house.request(2, join(), 10 * SECOND);
    let before = house.room(1).occurrence();
    house.stop(440 * SECOND);
    house.act(1, PartyInput::Finished, 445 * SECOND);
    house.start(446 * SECOND);
    house.screens[0].version = LISTENING_VERSION;
    house.connect(0, 447 * SECOND, None);
    house.connect(1, 448 * SECOND, None);
    assert!(house.room(1).media.is_some());
    assert_ne!(house.room(1).occurrence(), before);
}

#[test]
fn the_last_screen_ends_a_title_that_is_over_for_the_host() {
    for channel in [Channel::Shared, Channel::Playlist] {
        let mut house = House::on_channel(channel);
        house.screens.push(Screen::new(4));
        house.connect(2, 10 * SECOND, None);
        house.request(2, watch(88), 10 * SECOND);
        let before = house.room(1).occurrence();
        house.lose(0, 440 * SECOND);
        house.act(0, PartyInput::Finished, 445 * SECOND);
        house.control(1, Action::Pause, 446 * SECOND);
        house.control(1, Action::Play, 447 * SECOND);
        house.connect(0, 449 * SECOND, None);
        house.act(1, PartyInput::Finished, 450 * SECOND);
        assert_eq!(house.room(2).occurrence(), before);
        house.act(2, PartyInput::Finished, 451 * SECOND);
        for screen in [0, 1, 2] {
            let room = house.room(screen);
            assert!(room.media.is_some());
            assert_ne!(room.occurrence(), before);
            assert_eq!(room.members.len(), 3);
        }
    }
}

#[test]
fn an_end_that_crosses_the_controls_ends_nothing() {
    let item = title().item;
    let us = 30 * SECOND;
    for channel in TOGETHER {
        for action in [Action::Seek { item, us }, Action::Pause] {
            let mut house = House::together(channel);
            house.act(1, PartyInput::Withdraw, 400 * SECOND);
            let before = house.room(0).clone();
            house.control(0, action, 450 * SECOND);
            // The player was at the end before it heard of that.
            let request = PartyRequest::Finished {
                room: before.room,
                occurrence: before.occurrence().unwrap(),
                revision: before.revision,
            };
            let frame = ClientFrame::Intent {
                id: uuid(990),
                intent: Intent::Party { request },
            };
            let link = link(house.screens[0].link.unwrap());
            let t = 450 * SECOND;
            let effects = house.hub_step(Event::Frame { link, frame }, t);
            house.settle(effects, t);
            house.pass(600 * SECOND);
            let room = house.room(0);
            assert_eq!(room.occurrence(), before.occurrence());
            assert_eq!(room.members.len(), 1);
            // A channel still has its viewer, and a film can wait for it.
            let watching = house.hub.party_memberships().count();
            assert_eq!(watching, usize::from(channel.is_some()));
        }
    }
}

#[test]
fn a_title_that_ends_meanwhile_leads_to_the_next() {
    let mut house = House::party();
    let before = house.room(0).clone();
    house.stop(440 * SECOND);
    for screen in [0, 1] {
        house.act(screen, PartyInput::Finished, 458 * SECOND);
    }
    house.start(480 * SECOND);
    house.screens.iter_mut().for_each(|s| s.steps.clear());
    house.connect(0, 485 * SECOND, None);
    house.connect(1, 485 * SECOND, None);
    for screen in [0, 1] {
        let (effects, restart) = house.told(screen);
        assert!(matches!(effects[..], [PartyEffect::Load { .. }]));
        assert_eq!(restart, [PartyRestart::Kept]);
        let room = house.room(screen);
        assert_ne!(room.occurrence(), before.occurrence());
        assert!(room.programme.as_ref().unwrap().queue.is_empty());
        assert!(!house.screens[screen].client.view().browsing);
    }
}

#[test]
fn a_server_that_stops_between_two_titles_still_plays_the_next() {
    // The end was told, and nothing came of it any more.
    for first in [0, 1] {
        let mut house = House::party();
        let before = house.room(0).clone();
        house.pass(457 * SECOND);
        house.access = Access::Unknown;
        for screen in [1, 0] {
            house.act(screen, PartyInput::Finished, 458 * SECOND);
        }
        house.stop(459 * SECOND);
        house.start(480 * SECOND);
        house.access = Access::Granted;
        house.connect(first, 485 * SECOND, None);
        house.connect(1 - first, 486 * SECOND, None);
        for screen in [0, 1] {
            let room = house.room(screen);
            assert!(room.media.is_some());
            assert_ne!(room.occurrence(), before.occurrence());
            assert!(!house.screens[screen].client.view().browsing);
        }
    }

    // Somebody went back after the end here. That is not the end any more.
    let mut house = House::party();
    let before = house.room(0).clone();
    house.pass(457 * SECOND);
    house.access = Access::Silent;
    house.act(0, PartyInput::Finished, 457 * SECOND);
    let item = title().item;
    let back = Action::Seek { item, us: SECOND };
    house.control(1, back, 457 * SECOND);
    house.access = Access::Granted;
    house.stop(470 * SECOND);
    house.start(480 * SECOND);
    house.connect(0, 485 * SECOND, None);
    house.connect(1, 486 * SECOND, Some((30 * SECOND, true)));
    assert_eq!(house.room(1).occurrence(), before.occurrence());
    assert_eq!(house.scene(486 * SECOND), 30 * SECOND);
}

#[test]
fn a_check_that_fails_takes_nobody_out() {
    let mut house = House::party();
    house.pass(59 * SECOND);
    house.access = Access::Unknown;
    house.pass(5 * MINUTE);
    assert_eq!(house.room(0).members.len(), 2);
    assert_eq!(house.told(0), (vec![], vec![]));
    // One success is enough to begin anew.
    house.access = Access::Granted;
    house.pass(5 * MINUTE + 10 * SECOND);
    house.access = Access::Unknown;
    house.pass(11 * MINUTE);
    assert_eq!(house.room(0).members.len(), 2);
    // Access can be taken away meanwhile, so there is an end to it.
    house.pass(12 * MINUTE);
    for screen in [0, 1] {
        let view = house.screens[screen].client.view();
        assert!(view.current.is_none());
        assert_eq!(view.problem, Some(PartyProblem::Disconnected));
    }

    // A refusal counts at once.
    let mut house = House::party();
    house.pass(59 * SECOND);
    house.access = Access::Refused;
    house.pass(61 * SECOND);
    let view = house.screens[1].client.view();
    assert_eq!(view.problem, Some(PartyProblem::Unavailable));
}

#[test]
fn a_screen_comes_back_while_the_server_cannot_look() {
    let mut house = House::party();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.access = Access::Unknown;
    house.connect(0, 145 * SECOND, Some((187 * SECOND, true)));
    house.connect(1, 145 * SECOND, Some((187 * SECOND, true)));
    assert_eq!(house.told(1), (vec![], vec![PartyRestart::Kept]));
    assert_eq!(house.scene(145 * SECOND), 187 * SECOND);
    assert!(house.room(0).host());
    // The next look finds that the phone has no access any more.
    house.access = Access::Refused;
    house.pass(151 * SECOND);
    assert!(house.screens[1].client.view().current.is_none());

    // Nobody loses a seat who was back in time, and lost the connection
    // again before the answer.
    let mut house = House::party();
    house.lose(1, 60 * SECOND);
    house.access = Access::Silent;
    house.connect(1, 80 * SECOND, Some((122 * SECOND, true)));
    house.lose(1, 85 * SECOND);
    house.access = Access::Granted;
    house.connect(1, 110 * SECOND, Some((152 * SECOND, true)));
    assert_eq!(house.told(1), (vec![], vec![]));
    assert_eq!(house.room(1).members.len(), 2);

    // Somebody new is not let in on trust.
    let mut house = House::party();
    house.act(1, PartyInput::Withdraw, SECOND);
    house.access = Access::Unknown;
    house.request(1, join(), 2 * SECOND);
    let view = house.screens[1].client.view();
    assert!(view.current.is_none());
    assert_eq!(view.problem, Some(PartyProblem::Disconnected));
}

#[test]
fn the_next_title_waits_for_the_server() {
    let mut house = House::party();
    let before = house.room(0).clone();
    house.pass(458 * SECOND);
    house.access = Access::Unknown;
    house.act(0, PartyInput::Finished, 458 * SECOND);
    house.pass(480 * SECOND);
    assert_eq!(house.room(1).occurrence(), before.occurrence());
    assert!(!house.room(1).programme.as_ref().unwrap().blocked);
    house.access = Access::Granted;
    house.pass(482 * SECOND);
    assert_ne!(house.room(1).occurrence(), before.occurrence());
    assert!(house.room(1).media.is_some());

    let mut house = House::party();
    house.pass(458 * SECOND);
    house.access = Access::Unknown;
    house.act(0, PartyInput::Finished, 458 * SECOND);
    house.pass(489 * SECOND);
    let programme = house.room(1).programme.clone().unwrap();
    assert!(programme.blocked && programme.occurrence.is_none());
    assert_eq!(programme.queue.len(), 1);
}

#[test]
fn the_next_programme_of_a_channel_waits_for_the_server() {
    for channel in [Channel::Shared, Channel::Private, Channel::Playlist] {
        let ended = |access| {
            let mut house = House::on_channel(channel);
            let before = house.room(0).occurrence();
            house.pass(458 * SECOND);
            house.access = access;
            house.act(0, PartyInput::Finished, 458 * SECOND);
            (house, before)
        };
        let (mut house, before) = ended(Access::Unknown);
        house.pass(480 * SECOND);
        assert_eq!(house.room(1).occurrence(), before);
        house.access = Access::Granted;
        house.pass(482 * SECOND);
        for screen in [0, 1] {
            let room = house.room(screen);
            assert_eq!(room.members.len(), 2);
            assert!(room.media.is_some());
            assert_ne!(room.occurrence(), before);
        }

        // Nobody has anything to see meanwhile, so there is an end to it.
        let (mut house, _) = ended(Access::Unknown);
        house.pass(487 * SECOND);
        assert!(house.screens[1].client.view().current.is_some());
        house.pass(488 * SECOND);
        let view = house.screens[1].client.view();
        assert!(view.current.is_none());
        assert_eq!(view.problem, Some(PartyProblem::Ended));
        // A refusal counts at once.
        let (house, _) = ended(Access::Refused);
        assert!(house.screens[1].client.view().current.is_none());

        // Whoever told of the end is gone before there is an answer, so the
        // other screen asks.
        let (mut house, before) = ended(Access::Silent);
        house.lose(0, 459 * SECOND);
        house.answer(Access::Granted, 461 * SECOND);
        assert_ne!(house.room(1).occurrence(), before);
        // Both are, so the first one back does.
        let (mut house, before) = ended(Access::Silent);
        house.lose(0, 459 * SECOND);
        house.lose(1, 459 * SECOND);
        house.access = Access::Granted;
        house.connect(1, 470 * SECOND, None);
        house.pass(472 * SECOND);
        assert_ne!(house.room(1).occurrence(), before);
        assert!(!house.screens[1].client.view().reconnecting);
        assert!(house.looking.is_empty());
    }
}

#[test]
fn a_group_follows_its_host_as_soon_as_the_server_can_look() {
    let mut house = House::on_channel(Channel::Hosted);
    let before = house.room(1).clone();
    house.pass(100 * SECOND);
    house.access = Access::Unknown;
    // The host plays something else, and then something else again.
    house.launch = 67;
    house.pass(110 * SECOND);
    house.launch = 68;
    house.pass(125 * SECOND);
    house.access = Access::Granted;
    house.pass(3 * MINUTE);
    assert_eq!(house.told(1), (vec![], vec![]));
    assert_eq!(house.room(1).room, before.room);
    assert_eq!(house.scene(3 * MINUTE), 42 * SECOND + 3 * MINUTE);

    // Its connection breaks just then.
    house.access = Access::Silent;
    house.launch = 69;
    house.pass(182 * SECOND);
    house.lose(0, 183 * SECOND);
    house.access = Access::Granted;
    house.connect(0, 190 * SECOND, None);
    house.pass(5 * MINUTE);
    assert_eq!(house.told(1), (vec![], vec![]));
    assert_eq!(house.room(1).room, before.room);
}

#[test]
fn a_host_that_is_away_for_a_moment_costs_nobody_the_group() {
    // Every minute the server looks whether the guest may still watch.
    let mut house = House::on_channel(Channel::Hosted);
    house.lose(0, 58 * SECOND);
    house.connect(0, 66 * SECOND, None);
    // Then both of them are away, and the guest is back first.
    house.lose(0, 90 * SECOND);
    house.lose(1, 90 * SECOND);
    house.connect(1, 93 * SECOND, Some((135 * SECOND, true)));
    house.connect(0, 97 * SECOND, None);
    house.pass(5 * MINUTE);
    assert_eq!(house.told(1), (vec![], vec![]));
    assert_eq!(house.scene(5 * MINUTE), 42 * SECOND + 5 * MINUTE);

    // Without a player to follow there is no group.
    house.lose(0, 5 * MINUTE);
    house.pass(5 * MINUTE + 10 * SECOND);
    assert_eq!(house.told(1).0, []);
    house.pass(5 * MINUTE + 20 * SECOND);
    assert_eq!(house.told(1).0, [PartyEffect::Stop]);
}

#[test]
fn what_cannot_be_a_party_harms_no_other() {
    let mut house = House::party();
    house.stop(100 * SECOND);
    let (room, good) = house.saved.pop_first().unwrap();
    let mut other: serde_json::Value = serde_json::from_str(&good).unwrap();
    other["room"] = serde_json::to_value(uuid(11)).unwrap();
    // The same two screens cannot sit in two parties.
    let twice = other.to_string();
    other["room"] = serde_json::to_value(uuid(12)).unwrap();
    other["seats"] = serde_json::json!([]);
    let empty = other.to_string();
    let mut old: serde_json::Value = serde_json::from_str(&good).unwrap();
    old["room"] = serde_json::to_value(uuid(9)).unwrap();
    old["expires_unix_ms"] = 1.into();
    house.saved.insert(uuid(9), old.to_string());
    house.saved.insert(room, good);
    house.saved.insert(uuid(11), twice);
    house.saved.insert(uuid(12), empty);
    house.start(140 * SECOND);
    assert_eq!(house.saved.keys().collect::<Vec<_>>(), [&room]);
    house.connect(0, 145 * SECOND, Some((187 * SECOND, true)));
    assert_eq!(house.room(0).room, room);
}

#[test]
fn groups_on_a_channel_go_on_as_well() {
    for channel in [Channel::Shared, Channel::Private, Channel::Playlist] {
        let mut house = House::on_channel(channel);
        let before = house.room(1).clone();
        house.stop(100 * SECOND);
        house.start(140 * SECOND);
        let mut place = Some((187 * SECOND, true));
        if channel == Channel::Playlist {
            // It knows the track under another kind of name.
            place = None;
        }
        house.connect(0, 145 * SECOND, place);
        house.connect(1, 150 * SECOND, place);
        for screen in [0, 1] {
            assert_eq!(house.told(screen), (vec![], vec![PartyRestart::Kept]));
            let room = house.room(screen);
            assert_eq!(room.room, before.room);
            assert_eq!(room.live(), before.live());
            assert_eq!(room.occurrence(), before.occurrence());
            assert_eq!(room.members.len(), 2);
        }
        assert_eq!(house.scene(150 * SECOND), 192 * SECOND);
        // Its progress belongs to the same play, and one screen saves it.
        let seats = [0, 1].map(|i| {
            house
                .hub
                .channel_screen(device(house.screens[i].n))
                .expect("a seat on the channel")
        });
        assert_eq!(seats.iter().filter(|s| s.checkpoint).count(), 1);
        assert_eq!(
            seats[0].private_room,
            (channel == Channel::Private).then_some(before.room)
        );
        house.pass(10 * MINUTE);
        assert_eq!(house.room(1).members.len(), 2);
    }
}

#[test]
fn a_group_waits_for_the_host_of_its_channel() {
    // The guest is back first.
    let mut house = House::on_channel(Channel::Hosted);
    let before = house.room(1).clone();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.connect(1, 145 * SECOND, Some((187 * SECOND, true)));
    house.pass(160 * SECOND);
    assert_eq!(house.told(1), (vec![], vec![PartyRestart::Kept]));
    house.connect(0, 160 * SECOND, None);
    house.pass(5 * MINUTE);
    assert_eq!(house.told(1), (vec![], vec![]));
    let room = house.room(1).clone();
    assert_eq!((room.room, room.live()), (before.room, before.live()));
    let at = room.timeline.position_at(house.now(5 * MINUTE).us);
    assert_eq!(at, 42 * SECOND + 5 * MINUTE);
    assert!(house.screens[0].client.publishing());

    // The host is.
    let mut house = House::on_channel(Channel::Hosted);
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.connect(0, 145 * SECOND, None);
    house.pass(150 * SECOND);
    house.connect(1, 150 * SECOND, Some((192 * SECOND, true)));
    assert_eq!(house.told(1), (vec![], vec![PartyRestart::Kept]));

    // The host does not come back at all.
    let mut house = House::on_channel(Channel::Hosted);
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.connect(1, 145 * SECOND, Some((187 * SECOND, true)));
    house.pass(259 * SECOND);
    assert_eq!(house.told(1), (vec![], vec![PartyRestart::Kept]));
    house.pass(260 * SECOND);
    assert_eq!(house.told(1).0, [PartyEffect::Stop]);
    assert!(house.saved.is_empty());

    // A group that began on the channel since then waits for nobody.
    let mut house = House::on_channel(Channel::Hosted);
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.connect(1, 145 * SECOND, Some((187 * SECOND, true)));
    house.act(1, PartyInput::Withdraw, 150 * SECOND);
    assert!(house.saved.is_empty());
    house.channel = Some(Channel::Shared);
    house.request(1, watch(88), 151 * SECOND);
    let room = house.room(1).room;
    house.pass(5 * MINUTE);
    assert_eq!(house.room(1).room, room);
}

#[test]
fn a_host_has_several_ways_back_to_its_group() {
    // Its app was closed, so it opens the channel again.
    let mut house = House::on_channel(Channel::Hosted);
    let before = house.room(1).clone();
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.connect(1, 145 * SECOND, Some((187 * SECOND, true)));
    house.relaunch(0);
    house.connect(0, 200 * SECOND, None);
    house.request(0, watch(88), 201 * SECOND);
    house.pass(5 * MINUTE);
    assert!(house.screens[0].client.publishing());
    assert_eq!(house.told(1), (vec![], vec![PartyRestart::Kept]));
    assert_eq!(house.room(1).room, before.room);
    assert_eq!(house.scene(5 * MINUTE), 42 * SECOND + 5 * MINUTE);

    // The server cannot look at first whether it may present the channel.
    let mut house = House::on_channel(Channel::Hosted);
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.connect(1, 145 * SECOND, Some((187 * SECOND, true)));
    house.access = Access::Unknown;
    house.connect(0, 160 * SECOND, None);
    // Meanwhile its player starts anew.
    house.pass(170 * SECOND);
    house.launch = 67;
    house.pass(180 * SECOND);
    house.access = Access::Granted;
    house.pass(186 * SECOND);
    assert!(house.screens[0].client.publishing());
    assert_eq!(house.scene(186 * SECOND), 228 * SECOND);
    house.pass(5 * MINUTE);
    assert_eq!(house.told(1), (vec![], vec![PartyRestart::Kept]));

    // It watches something else now, so nobody waits for it any longer.
    let mut house = House::on_channel(Channel::Hosted);
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.connect(1, 145 * SECOND, Some((187 * SECOND, true)));
    house.relaunch(0);
    house.connect(0, 160 * SECOND, None);
    assert_eq!(house.told(1), (vec![], vec![PartyRestart::Kept]));
    house.request(0, watch(89), 161 * SECOND);
    assert_eq!(house.told(1).0, [PartyEffect::Stop]);
}

#[test]
fn a_group_that_nobody_comes_back_to_keeps_nobody_from_a_channel() {
    // The TV stays off. An account watches one private channel at a time, and
    // the phone waits half a minute for the TV.
    let mut house = House::on_channel(Channel::Private);
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.relaunch(1);
    house.connect(1, 145 * SECOND, None);
    house.request(1, watch(89), 146 * SECOND);
    house.pass(169 * SECOND);
    assert!(house.screens[1].client.view().joining);
    house.pass(171 * SECOND);
    assert_eq!(house.room(1).live().unwrap().channel, uuid(89));
    assert_eq!(house.saved.len(), 1);
    house.connect(0, 200 * SECOND, Some((242 * SECOND, true)));
    assert_eq!(house.told(0).1, [PartyRestart::Lost]);

    // It is back, so the phone does not take the account away from it.
    let mut house = House::on_channel(Channel::Private);
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.connect(0, 144 * SECOND, Some((186 * SECOND, true)));
    house.relaunch(1);
    house.connect(1, 145 * SECOND, None);
    house.request(1, watch(89), 146 * SECOND);
    let view = house.screens[1].client.view();
    assert_eq!(view.problem, Some(PartyProblem::Busy));
    assert_eq!(house.room(0).live().unwrap().channel, uuid(88));

    // It comes back while the phone waits, and the server takes its time.
    let mut house = House::on_channel(Channel::Private);
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.relaunch(1);
    house.connect(1, 145 * SECOND, None);
    house.request(1, watch(89), 146 * SECOND);
    house.pass(165 * SECOND);
    house.access = Access::Silent;
    house.connect(0, 166 * SECOND, Some((208 * SECOND, true)));
    house.pass(171 * SECOND);
    assert_eq!(house.looking.len(), 2);
    house.looking.reverse();
    house.answer(Access::Granted, 172 * SECOND);
    house.pass(175 * SECOND);
    assert_eq!(house.told(0), (vec![], vec![PartyRestart::Kept]));
    assert_eq!(house.room(0).live().unwrap().channel, uuid(88));
    let view = house.screens[1].client.view();
    assert_eq!(view.problem, Some(PartyProblem::Busy));

    // Somebody else waits for the group on a channel, and starts it after
    // half a minute without one.
    let mut house = House::on_channel(Channel::Hosted);
    house.stop(100 * SECOND);
    house.start(140 * SECOND);
    house.relaunch(1);
    house.screens[1].n = 4;
    house.connect(1, 145 * SECOND, None);
    house.request(1, watch(88), 146 * SECOND);
    house.pass(169 * SECOND);
    assert!(house.screens[1].client.view().joining);
    house.pass(171 * SECOND);
    assert!(house.screens[1].client.publishing());
    assert!(house.saved.is_empty());

    // A guest or the host is about to come back by then, so the group stays.
    for (first, second) in [(0, 1), (1, 0)] {
        let mut house = House::on_channel(Channel::Hosted);
        let before = house.room(1).room;
        house.stop(100 * SECOND);
        house.start(140 * SECOND);
        house.screens.push(Screen::new(4));
        house.connect(2, 145 * SECOND, None);
        house.request(2, watch(88), 146 * SECOND);
        house.pass(164 * SECOND);
        house.access = Access::Silent;
        house.connect(first, 165 * SECOND, None);
        house.answer(Access::Granted, 172 * SECOND);
        house.connect(second, 180 * SECOND, None);
        house.pass(4 * MINUTE);
        assert!(house.screens[0].client.publishing());
        assert_eq!(house.told(1), (vec![], vec![PartyRestart::Kept]));
        for guest in [1, 2] {
            assert_eq!(house.room(guest).room, before);
            assert_eq!(house.room(guest).members.len(), 3);
        }
    }
}
