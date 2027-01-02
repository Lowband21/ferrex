//! Guests and hosts read metadata over a disposable HTTP connection and enter
//! ordinary playback. No private credentials or stream tickets are needed.
use super::*;
use crate::domains::ui::{
    home_rows::runtime::layout::tests::fixture_transport, messages::UiMessage,
};
use ferrex_core::{
    api::types::{ApiResponse, media_references::*},
    domain::watch::{
        CanonicalMediaKey, ChannelProgressPolicy, OrdinaryViewingBinding,
    },
    player_prelude::{LibraryId, MovieBatchId},
};
use ferrex_model::channels::CanonicalProvider;
use ferrex_player_api::testing::media_fixtures::movie_reference;
use ferrex_player_playback::channel_mode::IdentifiedPlaybackBinding;
use ferrex_player_playback::contract::{
    PlaybackCapabilities, PlaybackSnapshot, PlaybackTarget,
};
use futures::StreamExt;

fn issued(media_id: MediaID) -> OrdinaryViewingBinding {
    OrdinaryViewingBinding {
        version: 1,
        viewing_id: Uuid::new_v4(),
        media_id,
        canonical_media_key: CanonicalMediaKey::Movie {
            provider: CanonicalProvider::Tmdb,
            movie_id: 7,
        },
        device_id: Uuid::new_v4(),
        delivery_id: Uuid::new_v4(),
        server_generation: 1,
        revision: 1,
        progress_policy: ChannelProgressPolicy::Ordinary,
    }
}

async fn selection(host: bool) -> (Box<State>, Message, MediaID, Uuid) {
    let library = LibraryId(Uuid::from_u128(5));
    let movie = movie_reference(library, MovieBatchId::new(1).unwrap(), 7);
    let id = MediaID::Movie(movie.id);
    let file = movie.file.id;
    let route = Box::new(move |request: Vec<u8>| {
        let split =
            request.windows(4).position(|s| s == b"\r\n\r\n").unwrap() + 4;
        let body: ResolveMediaReferencesRequest =
            serde_json::from_slice(&request[split..]).unwrap();
        assert_eq!(body.media_ids, vec![id]);
        serde_json::to_vec(&ApiResponse::success(
            ResolveMediaReferencesResponse {
                schema_version: 1,
                request_id: body.request_id,
                authority: body.expected.unwrap(),
                items: vec![ResolvedMediaReference {
                    media_id: id,
                    library_id: Some(library),
                    reference: Some(Media::Movie(Box::new(movie))),
                }],
            },
        ))
        .unwrap()
    });
    let (mut state, server) =
        Box::pin(fixture_transport(|_| {}, vec![route])).await;
    let boot = Uuid::new_v4();
    let room = Uuid::new_v4();
    state.remote.linked = true;
    let client = &mut state.remote.party.client;
    client.step(
        PartyInput::Welcome {
            boot,
            version: Some(PARTY_VERSION),
        },
        0,
    );
    let admission = client.step(
        PartyInput::Request {
            request: if host {
                PartyRequest::Create {
                    target: PartyTarget {
                        item: *id.as_uuid(),
                        file,
                        episode: false,
                    },
                    position_us: 0,
                    shared: true,
                }
            } else {
                PartyRequest::Join {
                    code: Text::new("ABC234").unwrap(),
                }
            },
        },
        1,
    );
    let ClientFrame::Intent { id: request, .. } = admission.outgoing[0] else {
        panic!()
    };
    let mut snapshot = PartySnapshot {
        room,
        code: host.then(|| Text::new("ABC234").unwrap()),
        shared: true,
        waiting: false,
        near: false,
        revision: 3,
        sequence: 6,
        programme: Some(PartyProgramme {
            order: None,
            live: None,
            occurrence: Some(room),
            channel: None,
            queue_revision: 1,
            queue: vec![],
            blocked: false,
        }),
        media: Some(PartyMedia {
            item: *id.as_uuid(),
            file,
            title: Text::new("Movie").unwrap(),
            episode: false,
            duration_us: None,
        }),
        timeline: PlaybackTimeline {
            clock_id: boot,
            anchor_us: 100,
            position_us: 9_250_000,
            rate_ppm: 0,
        },
        members: [true, false]
            .into_iter()
            .map(|is_host| PartyMember {
                id: Uuid::new_v4(),
                host: is_host,
                yours: is_host == host,
                can_host: false,
                name: Text::new("Viewer").unwrap(),
                platform: Text::new("Desktop").unwrap(),
                health: PartyHealth::Loading,
            })
            .collect(),
    };
    let event = if host {
        // A new play of the same file must retire the old identified
        // viewing without mistaking that reset for a competing Play.
        client.step(
            PartyInput::Received {
                event: PartyEvent::Joined {
                    request,
                    snapshot: snapshot.clone(),
                },
            },
            2,
        );
        let p = &mut state.domains.player.state;
        p.current_media_id = Some(id);
        p.identified_playback =
            Some(IdentifiedPlaybackBinding::Ordinary(issued(id)));
        snapshot.sequence += 1;
        snapshot.revision += 1;
        snapshot.programme.as_mut().unwrap().occurrence = Some(Uuid::new_v4());
        PartyEvent::Changed { snapshot }
    } else {
        PartyEvent::Joined { request, snapshot }
    };
    let task = receive(&mut state, event);
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    let Some(iced_runtime::Action::Output(DomainMessage::Remote(hydrated))) =
        stream.next().await
    else {
        panic!("missing metadata response");
    };
    server.join().unwrap();
    (state, hydrated, id, file)
}

