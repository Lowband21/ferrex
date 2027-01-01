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
    // Leave stops local output optimistically. A desktop normally
    // keeps its connection while browsing. Closing our loopback socket
    // on local Stop could drop Leave and reserve a reconnecting seat.
    async fn leave(&mut self, state: &mut State) {
        use ferrex_remote_core::{party::PartyEvent, wire::ServerFrame};
        let id = room(state).expect("current group").room;
        group(state, Input::Leave).await;
        tokio::time::timeout(Duration::from_secs(12),async {
            loop {
                let input=self.incoming.recv().await.expect("active group connection");
                let left=matches!(&input,Link::Wire{frame:ServerFrame::Party(PartyEvent::Left{room,..}),..} if *room==id);
                deliver(state,input).await;
                if left {break;}
            }
        }).await.expect("Leave acknowledged before disconnect");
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
                state.catalog.surface.as_ref().map(|s| &s.notice),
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
    let access = state.content_access.as_ref().unwrap();
    let session = state
        .api_service
        .collection_authoring_session(access.account_id, access.server_id)
        .await
        .unwrap();
    let summary = session
        .ordered_directory()
        .await
        .unwrap()
        .into_iter()
        .find(|p| p.library_playlist == Some(library))
        .expect("library playlist");
    let id = summary.collection_id;
    click(&mut state, "catalog-playlists").await;
    click(&mut state, &format!("ordered-destination-{id}")).await;
    let page = session.ordered(id).await.expect("published order");
    assert_eq!(page.entries.len(), 3);
    let video = page.entries[2].id;
    let first = page.entries[0].id;
    let second = page.entries[1].id;
    assert_ne!(first, second);
    let station = page.access.unwrap().station;
    let stale = press(&state, "ordered-together");
    click(&mut state, "ordered-tools").await;
    if host {
        assert!(page.library_playlist.is_some_and(|p| p.owned));
        click(&mut state, "ordered-settings").await;
        click(&mut state, "playlist-delete").await;
        let expired = press(&state, "playlist-delete-confirm");
        click(&mut state, "playlist-settings-cancel").await;
        click(&mut state, "playlist-delete").await;
        dispatch(&mut state, expired).await;
        click(&mut state, "playlist-settings-cancel").await;
        click(&mut state, "playlist-settings-cancel").await;
    } else {
        assert!(!page.library_playlist.is_some_and(|p| p.owned));
    }
    click(&mut state, "Reload").await;
    dispatch(&mut state, stale).await;
    assert!(!test_listening(&state).0.joining && !party::active(&state));
    if host {
        click(&mut state, "ordered-together").await;
    } else {
        click(&mut state, &format!("ordered-member-{second}")).await;
        let _personal = press(&state, "ordered-solo");
        assert!(!party::active(&state) && state.catalog.pending.is_none());
        click(&mut state, "ordered-join").await;
    }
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
        // A client with the original library playlist still sees the
        // same entries and independent place when it leaves for Devices.
        assert!(party::listening_here(&state, station));
        dispatch(
            &mut state,
            UiShellMessage::SelectDestination(Destination::Browse(library))
                .into(),
        )
        .await;
        list(&mut state, ListInput::Index).await;
        click(&mut state, "playlist-open-0").await;
        let legacy = surface(&state)
            .lists
            .page
            .as_ref()
            .expect("old playlist reader");
        assert_eq!(
            legacy
                .entries
                .iter()
                .map(|e| Uuid::parse_str(&e.id).unwrap())
                .collect::<Vec<_>>(),
            vec![first, second, video]
        );
        list(&mut state, ListInput::Play(Some(0))).await;
        assert_eq!(surface(&state).lists.picked, Some(0));
        assert_eq!(selected(&state), Some(second));
        list(&mut state, ListInput::Solo).await;
        wire.until(&mut state, "independent personal playback", |s| {
            !party::active(s)
                && plays(s)
                && minimized(s)
                && s.catalog.output().is_some_and(|v| {
                    !v.playlist_output && v.sequence.lineup.upcoming().is_some()
                })
                && audible(s, 500)
        })
        .await;
        let playlist = id.0;
        assert!(state.orders.playing_member(playlist, first));
        assert!(!state.orders.playing_member(playlist, second));
        wire.until(&mut state, "saved first repetition", |s| {
            playback::device_order(s).is_some()
        })
        .await;
        // Play on my own keeps the playlist open. Expand from its bar.
        assert!(minimized(&state));
        assert!(playback::device_order(&state).is_some());
        click(&mut state, "music-expand").await;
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

/// The mixed fixture leaves a paused song on a live working order. The
/// renderer can retire only after that exact play is admitted by the server.
pub(super) async fn mixed_invitation(state: &mut State, collection: Uuid) {
    let old = playback::remote_item(state).expect("private recording").id;
    let mut wire = Wire::open(state).await;
    wire.until(state, "working order connection", |s| {
        test_listening(s).0.channels
    })
    .await;
    click(state, "music-edit-queue").await;
    click(state, "queue-together").await;
    wire.until(state, "paused group playback on the admitted order", |s| {
        party::order_host_ready(s)
            && party::in_order(s)
            && !party::sharing_order(s)
            && party::owns_renderer(s)
            && room(s).is_some_and(|r| {
                r.host()
                    && !r.waiting
                    && r.members.len() == 1
                    && r.timeline.rate_ppm == 0
            })
            && s.domains
                .player
                .state
                .playback_snapshot()
                .is_some_and(|n| n.state == PlaybackState::Paused)
            && playback::remote_item(s).is_some_and(|item| item.id != old)
    })
    .await;
    assert!(!crate::domains::ui::playback_ui::orders::owns(state));
    one_time_selection(state, &mut wire, collection).await;
    eprintln!(
        "A confirmed song played once, followed by the scheduled episode. The saved order stayed intact."
    );
    group(state, Input::Leave).await;
    wire.until(state, "mixed order released", |s| {
        !party::active(s) && stopped(s)
    })
    .await;
}

/// Read a saved item while the group owns the transport. No personal
/// queue can be opened or changed by this operation. The pending item
/// belongs to this occurrence and to this room only.
async fn one_time_selection(
    state: &mut State,
    wire: &mut Wire,
    collection: Uuid,
) {
    use crate::domains::ui::playback_ui::orders;
    use crate::domains::ui::windows::WindowKind;
    use ferrex_core::api::types::collections::CollectionId;
    use ferrex_remote_core::party::OrderAction as Step;
    if state.windows.get(WindowKind::Main).is_none() {
        state
            .windows
            .set(WindowKind::Main, iced::window::Id::unique());
    }
    let current = room(state).unwrap().occurrence().unwrap();
    assert!(
        room(state)
            .unwrap()
            .media
            .as_ref()
            .is_some_and(|m| m.title.as_str() == "Quiet")
    );
    let frozen = room(state).unwrap().programme.as_ref().unwrap().clone();
    let scope =
        party::order_scope(state).expect("private order allows suggestions");
    let access = state.content_access.as_ref().unwrap();
    let session = state
        .api_service
        .collection_authoring_session(access.account_id, access.server_id)
        .await
        .unwrap();
    let page = session.ordered(CollectionId(collection)).await.unwrap();
    let first = page.entries.first().expect("saved member");
    assert_eq!(page.entries[2].title, "Tide");
    // The room masks episode names. Compare the actual scheduled ID.
    let scheduled = orders::direct_member(&page.entries[2])
        .expect("episode member")
        .reference
        .item
        .0;
    assert_eq!(first.title, "Calibration");
    let open = format!("ordered-group-options-{}", first.id);
    if party::is_open(state) {
        group(state, Input::Close).await;
    }
    assert!(party::active(state));
    if !minimized(state) {
        output(state, Transport::Minimize).await;
    }
    assert!(minimized(state));
    assert!(orders::direct_member(first).is_some());
    drive(state, orders::open_created(collection)).await;
    assert_eq!(party::order_scope(state), Some(scope));

    let session_before = state.domains.player.state.playback_attempt;
    click(state, &open).await;
    assert!(
        device_button(state, "party-own").is_some(),
        "offer private playback"
    );
    let discard = confirmation(state).expect("group decision");
    group(state, Input::Back).await;
    if party::is_open(state) {
        group(state, Input::Close).await;
    }
    assert_eq!(party::order_scope(state), Some(scope));
    click(state, &open).await;
    let commit = confirmation(state).expect("new decision");
    deliver(state, discard).await;
    assert!(confirmation(state).is_some());
    assert_eq!(state.domains.player.state.playback_attempt, session_before);
    assert_eq!(room(state).unwrap().occurrence(), Some(current));
    deliver(state, commit).await;
    wire.until(state, "one requested song queued for this group", |s| {
        room(s).is_some_and(|r| {
            r.room == scope.0
                && r.occurrence() == Some(current)
                && r.programme.as_ref().is_some_and(|p| {
                    p.queue_revision > frozen.queue_revision
                        && p.queue.len() == frozen.queue.len() + 1
                        && p.queue.last().is_some_and(|e| {
                            !e.channel
                                && e.title.as_ref().is_some_and(|title| {
                                    title.as_str() == "Calibration"
                                })
                        })
                })
        })
    })
    .await;
    assert_eq!(state.domains.player.state.playback_attempt, session_before);
    let still = session.ordered(page.collection_id).await.unwrap();
    assert_eq!(
        (still.revision, &still.entries),
        (page.revision, &page.entries)
    );
    async fn next(state: &mut State) {
        let action = room(state).unwrap().order_step(Step::Next).expect("next");
        group(state, Input::OrderStep(action)).await;
        let confirmed = confirmation(state).expect("confirmed advance");
        deliver(state, confirmed).await;
    }
    next(state).await;
    wire.until(state, "one-time song on the same group", |s| {
        room(s).is_some_and(|r| {
            r.room == scope.0
                && !r.waiting
                && r.occurrence() != Some(current)
                && r.media
                    .as_ref()
                    .is_some_and(|m| m.title.as_str() == "Calibration")
                && r.programme
                    .as_ref()
                    .is_some_and(|p| p.queue == frozen.queue)
        }) && party::owns_renderer(s)
            && s.domains
                .player
                .state
                .playback_snapshot()
                .is_some_and(|b| b.video.is_none())
    })
    .await;
    let inserted = room(state).unwrap().occurrence().unwrap();
    assert_ne!(inserted, current);
    next(state).await;
    wire.until(state, "on to the next scheduled episode", |s| {
        room(s).is_some_and(|r| {
            r.room == scope.0
                && !r.waiting
                && r.occurrence() != Some(inserted)
                && r.media.as_ref().is_some_and(|m| {
                    m.episode
                        && m.item == scheduled
                        && m.title.as_str() == "Episode"
                })
        }) && party::owns_renderer(s)
            && s.domains
                .player
                .state
                .playback_snapshot()
                .is_some_and(|b| b.video.is_some())
    })
    .await;
    let still = session.ordered(page.collection_id).await.unwrap();
    assert_eq!(
        (still.revision, &still.entries),
        (page.revision, &page.entries)
    );
}

/// A destructive command has to be available in the actual dialog. Merely
/// calling the remote reducer would miss an absent button or a stale overlay.
fn device_button(state: &State, id: &str) -> Option<Link> {
    let window = state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Main)?;
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        state.window_size,
        crate::view::view(state, window),
    );
    ui.click(iced_test::selector::id(id.to_owned())).ok()?;
    let result = ui.into_messages().find_map(|m| match m {
        DomainMessage::Remote(link) => Some(link),
        _ => None,
    });
    result
}

