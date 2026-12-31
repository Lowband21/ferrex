//! Real desktop output on three screens with two accounts. The parent test provides a fresh
//! signed-in device and a playlist containing the same recording twice and its video.
use super::*;
use crate::remote::controller::test_device_controls as devices;
use crate::remote::{
    self, Message as Link,
    party::{self, Input, test_listening},
};
use ferrex_remote_core::party::{PartyCatalog, PartySnapshot};
use std::time::{Duration, Instant};

struct Wire {
    incoming: tokio::sync::mpsc::Receiver<Link>,
    task: tokio::task::JoinHandle<()>,
    observed: Instant,
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn deliver(state: &mut State, m: Link) {
    let task = remote::update(state, m);
    drive(state, task).await;
}
async fn group(state: &mut State, input: Input) {
    deliver(state, Link::Party(Box::new(input))).await;
}
async fn list(state: &mut State, input: ListInput) {
    let visit = surface(state).token();
    send(state, Message::Click(visit, Action::Lists(input))).await;
}
async fn output(state: &mut State, action: Transport) {
    let visit = state.catalog.output().unwrap().token();
    send(state, Message::Transport(visit, action)).await;
}
fn room(state: &State) -> Option<&PartySnapshot> {
    test_listening(state).0.current.as_ref()
}
fn selected(state: &State) -> Option<Uuid> {
    Some(room(state)?.live()?.playlist?.entry)
}
fn audible(state: &State, at: u128) -> bool {
    state
        .domains
        .player
        .state
        .playback_snapshot()
        .is_some_and(|s| {
            s.state == PlaybackState::Playing
                && s.position.as_millis() >= at
                && !s.tracks.audio.is_empty()
        })
}

impl Wire {
    async fn open(state: &mut State) -> Self {
        let (mut tx, mut rx) =
            ferrex_player_api::remote::connect(&state.companion_api)
                .await
                .expect("loopback remote connection");
        let frames = remote::test_protocol_frames(state);
        let (incoming, events) = tokio::sync::mpsc::channel(64);
        let task = tokio::spawn(async move {
            let mut outgoing = frames.lock().await;
            loop {
                tokio::select! {
                    frame=outgoing.recv()=>{
                        let Some(frame)=frame else{return};
                        if tx.send(&frame).await.is_err(){return;}
                    }
                    frame=rx.next()=>{
                        let Ok(frame)=frame else{return};
                        if incoming.send(Link::Wire{frame,received:Instant::now()}).await.is_err(){return;}
                    }
                }
            }
        });
        deliver(state, Link::Connected).await;
        Self {
            task,
            incoming: events,
            observed: Instant::now(),
        }
    }
    async fn until(
        &mut self,
        state: &mut State,
        label: &str,
        accept: impl Fn(&State) -> bool,
    ) {
        self.until_within(state, label, Duration::from_secs(19), accept)
            .await;
    }