async fn ordinary_message(task: Task<DomainMessage>) -> ordinary::Message {
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Playback(PlaybackMessage::Ordinary(message)),
        )) = action
        {
            return message;
        }
    }
    panic!("expected ordinary admission")
}

pub(super) async fn admitted_replacement(identified: bool) -> Box<State> {
    let (mut state, hydrated, id, file) = selection(true).await;
    let start =
        ordinary_message(crate::remote::update(&mut state, hydrated)).await;
    let result = ordinary::update(&mut state, start);
    tick(&mut state, &mut vec![]);
    assert!(
        watching(&state),
        "retiring the outgoing delivery interrupted the host"
    );
    let ordinary::Message::Ready(command, Ok(None)) =
        ordinary_message(result.task).await
    else {
        panic!("expected the ten-foot capability decision");
    };
    // Exercise both compatibility playback and the acknowledged
    // desktop delivery using the original command and device.
    let binding = issued(id);
    drop(ordinary::update(
        &mut state,
        ordinary::Message::Ready(
            command,
            Ok(identified.then_some((binding.device_id, 0))),
        ),
    ));
    if identified {
        drop(ordinary::update(
            &mut state,
            ordinary::Message::Began(command, Ok((binding, None))),
        ));
    }
    tick(&mut state, &mut vec![]);
    assert!(
        watching(&state),
        "resolving the stream interrupted the host"
    );
    assert!(owns_renderer(&state));
    assert!(crate::activity::together(&state));
    let p = &mut state.domains.player.state;
    assert!(
        p.in_party,
        "the server has to know which cut the others see"
    );
    assert_eq!(p.current_media.as_ref().unwrap().id, file);
    assert!(p.is_resolving_stream_url && p.start_paused);
    assert_eq!(p.pending_resume_position, Some(9.25));
    state
}

#[tokio::test]
async fn watch_party_replacement_survives_retirement_and_stream_admission() {
    for identified in [true, false] {
        let mut state = admitted_replacement(identified).await;
        // An unrelated start, even for this same file, must still win.
        state.domains.player.state.begin_playback_attempt();
        tick(&mut state, &mut vec![]);
        assert!(view(&state).browsing && !owns_renderer(&state));
    }
}

#[tokio::test]
async fn watch_party_cold_guest_uses_the_live_grant_and_only_the_new_player() {
    for revoke in [true, false] {
        let (mut state, hydrated, id, file) = selection(false).await;
        let original = state.domains.player.state.playback_attempt;
        if revoke {
            // A policy-only change while the message sat in the UI queue.
            let mut grant =
                state.content_access.as_ref().unwrap().snapshot().clone();
            grant.policy_revision += 1;
            grant.permitted_library_ids.clear();
            state.content_access = Some(
                ferrex_player_api::testing::stubs::api::access_receipt(grant),
            );
        }
        let task = crate::remote::update(&mut state, hydrated);
        if revoke {
            assert!(active(&state) && view(&state).browsing);
            assert_eq!(state.domains.player.state.playback_attempt, original);
            assert!(state.domains.ui.state.repo_accessor.get(&id).is_err());
            continue;
        }
        let ordinary::Message::Start(start) = ordinary_message(task).await
        else {
            panic!("no ordinary start for the admitted guest")
        };
        assert_eq!(start.media.id, file);
        assert_eq!(start.position, Some(9.25));
        assert!(start.start_paused);
        assert_ne!(start.attempt, original);
        // Deliver a render tick before the queued Start runs. The installed
        // output still belongs to a previous attempt.
        let player = &mut state.domains.player.state;
        let mut old = PlaybackSnapshot::new(
            player.playback_generation,
            PlaybackTarget::MPV_NATIVE_WINDOW,
            PlaybackCapabilities::default(),
        );
        old.state = Native::Playing;
        player.test_snapshot = Some(old);
        tick(&mut state, &mut vec![]);
        assert!(active(&state) && state.remote.party.bound.is_none());
        // End crosses the prepared kickoff. Do not open it a turn later.
        let room = current(&state).unwrap().room;
        drop(receive(
            &mut state,
            PartyEvent::Left {
                room,
                reason: Some(PartyProblem::Ended),
            },
        ));
        assert!(!active(&state));
        assert_ne!(start.attempt, state.domains.player.state.playback_attempt);
    }
}

