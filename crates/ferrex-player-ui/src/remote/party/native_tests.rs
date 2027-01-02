//! Two independent decoder owners on a private display, joined through the
//! real hub with delayed in-memory delivery. Only the guest streams its file.
//! WebSocket admission and file access have a separate server contract test.
use super::*;
use ferrex_core::player_prelude::{LibraryId, MediaFile};
use ferrex_player_playback::{
    contract::{BackendRequest, PlaybackSource},
    video::open_playback_session,
};
use ferrex_remote_core::{
    Effect, Event, HubCore, LinkId, Now,
    hub::{
        ChannelAuthority, ChannelCheck, ChannelGrant, LiveChannel, PartyGrant,
        PartyLookup,
    },
};
mod stream;

struct Pair {
    same_account: bool,
    /// Both screens are on the network of the server.
    home: bool,
    private_channel: bool,
    /// The clock of a hub starts with it, and the wall clock goes on.
    started: Instant,
    wall: Instant,
    devices: [Box<State>; 2],
    hub: HubCore,
    links: [LinkId; 2],
    uplink: [VecDeque<(Instant, Event)>; 2],
    downlink: [VecDeque<(Instant, ServerFrame)>; 2],
    media: PartyMedia,
}

async fn screen(file: &MediaFile, url: url::Url, volume: f64) -> Box<State> {
    screen_at(file, url, volume, Duration::ZERO).await
}