fn confirmation(state: &State) -> Option<Link> {
    if !party::is_open(state) {
        return None;
    }
    device_button(state, "party-confirm")
        .filter(|m| matches!(m, Link::Party(_)))
}

fn watching_clip(s: &State) -> bool {
    party::in_order(s)
        && party::owns_renderer(s)
        && room(s).is_some_and(|r| !r.waiting && r.host())
        && s.domains
            .player
            .state
            .playback_snapshot()
            .is_some_and(|n| n.video.is_some())
        && audible(s, 500)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a temporary library, authenticated readers and an independent receiving display"]
async fn reader_group_desktop() {
    use ferrex_remote_core::party::OrderAction as Step;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    let args: Vec<_> = line.split_whitespace().collect();
    let &[endpoint, account, token, role] = args.as_slice() else {
        panic!("loopback server required")
    };
    assert!(endpoint.starts_with("http://127.0.0.1:"));
    let mut state = client(endpoint, account, token).await;
    state.windows.set(
        crate::domains::ui::windows::WindowKind::Main,
        iced::window::Id::unique(),
    );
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
    wire.until(&mut state, "collection rooms", party::collection_groups)
        .await;
    if role == "reader-receiver" {
        wire.until_within(
            &mut state,
            "Move to this display",
            Duration::from_secs(55),
            |s| watching_clip(s) || test_listening(s).1.is_some(),
        )
        .await;
        if test_listening(&state).1.is_some() {
            let take = confirmation(&state)
                .expect("the receiving display can approve Move");
            deliver(&mut state, take).await;
        }
        wire.until(
            &mut state,
            "restricted video on the owner's other display",
            |s| {
                watching_clip(s)
                    && room(s).unwrap().members.len() == 1
                    && audible(s, 1600)
            },
        )
        .await;
        wire.leave(&mut state).await;
        wire.until(&mut state, "receiving display released", stopped)
            .await;
        return;
    }
    let owner = role == "reader-host";
    let access = state.content_access.as_ref().unwrap();
    let session = state
        .api_service
        .collection_authoring_session(access.account_id, access.server_id)
        .await
        .unwrap();
    let item = session
        .playlist_directory()
        .await
        .unwrap()
        .into_iter()
        .find(|p| p.title == "Intervals" && p.playlist)
        .expect("shared playlist");
    let card = item.card.expect("scoped directory card");
    let id = item.collection_id;
    let page = session.ordered(id).await.unwrap();
    assert_eq!(page.editable, owner);
    assert_eq!(card.total, page.total);
    assert!(
        card.lead
            .as_ref()
            .is_some_and(|lead| page.entries.contains(lead))
    );
    if owner {
        assert_eq!(page.total, 3);
        assert!(page.entries[1].available);
    } else {
        assert_eq!(page.total, 2);
        assert_eq!(page.entries[0].target, page.entries[1].target);
        assert_ne!(page.entries[0].id, page.entries[1].id);
        assert!(
            page.entries
                .iter()
                .all(|e| e.available && e.title == "Quiet interval")
        );
    }
    click(&mut state, "catalog-playlists").await;
    click(&mut state, &format!("ordered-destination-{id}")).await;
    let _personal = press(&state, "ordered-play");
    if owner {
        assert!(!party::collection_group_available(
            &state,
            id.0,
            page.revision
        ));
        click(&mut state, "ordered-listed-group").await;
    } else {
        wire.until(&mut state, "Join on the shared playlist", |s| {
            party::collection_group_available(s, id.0, page.revision)
        })
        .await;
        let _page_join = press(&state, "ordered-listed-group");
        click(&mut state, "ordered-tools").await;
        let _new_room = press(&state, "ordered-another-group");
        click(&mut state, "ordered-tools").await;
        click(
            &mut state,
            &format!("ordered-member-{}", page.entries[1].id),
        )
        .await;
        let _from_here = press(&state, "ordered-solo");
        click(&mut state, "ordered-join").await;
    }
    let prompt = if owner {
        "start for readers prompt"
    } else {
        "join with partial access prompt"
    };
    wire.until(&mut state, prompt, |s| test_listening(s).1.is_some())
        .await;
    assert!(!audible(&state, 0));
    let admit = confirmation(&state).expect("confirm on this display");
    deliver(&mut state, admit).await;
    wire.until(&mut state, "both readers heard the first song", |s| {
        party::in_order(s)
            && room(s).is_some_and(|r| {
                r.members.len() == 2 && r.host() == owner && !r.waiting
            })
            && audible(s, if owner { 1800 } else { 450 })
    })
    .await;
    let current = room(&state)
        .unwrap()
        .occurrence()
        .expect("first occurrence");
    if !owner {
        wire.until(
            &mut state,
            "no title, occurrence or video for guest",
            |s| {
                room(s).is_some_and(|r| {
                    r.order().is_some_and(|o| o.waiting_for_access)
                        && r.media.is_none()
                        && r.occurrence().is_none()
                }) && !audible(s, 0)
            },
        )
        .await;
        assert!(
            !state
                .domains
                .player
                .state
                .playback_snapshot()
                .is_some_and(|s| s.video.is_some())
        );
        wire.leave(&mut state).await;
        wire.until(&mut state, "guest released", stopped).await;
        return;
    }
    let next = room(&state).unwrap().order_step(Step::Next).expect("next");
    group(&mut state, Input::OrderStep(next)).await;
    let cancelled = confirmation(&state).expect("next confirmation");
    group(&mut state, Input::Back).await;
    let next = room(&state).unwrap().order_step(Step::Next).unwrap();
    group(&mut state, Input::OrderStep(next)).await;
    let okay = confirmation(&state).unwrap();
    deliver(&mut state, cancelled).await;
    assert_eq!(room(&state).unwrap().occurrence(), Some(current));
    assert!(confirmation(&state).is_some());
    deliver(&mut state, okay).await;
    wire.until(
        &mut state,
        "host decision before a restricted transition",
        |s| {
            room(s).is_some_and(|r| {
                r.timeline.rate_ppm == 0
                    && r.programme.as_ref().is_some_and(|p| p.blocked)
            })
        },
    )
    .await;
    let paused = room(&state).unwrap();
    assert!(paused.order_step(Step::Skip).is_some());
    let eligible = paused.order_step(Step::Continue).unwrap();
    group(&mut state, Input::OrderStep(eligible)).await;
    wire.until(
        &mut state,
        "only the eligible viewer can see the video",
        |s| watching_clip(s) && room(s).unwrap().members.len() == 1,
    )
    .await;
    let r = room(&state).unwrap();
    let choose = Input::OrderDevices(r.room, r.revision);
    group(&mut state, choose).await;
    wire.until(&mut state, "Move available on owner's device", |s| {
        devices(s, false).move_group.is_some()
    })
    .await;
    let route = devices(&state, false).move_group.unwrap();
    assert!(route.replacing.is_none());
    deliver(&mut state, Link::Route(route)).await;
    wire.until(&mut state, "original screen released after Move", stopped)
        .await;
}

/// Three independent queues on one account. A second display picks the
/// first, replacing its own paused rendering. A third screen controls only
/// the new group and keeps its own decoder and cursor throughout.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires three independently authenticated native players"]
async fn targeted_group_desktop() {
    use crate::domains::ui::playback_ui::orders;
    use crate::remote::controller::{Picker, PlaybackInput};
    use ferrex_remote_core::wire::Rendering;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    let args: Vec<_> = line.split_whitespace().collect();
    let &[endpoint, account, token, role] = args.as_slice() else {
        panic!("loopback server required")
    };
    assert!(endpoint.starts_with("http://127.0.0.1:"));
    let (index, wait) = match role {
        "targets-source" => (0, 850u128),
        "targets-receiver" => (2, 3100),
        "targets-control" => (1, 550),
        _ => panic!("unknown desktop"),
    };
    let mut state = client(endpoint, account, token).await;
    state.windows.set(
        crate::domains::ui::windows::WindowKind::Main,
        iced::window::Id::unique(),
    );
    remote::test_screen_name(&mut state, role);
    let library = destinations::browse_libraries(&state)
        .find(|r| r.name == "Music room")
        .unwrap()
        .id;
    let mut wire = Wire::open(&mut state).await;
    wire.until(
        &mut state,
        "working queue protocol",
        party::collection_groups,
    )
    .await;
    // Start with existing playbacks on the other two screens. Opening
    // the third solo queue must leave both of those playbacks alone.
    if index > 0 {
        let other = if index == 1 {
            "targets-source"
        } else {
            "targets-control"
        };
        wire.until(&mut state, "prior solo screen ready", |s| {
            remote::test_screen(s, other)
                .and_then(|d| d.state.session.as_ref())
                .is_some_and(|p| p.rendering == Rendering::Paused)
        })
        .await;
    }
    dispatch(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(library)).into(),
    )
    .await;
    let access = state.content_access.as_ref().unwrap();
    let api = state
        .api_service
        .collection_authoring_session(access.account_id, access.server_id)
        .await
        .unwrap();
    let id = api
        .playlist_directory()
        .await
        .unwrap()
        .into_iter()
        .find(|v| v.title == "Night" && v.playlist)
        .unwrap()
        .collection_id;
    let page = api.ordered(id).await.unwrap();
    assert!(!page.shared_source);
    let entry = page.entries[index].id;
    click(&mut state, "catalog-playlists").await;
    click(&mut state, &format!("ordered-destination-{id}")).await;
    click(&mut state, &format!("ordered-play-{entry}")).await;
    wire.until(&mut state, "personal playback", |s| {
        s.orders.playing_member(id.0, entry) && audible(s, wait)
    })
    .await;
    output(&mut state, Transport::Pause).await;
    wire.until(&mut state, "all three committed solo playbacks", |s| {
        let checks = ["targets-source", "targets-control", "targets-receiver"]
            .map(|name| {
                let d = remote::test_screen(s, name)?;
                let session = d.state.session.as_ref()?;
                Some((
                    session.rendering,
                    d.group().is_none(),
                    d.routing
                        .as_ref()
                        .is_some_and(|r| r.order_add == Some(session.into())),
                ))
            });
        checks.into_iter().enumerate().all(|(slot, report)| {
            index != 2 && slot != index
                || report == Some((Rendering::Paused, true, true))
        })
    })
    .await;
    let attempt = state.domains.player.state.playback_attempt;
    let prior = playback::remote_item(&state).unwrap();
    let stamp = state
        .domains
        .player
        .state
        .playback_snapshot()
        .unwrap()
        .position;
    let intact = |s: &State| {
        orders::owns(s)
            && s.domains.player.state.playback_attempt == attempt
            && playback::remote_item(s).as_ref() == Some(&prior)
            && s.orders.playing_member(id.0, entry)
            && s.domains.player.state.playback_snapshot().is_some_and(|p| {
                p.state == PlaybackState::Paused
                    && p.position.abs_diff(stamp) < Duration::from_millis(350)
            })
    };

    async fn select(state: &mut State) {
        let device = remote::test_screen(state, "targets-source").unwrap();
        let id = device.playback_source().unwrap();
        let source = device.key;
        deliver(state, Link::OpenController).await;
        let open = device_button(state, "remote-switch")
            .expect("multiple control targets");
        deliver(state, open).await;
        deliver(
            state,
            Link::Playback(PlaybackInput::Pick {
                picker: Picker::Devices,
                id,
                source,
            }),
        )
        .await;
    }
    if role == "targets-source" {
        wire.until_within(
            &mut state,
            "Add requires consent at the source",
            Duration::from_secs(50),
            |s| test_listening(s).1.is_some(),
        )
        .await;
        assert!(intact(&state));
        let permit =
            confirmation(&state).expect("allow sharing the current queue");
        deliver(&mut state, permit).await;
    } else if role == "targets-receiver" {
        // The album stays docked. Picking a remote output in the bar
        // changes only the transport it controls, never membership.
        assert!(minimized(&state));
        let target = remote::test_screen(&state, "targets-source").unwrap();
        let id = target.playback_source().unwrap();
        let source = target.key;
        {
            let mut shot = super::mixed::order_gallery(&mut state).await;
            let open = device_button(&state, "playing-switch")
                .expect("session picker in the bar");
            deliver(&mut state, open).await;
            shot(&mut state, "session-choices.jpg");
            deliver(
                &mut state,
                Link::Playback(PlaybackInput::Pick {
                    picker: Picker::Bar,
                    id,
                    source,
                }),
            )
            .await;
            assert!(intact(&state) && !party::active(&state));
            shot(&mut state, "session-remote.jpg");
            // A downloaded recording or live tuner might have no remote
            // descriptor. It must still be possible to get its controls back,
            // including when there is only one remote playback on the roster.
            crate::remote::controller::test_only_listing(
                &mut state,
                Some(source),
            );
            let open = device_button(&state, "playing-switch")
                .expect("one remote and a local decoder");
            deliver(&mut state, open).await;
            shot(&mut state, "session-private.jpg");
            deliver(
                &mut state,
                Link::Playback(PlaybackInput::Here {
                    attempt: attempt.wrapping_add(1),
                }),
            )
            .await;
            assert!(remote::controller::remote_strip(&state).is_some());
            let open = device_button(&state, "playing-switch")
                .expect("original selection retained");
            deliver(&mut state, open).await;
            deliver(
                &mut state,
                Link::Playback(PlaybackInput::Here { attempt }),
            )
            .await;
            assert!(
                remote::controller::remote_strip(&state).is_none()
                    && intact(&state)
            );
            let open = device_button(&state, "playing-switch")
                .expect("return to the selected remote");
            deliver(&mut state, open).await;
            deliver(
                &mut state,
                Link::Playback(PlaybackInput::Pick {
                    picker: Picker::Bar,
                    id,
                    source,
                }),
            )
            .await;
            crate::remote::controller::test_only_listing(&mut state, None);
            assert!(intact(&state) && !party::active(&state));
        }
        assert!(device_button(&state, "playing-remote-toggle").is_some());
        let controls = device_button(&state, "playing-remote-devices")
            .expect("devices for selected session");
        deliver(&mut state, controls).await;
        assert!(intact(&state));
        let route = devices(&state, true)
            .add
            .expect("confirmed Add here offered");
        assert_eq!(
            route.from,
            remote::test_screen(&state, "targets-source").unwrap().key
        );
        assert_eq!(route.replacing.unwrap().item, prior.id);
        // A live tuner or local copy has no remotely addressable session.
        // Add still needs consent, with no command on cancellation.
        let probe =
            remote::controller::test_unpublished_receiver(&mut state, route);
        drive(&mut state, probe).await;
        assert!(!remote::controller::is_open(&state));
        assert!(intact(&state) && test_listening(&state).0.routing.is_none());
        click(&mut state, "queue-cancel").await;
        assert!(intact(&state) && test_listening(&state).0.routing.is_none());
        deliver(&mut state, Link::OpenController).await;
        let request = device_button(
            &state,
            &format!("remote-add:{}", route.to.client_device_id),
        )
        .expect("Add here in Devices");
        deliver(&mut state, request).await;
        assert!(test_listening(&state).0.routing.is_none() && intact(&state));
        let replace =
            device_button(&state, "remote-confirm").expect("deliberate switch");
        deliver(&mut state, replace).await;
        // The pending Route and exact displaced DeviceSession authorize
        // this request only. A second prompt on this device is a regression.
        wire.until(&mut state, "destination admission", |s| {
            assert!(
                test_listening(s).1.is_none(),
                "Add here already confirmed this switch"
            );
            party::in_order(s)
        })
        .await;
    } else {
        // The third display starts its own queue, renders three captures
        // and gets consent at each end before the group can exist.
        wire.until_within(
            &mut state,
            "two screens in the chosen group",
            Duration::from_secs(50),
            |s| {
                use ferrex_remote_core::party::PartyHealth;
                let screen = |key: &str| {
                    remote::test_screen(s, key).and_then(|d| d.group())
                };
                let Some(group) = screen("targets-source") else {
                    return false;
                };
                let receiver = screen("targets-receiver");
                // Both settled states permit transport. The decisive proof
                // is remote Play and both native clocks actually advancing.
                let settled = |h| {
                    matches!(h, PartyHealth::Ready | PartyHealth::BestEffort)
                };
                group.screens == 2
                    && !group.playing
                    && group.transport.is_some()
                    && settled(group.health)
                    && receiver.is_some_and(|g| {
                        g.room == group.room && settled(g.health)
                    })
            },
        )
        .await;
        assert!(intact(&state));
        select(&mut state).await;
        assert!(intact(&state));
        let resume = device_button(&state, "remote-toggle")
            .expect("remote group transport");
        deliver(&mut state, resume).await;
        wire.until(&mut state, "remote Play acknowledged", |s| {
            remote::test_screen(s, "targets-source")
                .and_then(|d| d.group())
                .is_some_and(|g| g.playing)
        })
        .await;
        assert!(intact(&state) && !party::active(&state));
        deliver(&mut state, Link::CloseController).await;
        output(&mut state, Transport::Stop).await;
        wire.until(
            &mut state,
            "controller finished its own solo playback",
            stopped,
        )
        .await;
        return;
    }
    wire.until(&mut state, "selected listeners playing together", |s| {
        party::in_order(s)
            && party::owns_renderer(s)
            && room(s).is_some_and(|r| {
                r.members.len() == 2 && !r.waiting && r.host() == (index == 0)
            })
            && audible(s, if index == 0 { 2900 } else { 1600 })
    })
    .await;
    assert!(!orders::owns(&state));
    assert_ne!(playback::remote_item(&state).unwrap().id, prior.id);
    if index == 0 {
        // Leave can hand over to another ready screen or request an
        // explicit end while it aligns. End this particular group via
        // the visible confirmation and check both decoders release it.
        group(&mut state, Input::Open).await;
        let end = device_button(&state, "party-end")
            .expect("group host can end the session");
        deliver(&mut state, end).await;
        let confirmed =
            confirmation(&state).expect("confirm ending the selected group");
        deliver(&mut state, confirmed).await;
    } else {
        wire.until(&mut state, "host left after remote transport", |s| {
            !party::active(s) || room(s).is_some_and(|r| r.members.len() == 1)
        })
        .await;
        if party::active(&state) {
            group(&mut state, Input::Leave).await;
        }
    }
    wire.until(&mut state, "group released", stopped).await;
}