/// This screen joins a party that plays `media`, or hosts one with nothing on.
pub(crate) fn enter_party(
    state: &mut State,
    media: Option<PartyMedia>,
) -> Task<DomainMessage> {
    let (boot, room) = (Uuid::new_v4(), Uuid::new_v4());
    let hosting = media.is_none();
    state.remote.linked = true;
    let client = &mut state.remote.party.client;
    client.step(
        PartyInput::Welcome {
            boot,
            version: Some(PARTY_VERSION),
        },
        0,
    );
    let request = if hosting {
        PartyRequest::Open { shared: true }
    } else {
        PartyRequest::Join {
            code: Text::new("ABC234").unwrap(),
        }
    };
    let admission = client.step(PartyInput::Request { request }, 1);
    let ClientFrame::Intent { id: request, .. } = admission.outgoing[0] else {
        panic!()
    };
    let snapshot = PartySnapshot {
        room,
        code: hosting.then(|| Text::new("ABC234").unwrap()),
        shared: true,
        waiting: false,
        near: false,
        revision: 3,
        sequence: 6,
        programme: Some(PartyProgramme {
            order: None,
            live: None,
            occurrence: media.as_ref().map(|_| room),
            channel: None,
            queue_revision: 1,
            queue: vec![],
            blocked: false,
        }),
        timeline: PlaybackTimeline {
            clock_id: boot,
            anchor_us: 0,
            position_us: 0,
            rate_ppm: 0,
        },
        members: [true, false]
            .into_iter()
            .map(|host| PartyMember {
                id: Uuid::new_v4(),
                host,
                yours: host == hosting,
                can_host: false,
                name: Text::new("Viewer").unwrap(),
                platform: Text::new("Desktop").unwrap(),
                health: if hosting {
                    PartyHealth::Browsing
                } else {
                    PartyHealth::Loading
                },
            })
            .collect(),
        media,
    };
    let task = receive(state, PartyEvent::Joined { request, snapshot });
    assert!(continuous(state) && view(state).browsing == hosting);
    state.remote.party.page = Page::People;
    task
}