async fn screen_at(
    file: &MediaFile,
    url: url::Url,
    volume: f64,
    position: Duration,
) -> Box<State> {
    let mut state = Box::new(
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await,
    );
    let source = PlaybackSource::new(url);
    let mut video = open_playback_session(
        &source,
        position,
        SessionGeneration::INITIAL,
        BackendRequest::NativeWindowProbe,
    )
    .expect("private display and libmpv required");
    video.set_volume(volume);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        video.synchronize_snapshot();
        let snapshot = video.snapshot();
        assert!(
            Instant::now() < deadline,
            "decoder failed to start: {:?} error={:?} time={:?}",
            snapshot.state,
            snapshot.last_error,
            snapshot.position
        );
        if video.has_video() && snapshot.state == Native::Paused {
            break;
        }
        if video.has_video() && snapshot.state == Native::Playing {
            video.set_paused(true);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    state.domains.ui.state.view = crate::domains::ui::types::ViewState::Player;
    let p = &mut state.domains.player.state;
    p.current_media_id = Some(file.media_id);
    p.current_media = Some(file.clone());
    p.current_source = Some(source);
    p.volume = volume;
    p.playback_attempt = 1;
    p.playback_generation = SessionGeneration::INITIAL;
    p.video_opt = Some(video);
    drop(crate::remote::update(&mut state, Message::Connected));
    state
}

impl Pair {
    fn new(
        devices: [Box<State>; 2],
        file: &MediaFile,
        same_account: bool,
    ) -> Self {
        Self {
            same_account,
            home: false,
            private_channel: false,
            started: Instant::now(),
            wall: Instant::now(),
            devices,
            hub: HubCore::new(Uuid::new_v4()),
            links: [LinkId(Uuid::new_v4()), LinkId(Uuid::new_v4())],
            uplink: Default::default(),
            downlink: Default::default(),
            media: PartyMedia {
                item: *file.media_id.as_uuid(),
                file: file.id,
                episode: matches!(file.media_id, MediaID::Episode(_)),
                title: Text::new("Synthetic").unwrap(),
                duration_us: None,
            },
        }
    }
    async fn same_account() -> Self {
        let item = MovieID::new_uuid();
        let file = MediaFile::new(
            MediaID::Movie(item),
            std::env::var_os("FERREX_TRANSFER_SMOKE_MEDIA")
                .unwrap()
                .into(),
            LibraryId(Uuid::new_v4()),
        )
        .unwrap();
        let local = url::Url::from_file_path(&file.path).unwrap();
        let devices = [
            screen(&file, local.clone(), 0.34).await,
            screen(&file, local, 0.76).await,
        ];
        Self::new(devices, &file, true)
    }

    // In the native fixture the library has one exact copy. Keep its
    // screening stable across both admissions and access refreshes.
    fn programme(&self, lookup: &PartyLookup) -> Option<ChannelGrant> {
        const OCCURRENCE: Uuid = Uuid::from_u128(101);
        match lookup {
            PartyLookup::Admission {
                target: Some(t), ..
            } => {
                assert_eq!(*t, self.media.target());
                None
            }
            PartyLookup::Channel {
                channel, action, ..
            } if *action == (ChannelCheck::Tune { alone: false })
                || *action
                    == (ChannelCheck::Current {
                        occurrence: OCCURRENCE,
                    }) =>
            {
                Some(ChannelGrant::Programme {
                    live: Box::new(LiveChannel {
                        link: ChannelLink {
                            next_turn: false,
                            playlist: None,
                            channel: *channel,
                            previous: false,
                            next: false,
                        },
                        title: Text::new("Movie night").unwrap(),
                        occurrence: OCCURRENCE,
                        record_history: true,
                        authority: if self.private_channel {
                            ChannelAuthority::Private {
                                account: Uuid::from_u128(10),
                            }
                        } else {
                            ChannelAuthority::Shared
                        },
                    }),
                    media: self.media.clone(),
                    position_us: 2_000_000,
                })
            }
            _ => panic!("unexpected access check {lookup:?}"),
        }
    }

    fn drive(&mut self) {
        // At home a few milliseconds count. A message then arrives when it is
        // due, and not when this loop, which also runs both players, gets to
        // it. The real sockets have tasks of their own for that.
        let home = self.home;
        let due = move |at: Instant| if home { at } else { Instant::now() };
        let mut events = VecDeque::from([(Instant::now(), Event::Tick)]);
        for i in 0..self.devices.len() {
            let now = Instant::now();
            while self.downlink[i].front().is_some_and(|(at, _)| *at <= now) {
                let (at, frame) = self.downlink[i].pop_front().unwrap();
                self.receive(i, frame, due(at));
            }
            while self.uplink[i].front().is_some_and(|(at, _)| *at <= now) {
                let (at, event) = self.uplink[i].pop_front().unwrap();
                events.push_back((due(at), event));
            }
            let link = self.links[i];
            let delay = self.delay(i, false);
            let state = &mut self.devices[i];
            drop(crate::remote::tick(state));
            let mut rx = state.remote.rx.try_lock().unwrap();
            while let Ok(frame) = rx.try_recv() {
                let sent = match &frame {
                    ClientFrame::Ping { c0, .. } if home => {
                        state.remote.clock_start + Duration::from_micros(*c0)
                    }
                    _ => Instant::now(),
                };
                self.uplink[i].push_back((
                    sent + delay,
                    match frame {
                        ClientFrame::Hello(hello) => Event::Connect {
                            key: DeviceKey {
                                account_id: Uuid::from_u128(
                                    if self.same_account {
                                        10
                                    } else {
                                        10 + i as u128
                                    },
                                ),
                                client_device_id: Uuid::from_u128(
                                    20 + i as u128,
                                ),
                            },
                            link,
                            hello,
                        },
                        frame => Event::Frame { link, frame },
                    },
                ));
            }
        }
        while let Some((at, event)) = events.pop_front() {
            let now = Now {
                us: at.saturating_duration_since(self.started).as_micros()
                    as u64,
                ..self.now()
            };
            for effect in self.hub.step(event, now) {
                match effect {
                    Effect::CheckParty { link, check } => {
                        let live = self.programme(&check.lookup);
                        let access = Event::PartyAccess {
                            link,
                            check,
                            grant: Some(Box::new(PartyGrant {
                                media: live
                                    .is_none()
                                    .then(|| self.media.clone()),
                                live,
                                page: None,
                                visible: vec![],
                                channel: None,
                                position_us: 0,
                                can_host: true,
                                can_join: true,
                                name: Text::new("Viewer").unwrap(),
                                member: Uuid::new_v4(),
                                room: Uuid::new_v4(),
                                code: Text::new("ABC234").unwrap(),
                            })),
                        };
                        events.push_back((Instant::now(), access));
                    }
                    Effect::Send { link, frame } => {
                        let Some(index) =
                            self.links.iter().position(|id| *id == link)
                        else {
                            continue;
                        };
                        let delay = self.delay(index, true);
                        self.downlink[index]
                            .push_back((due(at) + delay, frame));
                    }
                    Effect::Roster { link, roster } => {
                        if self.same_account
                            && let Some(index) =
                                self.links.iter().position(|id| *id == link)
                        {
                            let delay = self.delay(index, true);
                            self.downlink[index].push_back((
                                Instant::now() + delay,
                                ServerFrame::Roster(roster),
                            ));
                        }
                    }
                    Effect::Close { link } => {
                        assert!(!self.links.contains(&link), "link closed")
                    }
                }
            }
        }
    }

    fn now(&self) -> Now {
        Now {
            us: self.started.elapsed().as_micros() as u64,
            unix_ms: self.wall.elapsed().as_millis() as u64,
        }
    }

    /// Another server takes over, with what this one had stored or without.
    /// Neither screen has found it yet.
    fn restart(&mut self, stored: bool) {
        for state in &mut self.devices {
            let frame = ServerFrame::Error {
                code: ErrorCode::ServerRestarting,
            };
            let received = Instant::now();
            drop(crate::remote::update(
                state,
                Message::Wire { frame, received },
            ));
            drop(crate::remote::update(state, Message::Disconnected));
        }
        let now = self.now();
        let saved = self.hub.changed_parties(now);
        self.uplink = Default::default();
        self.downlink = Default::default();
        self.links = [LinkId(Uuid::new_v4()), LinkId(Uuid::new_v4())];
        self.hub = HubCore::new(Uuid::new_v4());
        self.started = Instant::now();
        if stored {
            let saved = saved.into_iter().filter_map(|(_, party)| party);
            let now = self.now();
            self.hub.restore_parties(saved.collect(), now);
        }
    }

    /// Both films run, can be heard, and nothing covers them.
    fn undisturbed(&self) {
        for (i, state) in self.devices.iter().enumerate() {
            let output =
                state.domains.player.state.playback_snapshot().unwrap();
            assert_eq!(output.state, Native::Playing, "screen {i}");
            assert!(!state.remote.muted_output, "screen {i}");
            assert!(!is_open(state), "screen {i}");
            assert!(!state.remote.controller.open, "screen {i}");
        }
    }

    // FIFO transport with unlike uplink and downlink latency plus jitter.
    // Timestamp the delivered Pong at the receiver, as the socket does.
    fn delay(&self, index: usize, down: bool) -> Duration {
        if self.home {
            let micros = 800 + self.started.elapsed().as_micros() % 1_700;
            return Duration::from_micros(micros as u64);
        }
        let one_way = match (index, down) {
            (0, false) => 5,
            (0, true) => 10,
            (_, false) => 45,
            (_, true) => 65,
        };
        Duration::from_millis(
            one_way + (self.started.elapsed().as_micros() % 15) as u64,
        )
    }

    fn receive(&mut self, index: usize, frame: ServerFrame, received: Instant) {
        let state = &mut self.devices[index];
        let loading = index == 1
            || matches!(
                &frame, ServerFrame::Party(PartyEvent::Joined { snapshot, .. })
                    if snapshot.live().is_some()
            );
        if loading
            && current(state).is_none()
            && let ServerFrame::Party(event @ PartyEvent::Joined { .. }) = frame
        {
            // The test file is already open. A channel's first screen
            // gets the same load request as a guest joining later.
            let now = state.remote.us(Instant::now());
            let change = state
                .remote
                .party
                .client
                .step(PartyInput::Received { event }, now);
            assert!(
                matches!(change.effect, Some(PartyEffect::Load { media, .. }) if media == self.media)
            );
            assert_eq!(source(state), Some(self.media.target()));
            bind(state);
        } else {
            drop(crate::remote::update(
                state,
                Message::Wire { frame, received },
            ));
        }
    }

    async fn run_for(&mut self, duration: Duration) {
        let end = Instant::now() + duration;
        while Instant::now() < end {
            self.drive();
            let pause = if self.home { 1 } else { 8 };
            tokio::time::sleep(Duration::from_millis(pause)).await;
        }
    }

    /// How far the sound of the two is apart over ten seconds, in
    /// milliseconds, by their own players and the clock of the hub. Once they
    /// have caught up, their speed stays what it is.
    async fn apart(&mut self, caught_up: bool) -> Vec<f64> {
        let mut apart = Vec::new();
        for _ in 0..200 {
            self.run_for(Duration::from_millis(50)).await;
            let [first, second] = [0, 1].map(|i| {
                let state = &self.devices[i];
                let player = &state.domains.player.state;
                let snapshot = player.playback_snapshot().unwrap();
                assert_eq!(snapshot.state, Native::Playing, "screen {i}");
                assert!(!caught_up || snapshot.speed == 1.0, "screen {i}");
                let sample = snapshot.native_sample.as_ref().unwrap();
                let at = sample.sampled_at.duration_since(self.started);
                let timeline = current(state).unwrap().timeline;
                sample.position.as_micros() as f64
                    - timeline.position_at(at.as_micros() as u64) as f64
            });
            apart.push((first - second).abs() / 1e3);
        }
        apart.sort_by(f64::total_cmp);
        // By how much each of them misjudges the clock of the hub.
        let now = Instant::now();
        let clocks = self.devices.each_ref().map(|state| {
            let owner = &state.remote;
            let known = owner.clock.server_us(owner.us(now)).unwrap() as i64;
            known - now.duration_since(self.started).as_micros() as i64
        });
        eprintln!("clocks off by {clocks:?} us");
        apart
    }

    async fn starve_guest(&mut self, resume: tokio::sync::watch::Sender<bool>) {
        // Wait for the real decoder to run out of bytes, including the
        // health report travelling back to the other screen.
        let deadline = Instant::now() + Duration::from_secs(14);
        while !current(&self.devices[0])
            .unwrap()
            .members
            .iter()
            .any(|m| !m.yours && m.health == PartyHealth::Buffering)
        {
            assert!(Instant::now() < deadline, "guest never reported underrun");
            self.run_for(Duration::from_millis(30)).await;
        }
        let host_position = |pair: &Self| {
            pair.devices[0]
                .domains
                .player
                .state
                .playback_snapshot()
                .unwrap()
                .position
        };
        let start = host_position(self);
        for _ in 0..30 {
            self.run_for(Duration::from_millis(100)).await;
            assert!(current(&self.devices[0]).unwrap().timeline.rate_ppm > 0);
            assert!(!self.devices[1].remote.muted_output);
        }
        let travelled = host_position(self).saturating_sub(start);
        let stalled = self.devices[1]
            .domains
            .player
            .state
            .playback_snapshot()
            .unwrap();
        eprintln!(
            "underrun host_travel={travelled:?} guest_state={:?}",
            stalled.state
        );
        assert!(travelled > Duration::from_millis(2500));
        assert_eq!(stalled.state, Native::Buffering);
        resume.send_replace(true);
        self.run_for(Duration::from_secs(7)).await;
        self.measure("recovered_stream", true).await;
    }

    async fn measure(&mut self, label: &str, playing: bool) {
        let end = Instant::now() + Duration::from_secs(1);
        let mut errors = Vec::new();
        let mut last = [None; 2];
        while Instant::now() < end {
            self.drive();
            let mut offsets = [0i64; 2];
            let mut fresh = true;
            for (i, state) in self.devices.iter().enumerate() {
                let snapshot =
                    state.domains.player.state.playback_snapshot().unwrap();
                assert_eq!(
                    snapshot.state,
                    if playing {
                        Native::Playing
                    } else {
                        Native::Paused
                    },
                    "{label} screen {i}"
                );
                let sample =
                    snapshot.native_sample.as_ref().expect("decoder read");
                if last[i] == Some(sample.sampled_at) {
                    fresh = false;
                }
                let room = current(state).unwrap();
                assert_eq!(room.members.len(), 2);
                assert_eq!(room.timeline.rate_ppm > 0, playing);
                // Ground truth is the hub clock, independent of each
                // client's estimated offset over its simulated network.
                let at = sample
                    .sampled_at
                    .saturating_duration_since(self.started)
                    .as_micros() as u64;
                offsets[i] = sample.position.as_micros() as i64
                    - room.timeline.position_at(at) as i64;
            }
            if fresh {
                if errors.is_empty() {
                    eprintln!("{label} first_offsets_us={offsets:?}");
                }
                for (i, state) in self.devices.iter().enumerate() {
                    last[i] = Some(
                        state
                            .domains
                            .player
                            .state
                            .playback_snapshot()
                            .unwrap()
                            .native_sample
                            .as_ref()
                            .unwrap()
                            .sampled_at,
                    );
                }
                // Check the pair and the shared anchor. Two stuck decoders
                // at the same incorrect position must not pass.
                errors.push(
                    offsets[0]
                        .abs_diff(offsets[1])
                        .max(offsets[0].unsigned_abs())
                        .max(offsets[1].unsigned_abs()),
                );
            }
            tokio::time::sleep(Duration::from_millis(8)).await;
        }
        errors.sort_unstable();
        assert!(errors.len() >= 6, "{label}: too few independent reads");
        let p95 = errors[(errors.len() - 1) * 95 / 100];
        eprintln!(
            "{label} measured_pairs={} p95_us={p95} max_us={}",
            errors.len(),
            errors.last().unwrap()
        );
        assert!(p95 < 125_000, "{label}: {errors:?}");
    }
}

#[tokio::test]
#[ignore = "requires isolated display, libmpv and FERREX_TRANSFER_SMOKE_MEDIA"]
async fn watch_party_host_installs_the_selected_stream_on_the_first_attempt() {
    let mut state = load_tests::admitted_replacement(true).await;
    let path = std::env::var_os("FERREX_TRANSFER_SMOKE_MEDIA").unwrap();
    let source = PlaybackSource::new(url::Url::from_file_path(path).unwrap());
    let p = &mut state.domains.player.state;
    p.backend_request = BackendRequest::NativeWindowProbe;
    let attempt = p.playback_attempt;
    let old = p.playback_generation;
    drop(player(
        &mut state,
        PlayerMessage::StreamSourceResolved {
            attempt,
            result: Ok(source),
        },
    ));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let p = &mut state.domains.player.state;
        p.video_opt
            .as_mut()
            .expect("selected stream")
            .synchronize_snapshot();
        let snapshot = p.playback_snapshot().unwrap();
        let ready = snapshot.state == Native::Paused
            && snapshot.position.as_secs_f64() > 9.0;
        assert!(Instant::now() < deadline, "unexpected output: {snapshot:?}");
        tick(&mut state, &mut vec![]);
        assert!(watching(&state), "host left playback");
        if ready && let Some(output) = &state.remote.party.bound {
            assert_ne!(output.generation, old);
            assert_eq!(output.attempt, attempt);
            assert!(same_output(&state, output));
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

/// Channel selection has no handoff confirmation or caller-supplied code.
/// The second output follows the first, then controls it and leaves.
#[tokio::test]
#[ignore = "requires libmpv, FERREX_TEST_NULL_OUTPUT=1 and at least 30 s of FERREX_TRANSFER_SMOKE_MEDIA"]
async fn shared_channel_joins_two_native_screens_on_one_account() {
    let mut pair = Pair::same_account().await;
    let channel = Uuid::new_v4();
    let tune = PartyRequest::WatchChannel {
        channel,
        alone: false,
    };
    let playing_position = |state: &State| {
        let output = state.domains.player.state.playback_snapshot().unwrap();
        assert_eq!(output.state, Native::Playing);
        output.position
    };
    pair.run_for(Duration::from_millis(650)).await;
    drop(request(&mut pair.devices[0], tune.clone()));
    pair.run_for(Duration::from_secs(4)).await;
    let first = current(&pair.devices[0]).expect("first channel screen");
    let room = first.room;
    assert_eq!(first.live().unwrap().channel, channel);
    let before = playing_position(&pair.devices[0]);
    assert!(before > Duration::from_secs(2));

    drop(request(&mut pair.devices[1], tune));
    pair.run_for(Duration::from_secs(6)).await;
    for state in &pair.devices {
        let joined = current(state).expect("same account joined");
        assert_eq!(joined.room, room);
        assert!(joined.can_control() && joined.code.is_none());
        assert!(playing_position(state) > before + Duration::from_secs(4));
        assert!(!controller::confirming(state));
    }
    pair.measure("channel_join", true).await;
    drop(intercept(&mut pair.devices[1], &PlayerMessage::Pause).unwrap());
    pair.run_for(Duration::from_secs(2)).await;
    pair.measure("channel_pause", false).await;
    drop(intercept(&mut pair.devices[1], &PlayerMessage::Play).unwrap());
    pair.run_for(Duration::from_secs(4)).await;
    pair.measure("channel_resume", true).await;

    let before = playing_position(&pair.devices[0]);
    drop(update(&mut pair.devices[1], Input::Leave));
    pair.run_for(Duration::from_secs(2)).await;
    assert!(current(&pair.devices[1]).is_none());
    let remaining = current(&pair.devices[0]).unwrap();
    assert_eq!(remaining.room, room);
    assert_eq!(remaining.members.len(), 1);
    assert!(
        playing_position(&pair.devices[0]) > before + Duration::from_secs(1)
    );
}

/// Two screens of one account play in one room. What is left once both have
/// caught up with the party is an echo there. They close it without a jump
/// and at a speed that nobody sees.
#[tokio::test]
#[ignore = "requires libmpv, FERREX_TEST_NULL_OUTPUT=1 and at least 110 s of FERREX_TRANSFER_SMOKE_MEDIA with sound"]
async fn two_native_screens_in_one_room_are_heard_as_one() {
    let mut pair = Pair::same_account().await;
    pair.home = true;
    let tune = PartyRequest::WatchChannel {
        channel: Uuid::new_v4(),
        alone: false,
    };
    pair.run_for(Duration::from_millis(650)).await;
    drop(request(&mut pair.devices[0], tune.clone()));
    pair.run_for(Duration::from_secs(4)).await;
    assert!(!current(&pair.devices[0]).unwrap().near, "nobody else yet");
    drop(request(&mut pair.devices[1], tune));
    pair.run_for(Duration::from_secs(6)).await;
    assert!(pair.devices.iter().all(|s| current(s).unwrap().near));
    let joined = pair.apart(false).await;
    pair.run_for(Duration::from_secs(60)).await;
    let settled = pair.apart(true).await;
    eprintln!(
        "apart by {:.2} ms after joining, by {:.2} ms a minute later, 95 % within {:.2}",
        joined[100], settled[100], settled[190]
    );
    pair.undisturbed();
    assert!(settled[190] < 3.0, "{settled:?}");

    // Alone again, there is nobody to keep in step with.
    drop(update(&mut pair.devices[1], Input::Leave));
    pair.run_for(Duration::from_secs(1)).await;
    assert!(!current(&pair.devices[0]).unwrap().near);
}

/// Route from the actual private-channel controller, then retire the
/// original decoder. A new load, invitation or solo transfer is unnecessary
/// on the surviving screen.
#[tokio::test]
#[ignore = "requires isolated display, libmpv and FERREX_TRANSFER_SMOKE_MEDIA"]
async fn private_channel_add_then_remove_the_first_decoder() {
    let mut pair = Pair::same_account().await;
    pair.private_channel = true;
    let channel = Uuid::new_v4();
    pair.run_for(Duration::from_millis(650)).await;
    drop(request(
        &mut pair.devices[0],
        PartyRequest::WatchChannel {
            channel,
            alone: false,
        },
    ));
    pair.run_for(Duration::from_secs(4)).await;
    let first = current(&pair.devices[0]).unwrap().clone();
    assert!(first.host() && first.live().unwrap().channel == channel);
    let original = &mut pair.devices[0];
    drop(crate::remote::update(original, Message::OpenController));
    let add = other_screen(original).add.expect("channel offers Add");
    drop(crate::remote::update(original, Message::Route(add)));
    if controller::confirming(original) {
        drop(crate::remote::update(original, Message::ConfirmRoute));
    }
    pair.run_for(Duration::from_secs(7)).await;
    assert_eq!(view(&pair.devices[0]).problem, None);
    assert!(view(&pair.devices[0]).routing.is_none());
    let second = current(&pair.devices[1]).unwrap();
    assert_eq!(second.live(), first.live());
    assert!(second.can_control());
    pair.measure("private_device_add", true).await;
    drop(intercept(&mut pair.devices[1], &PlayerMessage::Pause).unwrap());
    pair.run_for(Duration::from_secs(2)).await;
    pair.measure("private_device_pause", false).await;
    drop(intercept(&mut pair.devices[1], &PlayerMessage::Play).unwrap());
    pair.run_for(Duration::from_secs(3)).await;
    let surviving = &mut pair.devices[1];
    let before = surviving
        .domains
        .player
        .state
        .playback_snapshot()
        .unwrap()
        .position;
    let generation = surviving.domains.player.state.playback_generation;
    drop(crate::remote::update(surviving, Message::OpenController));
    let remove = other_screen(surviving)
        .remove
        .expect("channel offers Remove");
    drop(crate::remote::update(surviving, Message::Route(remove)));
    pair.run_for(Duration::from_secs(2)).await;
    assert!(current(&pair.devices[0]).is_none());
    let remaining = current(&pair.devices[1]).unwrap();
    assert!(remaining.host() && remaining.can_control());
    assert_eq!(remaining.room, first.room);
    assert_eq!(remaining.occurrence(), first.occurrence());
    let player = &pair.devices[1].domains.player.state;
    assert_eq!(player.playback_generation, generation);
    let after = player.playback_snapshot().unwrap();
    assert_eq!(after.state, Native::Playing);
    assert!(after.position > before + Duration::from_secs(1));
}

fn other_screen(host: &State) -> ferrex_remote_core::devices::DeviceControls {
    let you = host.remote.you.unwrap();
    let devices = &host.remote.roster.as_ref().unwrap().devices;
    let from = devices.iter().find(|d| d.key == you).unwrap();
    let to = devices.iter().find(|d| d.key != you).unwrap();
    ferrex_remote_core::devices::device_controls(you, Some(from), to, false)
}

/// Two outputs on the same account, both with a decoder already open.
/// The exact busy destination must be confirmed. Its decoder follows the
/// existing movie, then removal leaves the source advancing on its own.
#[tokio::test]
#[ignore = "requires isolated display, libmpv and FERREX_TRANSFER_SMOKE_MEDIA"]
async fn playback_devices_add_sync_and_remove_two_native_outputs() {
    add_and_remove(Pair::same_account().await, Duration::ZERO).await;
}

async fn add_and_remove(mut pair: Pair, start: Duration) {
    pair.devices[0]
        .domains
        .player
        .state
        .video_opt
        .as_mut()
        .unwrap()
        .set_paused(false);
    pair.run_for(Duration::from_secs(2)).await;
    let controls = other_screen;
    let host = &mut pair.devices[0];
    drop(crate::remote::update(host, Message::OpenController));
    let add = controls(host).add.expect("native pair available for Add");
    assert!(add.replacing.is_some());
    drop(crate::remote::update(host, Message::Route(add)));
    assert!(controller::confirming(host));
    assert!(view(host).routing.is_none());
    drop(crate::remote::update(host, Message::ConfirmRoute));
    assert_eq!(view(host).routing, Some(add));
    pair.run_for(Duration::from_secs(7)).await;
    let host = &pair.devices[0];
    assert_eq!(view(host).problem, None, "Add must be admitted");
    assert!(
        view(host).routing.is_none(),
        "Wait for the new decoder to synchronize"
    );
    pair.measure("added_screen", true).await;
    for state in &pair.devices {
        let snapshot = state.domains.player.state.playback_snapshot().unwrap();
        assert_eq!(source(state), Some(pair.media.target()));
        // Both decoders must advance from the same resume point. Starting
        // together at zero would satisfy the timing check by itself.
        assert!(snapshot.position > start + Duration::from_secs(6));
        assert!(snapshot.position < start + Duration::from_secs(14));
    }
    let host = &mut pair.devices[0];
    let before = host
        .domains
        .player
        .state
        .playback_snapshot()
        .unwrap()
        .position;
    let remove = controls(host)
        .remove
        .expect("joined device available for Remove");
    drop(crate::remote::update(host, Message::Route(remove)));
    assert_eq!(view(host).routing, Some(remove));
    pair.run_for(Duration::from_secs(2)).await;
    for state in &pair.devices {
        assert!(current(state).is_none() && view(state).routing.is_none());
        assert_eq!(view(state).problem, None);
    }
    let solo = pair.devices[0]
        .domains
        .player
        .state
        .playback_snapshot()
        .unwrap();
    assert_eq!(solo.state, Native::Playing);
    assert!(solo.position > before + Duration::from_secs(1));
    assert!(
        pair.devices[1]
            .domains
            .player
            .state
            .playback_snapshot()
            .is_none_or(|p| p.state != Native::Playing)
    );
    assert!(controls(&pair.devices[0]).transfer.is_some());
}

/// Use the edition, progress and video served after Add to Library.
/// Only the first screen knows the position. The other follows over HTTP.
#[tokio::test]
#[ignore = "run bash scripts/dev/live-tv.sh --screens with libmpv"]
async fn filed_episode_resumes_on_two_screens() {
    use ferrex_core::api::types::broadcast::{Published, WatchEdition};
    let folder = std::path::PathBuf::from(
        std::env::var_os("FERREX_TEST_FILED_EPISODE").unwrap(),
    );
    let (media, edition): (Published, WatchEdition) = serde_json::from_slice(
        &std::fs::read(folder.join("edition.json")).unwrap(),
    )
    .unwrap();
    assert!(edition.resume && !edition.watched && media.series.is_some());
    assert_eq!(media.item, edition.id);
    let start = Duration::from_millis(edition.position_ms);
    assert_eq!(start, Duration::from_secs(36));
    let mut file = MediaFile::new(
        MediaID::Episode(EpisodeID(media.item)),
        folder.join("episode.mkv"),
        LibraryId(media.library),
    )
    .unwrap();
    file.id = media.file;
    let local = url::Url::from_file_path(&file.path).unwrap();
    let remote = stream::recording(std::fs::read(&file.path).unwrap()).await;
    let open = || async {
        let devices = [
            screen_at(&file, local.clone(), 0.34, start).await,
            screen(&file, remote.clone(), 0.76).await,
        ];
        Pair::new(devices, &file, true)
    };
    add_and_remove(open().await, start).await;
    play_through_restart(open().await).await;
}

#[tokio::test]
#[ignore = "requires isolated display, libmpv and FERREX_TRANSFER_SMOKE_MEDIA pointing to a disposable 55 s faststart silent MP4"]
async fn watch_party_two_native_decoders_follow_join_seek_pause_and_resume() {
    let _ = env_logger::builder().is_test(true).try_init();
    let path = std::env::var_os("FERREX_TRANSFER_SMOKE_MEDIA").unwrap();
    let item = MovieID::new_uuid();
    let file = MediaFile::new(
        MediaID::Movie(item),
        path.into(),
        LibraryId(Uuid::new_v4()),
    )
    .unwrap();
    let local = url::Url::from_file_path(&file.path).unwrap();
    let (remote, resume) =
        stream::interruptible(std::fs::read(&file.path).unwrap()).await;
    let devices = [
        screen(&file, local, 0.34).await,
        screen(&file, remote, 0.76).await,
    ];
    let mut pair = Pair::new(devices, &file, false);
    pair.run_for(Duration::from_millis(650)).await;
    drop(update(&mut pair.devices[0], Input::Start));
    pair.run_for(Duration::from_millis(300)).await;
    assert!(current(&pair.devices[0]).unwrap().host());
    drop(intercept(&mut pair.devices[0], &PlayerMessage::Play).unwrap());
    pair.run_for(Duration::from_secs(3)).await;
    drop(request(
        &mut pair.devices[1],
        PartyRequest::Join {
            code: Text::new("ABC234").unwrap(),
        },
    ));
    pair.run_for(Duration::from_secs(7)).await;
    pair.measure("late_join", true).await;
    pair.starve_guest(resume).await;
    drop(
        intercept(
            &mut pair.devices[1],
            &PlayerMessage::SeekTo(Duration::from_secs(28)),
        )
        .unwrap(),
    );
    pair.run_for(Duration::from_secs(7)).await;
    assert!(
        current(&pair.devices[0]).unwrap().timeline.position_us >= 28_000_000
    );
    pair.measure("guest_seek", true).await;
    drop(intercept(&mut pair.devices[0], &PlayerMessage::Pause).unwrap());
    pair.run_for(Duration::from_secs(2)).await;
    pair.measure("host_pause", false).await;
    drop(intercept(&mut pair.devices[1], &PlayerMessage::Play).unwrap());
    pair.run_for(Duration::from_secs(4)).await;
    pair.measure("guest_resume", true).await;
    let guest = &mut pair.devices[1];
    let seat = current(guest)
        .unwrap()
        .members
        .iter()
        .find(|m| m.yours)
        .unwrap()
        .id;
    let before_loss = guest
        .domains
        .player
        .state
        .playback_snapshot()
        .unwrap()
        .position;
    drop(crate::remote::update(guest, Message::Disconnected));
    pair.downlink[1].clear();
    pair.uplink[1].clear();
    pair.uplink[1].push_back((
        Instant::now(),
        Event::Lost {
            link: pair.links[1],
        },
    ));
    pair.links[1] = LinkId(Uuid::new_v4());
    pair.run_for(Duration::from_millis(950)).await;
    assert!(view(&pair.devices[1]).reconnecting);
    let during_loss = pair.devices[1]
        .domains
        .player
        .state
        .playback_snapshot()
        .unwrap();
    assert_eq!(during_loss.state, Native::Playing);
    assert!(during_loss.position >= before_loss + Duration::from_millis(600));
    assert!(!pair.devices[1].remote.muted_output);
    drop(crate::remote::update(
        &mut pair.devices[1],
        Message::Connected,
    ));
    pair.run_for(Duration::from_secs(7)).await;
    pair.measure("rejoin", true).await;
    assert!(
        current(&pair.devices[1])
            .unwrap()
            .members
            .iter()
            .any(|m| m.yours && m.id == seat)
    );
    // The host backs out of its output. Even without a running host
    // decoder, guest positions must keep advancing on the same anchor.
    let before = pair.devices[1]
        .domains
        .player
        .state
        .playback_snapshot()
        .unwrap()
        .position;
    drop(crate::remote::local_start(&mut pair.devices[0]));
    drop(player(&mut pair.devices[0], PlayerMessage::NavigateBack));
    pair.run_for(Duration::from_millis(1450)).await;
    assert!(view(&pair.devices[0]).browsing);
    let remaining = current(&pair.devices[1]).unwrap();
    assert!(!remaining.host() && remaining.members.len() == 2);
    assert!(
        remaining
            .members
            .iter()
            .any(|m| m.host && m.health == PartyHealth::Browsing)
    );
    let guest = pair.devices[1]
        .domains
        .player
        .state
        .playback_snapshot()
        .unwrap();
    assert!(
        guest.position > before + Duration::from_millis(950)
            && guest.state == Native::Playing
    );
    drop(update(&mut pair.devices[0], Input::Stop));
    pair.run_for(Duration::from_millis(500)).await;
    assert!(pair.devices.iter().all(|s| {
        current(s).is_some_and(|r| r.media.is_none() && r.members.len() == 2)
    }));
    drop(update(&mut pair.devices[0], Input::Leave));
    pair.run_for(Duration::from_millis(400)).await;
    assert!(current(&pair.devices[1]).unwrap().host());
    drop(update(&mut pair.devices[1], Input::Leave));
    for (state, volume) in pair.devices.iter_mut().zip([0.34, 0.76]) {
        assert!(!active(state));
        assert!(!state.remote.muted_output);
        assert_eq!(state.domains.player.state.volume, volume);
        assert!(intercept(state, &PlayerMessage::Play).is_none());
    }
}

/// The server restarts under a running film, as it does for every update.
/// Neither decoder may stop for it, whatever becomes of the party.
#[tokio::test]
#[ignore = "requires libmpv, FERREX_TEST_NULL_OUTPUT=1 and at least 55 s of FERREX_TRANSFER_SMOKE_MEDIA"]
async fn two_native_screens_play_through_a_restart_of_the_server() {
    play_through_restart(Pair::same_account().await).await;
}

async fn play_through_restart(mut pair: Pair) {
    fn said(state: &State) -> Vec<&str> {
        let toasts = &state.domains.ui.state.toast_manager.toasts;
        toasts.iter().map(|t| t.message.as_str()).collect()
    }
    fn position(state: &State) -> Duration {
        let player = &state.domains.player.state;
        player.playback_snapshot().unwrap().position
    }
    pair.run_for(Duration::from_millis(650)).await;
    drop(update(&mut pair.devices[0], Input::Start));
    pair.run_for(Duration::from_millis(300)).await;
    drop(intercept(&mut pair.devices[0], &PlayerMessage::Play).unwrap());
    pair.run_for(Duration::from_secs(1)).await;
    let code = Text::new("ABC234").unwrap();
    drop(request(&mut pair.devices[1], PartyRequest::Join { code }));
    pair.run_for(Duration::from_secs(6)).await;
    for state in &mut pair.devices {
        drop(crate::remote::update(state, Message::CloseController));
    }
    pair.measure("before_restart", true).await;
    let before = current(&pair.devices[0]).unwrap().clone();

    for stored in [true, false] {
        let left = position(&pair.devices[0]);
        pair.restart(stored);
        for _ in 0..20 {
            pair.run_for(Duration::from_millis(100)).await;
            pair.undisturbed();
            // The app synchronizes notices after each update. A restart
            // should stay quiet while both players still have video.
            for state in &mut pair.devices {
                drop(restart::synchronize(state));
                assert!(restart::ongoing(state));
                assert!(said(state).is_empty());
            }
        }
        for state in &pair.devices {
            assert!(view(state).reconnecting);
            assert!(position(state) > left + Duration::from_millis(1700));
        }
        // They find it again one after the other.
        for i in [1, 0] {
            let state = &mut pair.devices[i];
            drop(crate::remote::update(state, Message::Connected));
            for _ in 0..10 {
                pair.run_for(Duration::from_millis(100)).await;
                pair.undisturbed();
            }
        }
        if !stored {
            break;
        }
        pair.run_for(Duration::from_secs(4)).await;
        pair.undisturbed();
        pair.measure("after_restart", true).await;
        for state in &pair.devices {
            let room = current(state).unwrap();
            assert_eq!(room.room, before.room);
            assert!(!view(state).reconnecting);
            assert!(!restart::ongoing(state));
            assert!(said(state).is_empty());
        }
        // Each screen still steers the other.
        drop(intercept(&mut pair.devices[1], &PlayerMessage::Pause).unwrap());
        pair.run_for(Duration::from_secs(2)).await;
        pair.measure("pause_after_restart", false).await;
        drop(intercept(&mut pair.devices[0], &PlayerMessage::Play).unwrap());
        pair.run_for(Duration::from_secs(7)).await;
        pair.measure("resume_after_restart", true).await;
    }
    let left = position(&pair.devices[0]);
    pair.run_for(Duration::from_secs(2)).await;
    pair.undisturbed();
    for state in &pair.devices {
        assert!(!active(state) && view(state).problem.is_none());
        assert_eq!(
            said(state),
            ["The server restarted, and that ended the watch party. \
              This screen goes on by itself."]
        );
        assert!(position(state) > left + Duration::from_millis(1500));
    }
}