/// Transfer a paused scheduled occurrence to a real group, without
/// creating an extra private queue or replacing the saved lineup.
pub(super) async fn channel_invitation(
    state: &mut State,
    collection: Uuid,
    channel: Uuid,
    mut capture: impl FnMut(&mut State, &str),
) {
    use crate::domains::ui::playback_ui::orders;
    let old = playback::remote_item(state).expect("channel output").id;
    let mut wire = Wire::open(state).await;
    wire.until(state, "scheduled groups", party::supports_programme_share)
        .await;
    capture(state, "channel-devices.jpg");
    click(state, "programme-devices").await;
    wire.until(state, "paused channel in the device group", |s| {
        party::order_host_ready(s)
            && party::in_order(s)
            && !party::sharing_order(s)
            && party::owns_renderer(s)
            && room(s).is_some_and(|r| {
                r.host()
                    && !r.waiting
                    && r.members.len() == 1
                    && r.timeline.rate_ppm == 0
            })
            && s.domains
                .player
                .state
                .playback_snapshot()
                .is_some_and(|n| n.state == PlaybackState::Paused)
            && playback::remote_item(s).is_some_and(|item| item.id != old)
    })
    .await;
    assert!(!orders::owns(state));
    // A Devices handoff opens the device picker. Close it through the
    // desktop control before selecting a track in the underlying library.
    capture(state, "channel-picker.jpg");
    let close = device_button(state, "remote-close")
        .expect("Devices after channel handoff");
    deliver(state, close).await;
    assert!(!remote::controller::is_open(state));
    // A change of player must not drop the account's scheduled lineups.
    assert!(
        orders::guide_rows(state)
            .iter()
            .any(|row| row.id == channel)
    );
    let task = orders::load_channels(state);
    drive(state, task).await;
    assert!(
        orders::guide_card(state, channel).is_some_and(|row| row.independent)
    );
    assert!(!orders::offered(state));
    assert!(party::active(state));
    one_time_selection(state, &mut wire, collection).await;
    wire.leave(state).await;
    wire.until(state, "channel group released", |s| {
        !party::active(s) && stopped(s)
    })
    .await;
}