/// Drive the desktop picker to the actual websocket boundary. Hold the
/// renderer back so no decoder or handoff traffic can mask a stray command.
#[tokio::test]
async fn playlist_selection_and_next_require_a_current_confirmation() {
    let (mut state, _server) =
        Box::pin(fixture_transport(|_| {}, vec![])).await;
    let (boot, room, channel, occurrence, entry) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    let mut snapshot = PartySnapshot {
        room,
        code: None,
        shared: true,
        waiting: false,
        near: false,
        revision: 3,
        sequence: 6,
        programme: Some(PartyProgramme {
            order: None,
            occurrence: Some(occurrence),
            channel: Some(Text::new("Mix").unwrap()),
            queue_revision: 1,
            queue: vec![],
            blocked: false,
            live: Some(ChannelLink {
                channel,
                previous: true,
                next: true,
                next_turn: false,
                playlist: Some(PlaylistLink {
                    personal_queue: false,
                    library: Uuid::new_v4(),
                    entry: Uuid::new_v4(),
                    rendition: Uuid::new_v4(),
                    individual: false,
                    record_listens: true,
                }),
            }),
        }),
        media: Some(PartyMedia {
            item: Uuid::new_v4(),
            file: Uuid::new_v4(),
            episode: false,
            title: Text::new("Opening").unwrap(),
            duration_us: None,
        }),
        timeline: PlaybackTimeline {
            clock_id: boot,
            anchor_us: 0,
            position_us: 0,
            rate_ppm: 0,
        },
        members: [true, false]
            .into_iter()
            .map(|host| PartyMember {
                id: Uuid::new_v4(),
                host,
                yours: !host,
                can_host: false,
                name: Text::new("Listener").unwrap(),
                platform: Text::new("Desktop").unwrap(),
                health: PartyHealth::Ready,
            })
            .collect(),
    };
    state.remote.linked = true;
    let client = &mut state.remote.party.client;
    // A channel-only welcome must not authorize a playlist payload.
    client.step(
        PartyInput::Welcome {
            boot,
            version: Some(CHANNEL_VERSION),
        },
        0,
    );
    let incompatible = client.step(
        PartyInput::Request {
            request: PartyRequest::WatchChannel {
                channel,
                alone: false,
            },
        },
        1,
    );
    let ClientFrame::Intent { id: request, .. } = incompatible.outgoing[0]
    else {
        panic!()
    };
    let discarded = client.step(
        PartyInput::Received {
            event: PartyEvent::Joined {
                request,
                snapshot: snapshot.clone(),
            },
        },
        2,
    );
    assert!(discarded.view.current.is_none());
    let client = &mut state.remote.party.client;
    *client = PartyClient::new(Uuid::new_v4());
    client.step(
        PartyInput::Welcome {
            boot,
            version: Some(LISTENING_VERSION),
        },
        0,
    );
    let admission = client.step(
        PartyInput::Request {
            request: PartyRequest::WatchChannel {
                channel,
                alone: false,
            },
        },
        1,
    );
    let ClientFrame::Intent { id: request, .. } = admission.outgoing[0] else {
        panic!()
    };
    client.step(
        PartyInput::Received {
            event: PartyEvent::Joined {
                request,
                snapshot: snapshot.clone(),
            },
        },
        2,
    );
    assert!(listening_here(&state, channel));
    let frames = crate::remote::test_protocol_frames(&state);
    let mut messages = frames.lock().await;
    while messages.try_recv().is_ok() {}
    drop(update(&mut state, Input::ChannelStep(LiveNavigation::Next)));
    fn prompt(state: &State) -> Uuid {
        let Some(Confirm::Playlist { id, .. }) = &state.remote.party.confirm
        else {
            panic!("no track prompt")
        };
        *id
    }
    let cancelled = prompt(&state);
    drop(update(&mut state, Input::Back));
    drop(update(&mut state, Input::ConfirmTrack(cancelled)));
    assert!(messages.try_recv().is_err());
    let catalog = PartyCatalog::Playlist {
        channel,
        occurrence,
    };
    drop(update(&mut state, Input::Catalog(catalog.clone(), 0)));
    let ClientFrame::Intent {
        id: request,
        intent:
            Intent::Party {
                request: PartyRequest::Find { .. },
            },
        ..
    } = messages.try_recv().unwrap()
    else {
        panic!()
    };
    let choice = PartyResult {
        choice: PartyChoice::Queued { entry },
        title: Text::new("Second").unwrap(),
    };
    let page = PartyPage {
        catalog,
        offset: 0,
        more: false,
        results: vec![choice.clone()],
    };
    drop(receive(&mut state, PartyEvent::Results { request, page }));
    drop(update(&mut state, Input::Select(choice.clone())));
    assert!(matches!(
        &state.remote.party.confirm,
        Some(Confirm::Playlist {
            request: PartyRequest::PlaylistPick { .. },
            ..
        })
    ));
    drop(update(
        &mut state,
        Input::ChannelStep(LiveNavigation::Previous),
    ));
    assert!(matches!(
        &state.remote.party.confirm,
        Some(Confirm::Playlist {
            request: PartyRequest::PlaylistPick { .. },
            ..
        })
    ));
    let stale = prompt(&state);
    snapshot.revision += 1;
    snapshot.sequence += 1;
    drop(receive(&mut state, PartyEvent::Changed { snapshot }));
    drop(update(&mut state, Input::ConfirmTrack(stale)));
    assert!(messages.try_recv().is_err());
    drop(update(&mut state, Input::Select(choice)));
    let selected = prompt(&state);
    drop(update(&mut state, Input::ConfirmTrack(stale)));
    drop(update(&mut state, Input::ConfirmTrack(cancelled)));
    drop(update(&mut state, Input::Confirm));
    assert!(messages.try_recv().is_err());
    assert_eq!(prompt(&state), selected);
    drop(update(&mut state, Input::ConfirmTrack(selected)));
    let ClientFrame::Intent {
        intent: Intent::Party { request },
        ..
    } = messages.try_recv().unwrap()
    else {
        panic!()
    };
    assert_eq!(
        request,
        PartyRequest::PlaylistPick {
            room,
            occurrence,
            revision: 4,
            entry
        }
    );
    drop(update(&mut state, Input::ConfirmTrack(selected)));
    assert!(messages.try_recv().is_err());
}