    async fn until_within(
        &mut self,
        state: &mut State,
        label: &str,
        timeout: Duration,
        accept: impl Fn(&State) -> bool,
    ) {
        let start = Instant::now();
        let mut diagnostic = Duration::from_secs(3);
        loop {
            while let Ok(event) = self.incoming.try_recv() {
                deliver(state, event).await;
            }
            if state.domains.player.state.video_opt.is_some() {
                control(state, PlayerMessage::PlaybackEventsReady).await;
            }
            deliver(state, Link::Tick).await;
            if self.observed.elapsed() >= Duration::from_millis(300) {
                self.observed = Instant::now();
                send(state, Message::Tick).await;
            }
            if accept(state) {
                eprintln!("Desktop playlist reached {label}");
                return;
            }
            let (party, _, note) = test_listening(state);
            if start.elapsed() >= diagnostic {
                diagnostic += Duration::from_secs(3);
                eprintln!(
                    "Desktop awaiting {label} · joining {} · routing {} · room (members, host, waiting, µs, rate, policy) {:?} · native {:?} · playlist {:?} · problem {:?} · {note:?}",
                    party.joining,
                    party.routing.is_some(),
                    room(state).map(|r| (
                        r.members.len(),
                        r.host(),
                        r.waiting,
                        r.timeline.position_us,
                        r.timeline.rate_ppm,
                        r.live()
                            .and_then(|l| l.playlist)
                            .map(|p| (p.personal_queue, p.record_listens))
                    )),
                    state
                        .domains
                        .player
                        .state
                        .playback_snapshot()
                        .map(|s| (s.state, s.position.as_micros())),
                    state.catalog.output().map(|v| v.playlist_output),
                    party.problem
                );
            }
            assert!(
                start.elapsed() < timeout && !self.task.is_finished(),
                "waiting for {label} · members {:?} · group {:?} · party {note:?} · library {:?} · playing {}",
                room(state).map(|r| r.members.len()),
                party.problem,
                surface(state).notice,
                audible(state, 1)
            );
            tokio::time::sleep(Duration::from_millis(12)).await;
        }
    }
}

fn paused_personal(state: &State) -> bool {
    room(state).is_some_and(|r| {
        !r.waiting
            && r.timeline.rate_ppm == 0
            && r.timeline.position_us >= 400_000
            && r.live().is_some_and(|l| {
                l.playlist
                    .is_some_and(|p| p.personal_queue && !p.record_listens)
            })
            && state.catalog.output().is_some_and(|v| v.playlist_output)
            && state
                .domains
                .player
                .state
                .playback_snapshot()
                .is_some_and(|v| {
                    v.state == PlaybackState::Paused
                        && v.position
                            .as_micros()
                            .abs_diff(u128::from(r.timeline.position_us))
                            < 350_000
                })
    })
}
fn stopped(state: &State) -> bool {
    !party::active(state)
        && state.catalog.pending.is_none()
        && state.domains.player.state.idle()
}
async fn receiver(wire: &mut Wire, state: &mut State) {
    // The owner removes the first screen once our decoder reports ready.
    // This screen also waits through initial join, the video pick and
    // the move to solo playback. Let the active caller fail first.
    wire.until_within(
        state,
        "second device inherited the paused queue",
        Duration::from_secs(50),
        |s| {
            paused_personal(s)
                && room(s).is_some_and(|r| r.host() && r.members.len() == 1)
                && devices(s, false).move_group.is_some()
        },
    )
    .await;
    let route = devices(state, false).move_group.unwrap();
    assert!(route.replacing.is_none());
    deliver(state, Link::Route(route)).await;
    wire.until(state, "released receiver after Move", |s| {
        stopped(s) && test_listening(s).0.routing.is_none()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "started by the multi-device sync_channels fixture"]
async fn playlist_group_desktop() {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    let args: Vec<_> = line.split_whitespace().collect();
    let &[endpoint, account, token, role] = args.as_slice() else {
        panic!("loopback server required")
    };
    assert!(endpoint.starts_with("http://127.0.0.1:"));
    let host = role == "anna";
    let mut state = client(endpoint, account, token).await;
    let library = destinations::browse_libraries(&state)
        .find(|r| r.name == "Music room")
        .unwrap()
        .id;
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(library)).into(),
    )
    .await;
    let mut wire = Wire::open(&mut state).await;
    wire.until(&mut state, "live connection", |s| {
        test_listening(s).0.channels
    })
    .await;
    if role == "receiver" {
        receiver(&mut wire, &mut state).await;
        return;
    }
    click(&mut state, "catalog-playlists").await;
    click(&mut state, "playlist-open-0").await;
    let page = surface(&state)
        .lists
        .page
        .as_ref()
        .expect("published order");
    assert_eq!(page.entries.len(), 3);
    let video = Uuid::parse_str(&page.entries[2].id).unwrap();
    let first = Uuid::parse_str(&page.entries[0].id).unwrap();
    let second = Uuid::parse_str(&page.entries[1].id).unwrap();
    assert_ne!(first, second);
    if !host {
        click(&mut state, "playlist-track-2").await;
        assert_eq!(surface(&state).lists.picked, Some(1));
        assert!(!party::active(&state) && state.catalog.pending.is_none());
    }
    click(
        &mut state,
        if host {
            "playlist-start"
        } else {
            "playlist-join"
        },
    )
    .await;
    wire.until(&mut state, "both listeners on first occurrence", |s| {
        selected(s) == Some(first)
            && room(s).is_some_and(|r| r.members.len() == 2)
            && party::playlist_buttons(s) == Some((false, true))
            && audible(s, 450)
    })
    .await;
    let before = room(&state).unwrap().occurrence().unwrap();
    let renderer = state.catalog.pending.as_ref().unwrap().id;
    if !host {
        // The media key may open a prompt, but it cannot move the group.
        output(&mut state, Transport::Step(false)).await;
        let cancelled = test_listening(&state).1.expect("next prompt");
        group(&mut state, Input::Back).await;
        let live = room(&state).unwrap().live().unwrap();
        let catalog = PartyCatalog::Playlist {
            channel: live.channel,
            occurrence: before,
        };
        group(&mut state, Input::Catalog(catalog.clone(), u32::MAX)).await;
        wire.until(&mut state, "live repeat picker", |s| {
            test_listening(s)
                .0
                .page
                .as_ref()
                .is_some_and(|p| p.catalog == catalog && p.results.len() == 3)
        })
        .await;
        let result =
            test_listening(&state).0.page.as_ref().unwrap().results[2].clone();
        assert!(result.title.as_str().starts_with("3 · "));
        group(&mut state, Input::Select(result)).await;
        let pick = test_listening(&state).1.expect("track prompt");
        group(&mut state, Input::ConfirmTrack(cancelled)).await;
        assert_eq!(test_listening(&state).1, Some(pick));
        assert_eq!(selected(&state), Some(first));
        group(&mut state, Input::ConfirmTrack(pick)).await;
    }
    wire.until(
        &mut state,
        "both decoders switched to the chosen video",
        |s| {
            selected(s) == Some(video)
                && room(s).is_some_and(|r| {
                    r.members.len() == 2 && r.occurrence() != Some(before)
                })
                && s.catalog.pending.as_ref().is_some_and(|p| p.id != renderer)
                && s.domains
                    .player
                    .state
                    .playback_snapshot()
                    .is_some_and(|v| v.video.is_some())
                && audible(s, if host { 2400 } else { 500 })
        },
    )
    .await;
    let picture = room(&state).unwrap().occurrence().unwrap();
    let picture_lease = state.catalog.pending.as_ref().unwrap().id;
    if host {
        output(&mut state, Transport::Step(true)).await;
        let previous = test_listening(&state)
            .1
            .expect("previous track confirmation");
        assert_eq!(selected(&state), Some(video));
        group(&mut state, Input::ConfirmTrack(previous)).await;
    }
    wire.until(&mut state, "second occurrence on a new lease", |s| {
        selected(s) == Some(second)
            && room(s).is_some_and(|r| {
                r.occurrence() != Some(before)
                    && r.occurrence() != Some(picture)
            })
            && s.domains
                .player
                .state
                .playback_snapshot()
                .is_some_and(|v| v.video.is_none())
            && s.catalog
                .pending
                .as_ref()
                .is_some_and(|p| p.id != renderer && p.id != picture_lease)
            && audible(s, 700)
    })
    .await;
    if host {
        wire.until(
            &mut state,
            "other listener left without stopping the group",
            |s| {
                selected(s) == Some(second)
                    && room(s).is_some_and(|r| r.members.len() == 1)
                    && audible(s, 2500)
            },
        )
        .await;
    } else {
        if party::is_open(&state) {
            group(&mut state, Input::Close).await;
        }
        output(&mut state, Transport::Minimize).await;
        assert!(minimized(&state));
        list(&mut state, ListInput::Play(Some(0))).await;
        assert_eq!(surface(&state).lists.picked, Some(0));
        assert_eq!(selected(&state), Some(second));
        list(&mut state, ListInput::Solo).await;
        wire.until(&mut state, "independent personal playback", |s| {
            !party::active(s)
                && plays(s)
                && !minimized(s)
                && s.catalog.output().is_some_and(|v| {
                    !v.playlist_output && v.sequence.lineup.upcoming().is_some()
                })
                && audible(s, 500)
        })
        .await;
        wire.until(&mut state, "saved first repetition", |s| {
            playback::device_order(s).is_some()
        })
        .await;
        output(&mut state, Transport::Minimize).await;
        assert!(minimized(&state));
        assert!(playback::device_order(&state).is_some());
        click(&mut state, "music-open-queue").await;
        assert!(!minimized(&state));
        output(&mut state, Transport::Pause).await;
        wire.until(&mut state, "paused personal queue", |s| {
            playback::device_order(s)
                .is_some_and(|(_, at, playing)| at >= 400_000 && !playing)
        })
        .await;
        let (station, at, _) = playback::device_order(&state).unwrap();
        eprintln!("Desktop requested the paused personal queue at {at} µs");
        let solo = state.catalog.pending.as_ref().unwrap().id;
        output(&mut state, Transport::Devices).await;
        wire.until(&mut state, "personal queue on Devices", |s| {
            room(s).is_some_and(|r| {
                !r.waiting
                    && r.host()
                    && r.members.len() == 1
                    && r.timeline.rate_ppm == 0
                    && r.timeline.position_us == at
                    && r.live().is_some_and(|l| {
                        l.channel == station
                            && l.playlist.is_some_and(|p| {
                                p.personal_queue && !p.record_listens
                            })
                    })
            }) && s.catalog.pending.as_ref().is_some_and(|p| p.id != solo)
                && s.catalog.output().is_some_and(|v| v.playlist_output)
                && s.domains.player.state.playback_snapshot().is_some_and(|v| {
                    v.state == PlaybackState::Paused
                        && v.position.as_micros().abs_diff(u128::from(at))
                            < 350_000
                })
        })
        .await;
        assert_eq!(party::playlist_buttons(&state), Some((false, true)));
        let occurrence = room(&state).unwrap().occurrence().unwrap();
        let source = state.catalog.pending.as_ref().unwrap().id;
        wire.until(&mut state, "second screen for the same account", |s| {
            devices(s, false).add.is_some()
        })
        .await;
        let add = devices(&state, false).add.unwrap();
        assert!(add.replacing.is_none());
        deliver(&mut state, Link::Route(add)).await;
        wire.until(&mut state, "both devices ready without resuming", |s| {
            paused_personal(s)
                && room(s).is_some_and(|r| {
                    r.members.len() == 2
                        && r.host()
                        && r.occurrence() == Some(occurrence)
                })
                && test_listening(s).0.routing.is_none()
                && devices(s, true).remove.is_some()
        })
        .await;
        assert_eq!(state.catalog.pending.as_ref().unwrap().id, source);
        let remove = devices(&state, true).remove.unwrap();
        deliver(&mut state, Link::Route(remove)).await;
        wire.until(&mut state, "removed original device", stopped)
            .await;
        wire.until(&mut state, "Move back to the original device", |s| {
            paused_personal(s)
                && room(s).is_some_and(|r| {
                    r.host()
                        && r.members.len() == 1
                        && r.timeline.position_us == at
                        && r.occurrence() == Some(occurrence)
                        && r.live().is_some_and(|l| l.channel == station)
                })
                && s.catalog.pending.as_ref().is_some_and(|p| p.id != source)
        })
        .await;
        output(&mut state, Transport::Pause).await;
        wire.until(&mut state, "personal queue played from pause", |s| {
            audible(s, u128::from(at / 1000) + 600)
        })
        .await;
        let previous = selected(&state).unwrap();
        let seek = party::intercept(
            &mut state,
            &PlayerMessage::SeekTo(Duration::from_secs(30)),
        )
        .expect("seek is a group control");
        drive(&mut state, seek).await;
        wire.until(&mut state, "approaching the first natural boundary", |s| {
            selected(s) == Some(previous) && audible(s, 30_000)
        })
        .await;
        wire.until(
            &mut state,
            "natural end reached only the next repeat",
            |s| {
                room(s).is_some_and(|r| {
                    r.host()
                        && r.occurrence() != Some(occurrence)
                        && r.live().is_some_and(|l| l.channel == station)
                }) && selected(s).is_some_and(|entry| entry != previous)
                    && party::playlist_buttons(s) == Some((true, true))
                    && audible(s, 900)
            },
        )
        .await;
    }
    output(&mut state, Transport::Stop).await;
    wire.until(&mut state, "final progress", |s| {
        !party::active(s) && s.catalog.pending.is_none()
    })
    .await;
}