#[tokio::test]
async fn playlist_slow_device_action_cancels_only_the_selected_request() {
    let (mut state, _server) =
        Box::pin(fixture_transport(|_| {}, vec![])).await;
    state.remote.party.client = PartyClient::new(Uuid::new_v4());
    let station = Uuid::new_v4();
    let mut last = None;
    for _ in 0..2 {
        let ticket = Uuid::new_v4();
        state.remote.party.starting_queue = Some((station, false, ticket));
        drop(request(
            &mut state,
            PartyRequest::PlayQueue {
                station,
                position_us: 600_000,
                playing: false,
            },
        ));
        assert!(view(&state).joining);
        assert_eq!(pending_listener(&state).unwrap().0, ticket);
        assert_eq!(super::view::panel_title(&state), "Group listening");
        if let Some(old) = last {
            drop(update(&mut state, Input::CancelChannel(old)));
            assert!(view(&state).joining);
            assert_eq!(pending_listener(&state).unwrap().0, ticket);
        }
        drop(update(&mut state, Input::CancelChannel(ticket)));
        assert!(!view(&state).joining && pending_listener(&state).is_none());
        assert!(state.remote.party.notice.is_none());
        last = Some(ticket);
    }
    drop(welcome(&mut state, Uuid::new_v4(), Some(LISTENING_VERSION)));
    let frames = crate::remote::test_protocol_frames(&state);
    let mut messages = frames.lock().await;
    while let Ok(frame) = messages.try_recv() {
        assert!(!matches!(
            frame,
            ClientFrame::Intent {
                intent: Intent::Party {
                    request: PartyRequest::PlayQueue { .. }
                },
                ..
            }
        ));
    }
}

/// A cancelled selection, stale transport or account transition may never
/// turn into an insertion after a different occurrence has opened.
#[tokio::test]
async fn mixed_order_confirmations_are_scoped_to_one_play() {
    use ferrex_core::api::types::catalog::{ItemId, ItemRef, LibraryId};
    let (mut state, _server) =
        Box::pin(fixture_transport(|_| {}, vec![])).await;
    let boot = Uuid::new_v4();
    let room = Uuid::new_v4();
    let mut scene = PartySnapshot {
        room,
        code: Some(Text::new("ABC234").unwrap()),
        shared: false,
        waiting: false,
        near: false,
        revision: 1,
        sequence: 1,
        timeline: PlaybackTimeline {
            clock_id: boot,
            anchor_us: 0,
            rate_ppm: 0,
            position_us: 0,
        },
        programme: Some(PartyProgramme {
            live: None,
            channel: None,
            occurrence: Some(room),
            queue: Vec::new(),
            queue_revision: 1,
            blocked: false,
            order: Some(OrderLink {
                listed: false,
                previous: false,
                next: true,
                music: None,
                record_history: true,
                waiting_for_access: false,
                can_continue: false,
            }),
        }),
        media: Some(PartyMedia {
            title: Text::new("Film").unwrap(),
            item: Uuid::new_v4(),
            file: Uuid::new_v4(),
            duration_us: None,
            episode: false,
        }),
        members: vec![PartyMember {
            host: true,
            yours: true,
            can_host: true,
            id: Uuid::new_v4(),
            health: PartyHealth::Ready,
            name: Text::new("Viewer").unwrap(),
            platform: Text::new("Desktop").unwrap(),
        }],
    };
    state.remote.linked = true;
    state.remote.party.client.step(
        PartyInput::Welcome {
            boot,
            version: Some(ORDER_VERSION),
        },
        0,
    );
    let frames = crate::remote::test_protocol_frames(&state);
    let mut messages = frames.lock().await;
    while messages.try_recv().is_ok() {}
    let mut share = |state: &mut State| {
        drop(share_order(
            state,
            Uuid::new_v4(),
            3,
            Uuid::new_v4(),
            0,
            false,
            None,
            |_| panic!("late callback"),
        ));
        loop {
            if let ClientFrame::Intent {
                id,
                intent:
                    Intent::Party {
                        request: PartyRequest::ShareOrder { .. },
                    },
            } = messages.try_recv().unwrap()
            {
                break id;
            }
        }
    };
    let request = share(&mut state);
    state.domains.player.state.playback_attempt += 1;
    drop(receive(
        &mut state,
        PartyEvent::Joined {
            request,
            snapshot: scene.clone(),
        },
    ));
    assert!(!in_order(&state));
    assert!(!opening(&state));
    // Gapless transitions can replace the catalog session in the same
    // attempt and generation, even when the recording repeats.
    let request = share(&mut state);
    assert!(sharing_order(&state));
    let pending = state.remote.party.starting_order.as_mut().unwrap();
    pending.session = Some(Uuid::new_v4());
    drop(receive(
        &mut state,
        PartyEvent::Joined {
            request,
            snapshot: scene.clone(),
        },
    ));
    assert!(!in_order(&state));
    assert!(!sharing_order(&state));
    let request = share(&mut state);
    let joined = state.remote.party.client.step(
        PartyInput::Received {
            event: PartyEvent::Joined {
                request,
                snapshot: scene.clone(),
            },
        },
        2,
    );
    assert!(matches!(joined.effect, Some(PartyEffect::Load { .. })));
    assert_eq!(channel_occurrence(&state), Some(room));
    assert_eq!(order_scope(&state), Some((room, 1)));
    assert!(!order_host_ready(&state));
    while messages.try_recv().is_ok() {}
    let choose = |state: &mut State| {
        let target = PlayTarget {
            reference: ItemRef {
                library: LibraryId(Uuid::new_v4()),
                item: ItemId(Uuid::new_v4()),
            },
            kind: QueueMedia::Catalog,
            version: None,
        };
        drop(
            group_insert(state, target, |_, _| {
                panic!("unexpected personal start")
            })
            .unwrap(),
        );
        let Some(Confirm::Insert { id, .. }) = &state.remote.party.confirm
        else {
            panic!()
        };
        *id
    };
    let first = choose(&mut state);
    drop(update(&mut state, Input::Back));
    drop(update(&mut state, Input::ConfirmTrack(first)));
    assert!(messages.try_recv().is_err());
    let pending = choose(&mut state);
    scene.revision += 1;
    scene.sequence += 1;
    scene.programme.as_mut().unwrap().occurrence = Some(Uuid::new_v4());
    state.remote.party.client.step(
        PartyInput::Received {
            event: PartyEvent::Changed {
                snapshot: scene.clone(),
            },
        },
        3,
    );
    drop(update(&mut state, Input::ConfirmTrack(pending)));
    assert!(messages.try_recv().is_err());
    let fresh = choose(&mut state);
    drop(update(&mut state, Input::ConfirmTrack(fresh)));
    let ClientFrame::Intent {
        intent:
            Intent::Party {
                request: PartyRequest::OrderInsert { occurrence, .. },
            },
        ..
    } = messages.try_recv().unwrap()
    else {
        panic!()
    };
    assert_eq!(Some(occurrence), scene.occurrence());
    drop(update(&mut state, Input::ConfirmTrack(fresh)));
    assert!(messages.try_recv().is_err());

    // A guest may start another private play while the invitation is
    // in flight. Even an admitted seat cannot retire that new player.
    drop(withdraw(&mut state));
    order_receiver(&mut state, Some(|_| panic!("stale guest retirement")));
    let code = scene.code.take().unwrap();
    let mut host = scene.members[0].clone();
    host.yours = false;
    host.id = Uuid::new_v4();
    scene.members[0].host = false;
    scene.members.push(host);
    drop(super::request(&mut state, PartyRequest::Join { code }));
    assert!(sharing_order(&state));
    let request = loop {
        if let ClientFrame::Intent {
            id,
            intent:
                Intent::Party {
                    request: PartyRequest::Join { .. },
                },
        } = messages.try_recv().unwrap()
        {
            break id;
        }
    };
    state.domains.player.state.playback_attempt += 1;
    drop(receive(
        &mut state,
        PartyEvent::Joined {
            request,
            snapshot: scene,
        },
    ));
    assert!(!in_order(&state));
    assert!(!sharing_order(&state));
    assert!(!opening(&state));

    // An active queue gets a local, single-use confirmation. A generic
    // confirm, another prompt, or a repeat play cannot answer this offer.
    while messages.try_recv().is_ok() {}
    let input = PartyRequest::JoinOwn { room };
    drop(join(&mut state, input));
    let Some(Confirm::Receiver { id, .. }) = &state.remote.party.confirm else {
        panic!("private replacement must be confirmed");
    };
    let id = *id;
    drop(update(&mut state, Input::Confirm));
    drop(update(&mut state, Input::ConfirmTrack(Uuid::new_v4())));
    assert!(messages.try_recv().is_err());
    state.domains.player.state.playback_attempt += 1;
    drop(update(&mut state, Input::ConfirmTrack(id)));
    assert!(messages.try_recv().is_err());
    assert!(!sharing_order(&state));

    // A remote offer can be cancelled locally without accepting a seat.
    let ticket = Uuid::new_v4();
    let prompt = DevicePrompt {
        ticket,
        local_request: None,
        hosting: false,
        expected: None,
    };
    state.remote.party.confirm =
        orders::receiver(&state, orders::Offer::Output(prompt, Instant::now()));
    drop(update(&mut state, Input::Confirm));
    assert!(messages.try_recv().is_err());
    drop(update(&mut state, Input::Back));
    assert!(matches!(messages.try_recv().unwrap(), ClientFrame::Intent {
        intent: Intent::Party { request: PartyRequest::DeclineDevice { ticket: declined } }, ..
    } if declined == ticket));
    assert!(!sharing_order(&state));
}

#[tokio::test]
async fn mixed_order_collection_groups_require_a_current_offer_and_an_explicit_launch()
 {
    let (mut state, _server) =
        Box::pin(fixture_transport(|_| {}, vec![])).await;
    let boot = Uuid::new_v4();
    let collection = Uuid::new_v4();
    state.remote.linked = true;
    drop(welcome(&mut state, boot, Some(ORDER_VERSION)));
    assert!(!collection_groups(&state));
    drop(list_collection(&mut state, collection, 7));
    assert!(state.remote.party.confirm.is_none());
    drop(welcome(&mut state, boot, Some(LISTED_VERSION)));
    assert!(collection_groups(&state));
    let frames = crate::remote::test_protocol_frames(&state);
    let mut messages = frames.lock().await;
    while messages.try_recv().is_ok() {}
    drop(refresh_collection_group(&mut state, collection, 0));
    let ClientFrame::Intent {
        id,
        intent:
            Intent::Party {
                request: PartyRequest::FindCollection { revision: 0, .. },
            },
    } = messages.try_recv().unwrap()
    else {
        panic!("expected a silent availability check")
    };
    assert!(!collection_group_available(&state, collection, 0));
    drop(receive(
        &mut state,
        PartyEvent::CollectionOffer {
            request: id,
            groups: vec![CollectionGroup {
                ordinal: 1,
                screen: None,
                ticket: Uuid::new_v4(),
                host: Text::new("First").unwrap(),
                listening: 1,
                partial: true,
            }],
        },
    ));
    assert!(collection_group_available(&state, collection, 0));
    assert!(!collection_group_available(&state, collection, 7));
    assert!(!view(&state).joining && !is_open(&state));
    drop(refresh_collection_group(&mut state, collection, 0));
    assert!(messages.try_recv().is_err());
    drop(list_collection(&mut state, collection, 7));
    let Some(Confirm::Receiver {
        id,
        offer: orders::Offer::List(_, 7),
        ..
    }) = &state.remote.party.confirm
    else {
        panic!("must confirm listing");
    };
    let stale = *id;
    drop(update(&mut state, Input::Back));
    drop(update(&mut state, Input::ConfirmTrack(stale)));
    assert!(!view(&state).joining && !sharing_order(&state));
    drop(find_collection_group(&mut state, collection, 7));
    let request = loop {
        let ClientFrame::Intent {
            id,
            intent: Intent::Party { request },
        } = messages.try_recv().unwrap()
        else {
            continue;
        };
        match request {
            PartyRequest::FindCollection {
                collection: id2,
                revision: 7,
            } if id2 == collection => break id,
            PartyRequest::Discover => continue,
            _ => panic!("no implicit launch"),
        }
    };
    let ticket = Uuid::new_v4();
    let result = |request| PartyEvent::CollectionOffer {
        request,
        groups: vec![
            CollectionGroup {
                ordinal: 1,
                screen: None,
                ticket: Uuid::new_v4(),
                host: Text::new("First").unwrap(),
                listening: 1,
                partial: false,
            },
            CollectionGroup {
                ordinal: 2,
                screen: None,
                ticket,
                host: Text::new("First").unwrap(),
                listening: 1,
                partial: true,
            },
        ],
    };
    drop(receive(&mut state, result(Uuid::new_v4())));
    assert!(state.remote.party.confirm.is_none());
    drop(receive(&mut state, result(request)));
    let Some(Confirm::Groups { choices, .. }) = &state.remote.party.confirm
    else {
        panic!()
    };
    assert_ne!(listed::label(&choices[0]), listed::label(&choices[1]));
    drop(update(&mut state, Input::ChooseGroup(Uuid::new_v4())));
    assert!(matches!(
        state.remote.party.confirm,
        Some(Confirm::Groups { .. })
    ));
    assert!(messages.try_recv().is_err());
    drop(update(&mut state, Input::ChooseGroup(ticket)));
    let Some(Confirm::Receiver {
        id,
        offer: orders::Offer::Join(_, true, _),
        ..
    }) = &state.remote.party.confirm
    else {
        panic!("must confirm partial access");
    };
    let fresh = *id;
    drop(update(&mut state, Input::ConfirmTrack(stale)));
    assert!(messages.try_recv().is_err());
    drop(update(&mut state, Input::ConfirmTrack(fresh)));
    assert!(matches!(messages.try_recv().unwrap(), ClientFrame::Intent {
        intent: Intent::Party { request: PartyRequest::JoinCollection { ticket: selected } }, ..
    } if selected == ticket));
    assert!(sharing_order(&state));
}

#[tokio::test]
async fn mixed_order_remote_add_waits_for_source_consent_and_binds_the_order() {
    let (mut state, _server) =
        Box::pin(fixture_transport(|_| {}, vec![])).await;
    state.remote.linked = true;
    state.remote.state.accepts_remote_start = false;
    drop(welcome(&mut state, Uuid::new_v4(), Some(LISTED_VERSION)));
    let mut session = crate::remote::tests::session();
    session.control_only = true;
    state.domains.player.state.current_media_id =
        Some(MediaID::Movie(MovieID(session.item.id)));
    state.remote.state.session = Some(session.clone());
    let frames = crate::remote::test_protocol_frames(&state);
    let mut messages = frames.lock().await;
    while messages.try_recv().is_ok() {}
    order_receiver(&mut state, Some(|_| Task::none()));
    order_add(
        &mut state,
        Some(|s| {
            share_order_on_devices(
                s,
                Uuid::new_v4(),
                1,
                Uuid::new_v4(),
                0,
                true,
                None,
                |_| Task::none(),
            )
        }),
    );
    let expected = Some((&session).into());
    assert!(
        matches!(messages.try_recv().unwrap(),ClientFrame::Intent{intent:Intent::Party{request:PartyRequest::OrderOutput{session:published}},..} if published==expected)
    );
    for stale in [true, false] {
        let ticket = Uuid::new_v4();
        let prompt = DevicePrompt {
            ticket,
            expected,
            hosting: true,
            local_request: None,
        };
        drop(promotion::prepare(&mut state, prompt, Some(&session)));
        let Some(Confirm::Receiver { id, .. }) = &state.remote.party.confirm
        else {
            panic!("source confirmation")
        };
        let id = *id;
        drop(update(&mut state, Input::Confirm));
        assert!(!view(&state).joining);
        if stale {
            state.domains.player.state.playback_attempt += 1;
        }
        drop(update(&mut state, Input::ConfirmTrack(id)));
        loop {
            match messages.try_recv().unwrap() {
                ClientFrame::Intent {
                    intent:
                        Intent::Party {
                            request: PartyRequest::Discover,
                        },
                    ..
                } => continue,
                ClientFrame::Intent {
                    intent:
                        Intent::Party {
                            request:
                                PartyRequest::DeclineDevice { ticket: declined },
                        },
                    ..
                } if stale && declined == ticket => break,
                ClientFrame::Intent {
                    intent:
                        Intent::Party {
                            request:
                                PartyRequest::ShareOrder {
                                    add: Some(accepted),
                                    ..
                                },
                        },
                    ..
                } if !stale && accepted == ticket => break,
                _ => panic!("unexpected admission"),
            }
        }
        assert_eq!(view(&state).joining, !stale);
    }
}
