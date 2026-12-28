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
        revision: 3,
        sequence: 6,
        programme: Some(PartyProgramme {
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
            Ok(identified.then_some(binding.device_id)),
        ),
    ));
    if identified {
        drop(ordinary::update(
            &mut state,
            ordinary::Message::Began(command, Ok(binding)),
        ));
    }
    tick(&mut state, &mut vec![]);
    assert!(
        watching(&state),
        "resolving the stream interrupted the host"
    );
    assert!(owns_renderer(&state));
    let p = &mut state.domains.player.state;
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

/// An open party decides what its screens play, whichever page Play is on.
#[tokio::test]
async fn play_from_home_and_from_details_is_the_partys_to_decide() {
    use crate::domains::ui::{
        home_rows::{
            actions::{self, Action},
            runtime::layout::{
                self,
                tests::{episode_reference, reference_route},
            },
        },
        library_ui::LibraryUiMessage,
    };
    let episode = MediaID::Episode(EpisodeID(Uuid::from_u128(21)));
    for home in [false, true] {
        let routes = if home {
            vec![reference_route(episode, episode_reference(20))]
        } else {
            vec![]
        };
        let (mut state, server) =
            Box::pin(fixture_transport(|_| {}, routes)).await;
        let (boot, room) = (Uuid::new_v4(), Uuid::new_v4());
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
                request: PartyRequest::Open { shared: true },
            },
            1,
        );
        let ClientFrame::Intent { id: request, .. } = admission.outgoing[0]
        else {
            panic!()
        };
        drop(receive(
            &mut state,
            PartyEvent::Joined {
                request,
                snapshot: PartySnapshot {
                    room,
                    code: Some(Text::new("ABC234").unwrap()),
                    shared: true,
                    waiting: false,
                    revision: 3,
                    sequence: 6,
                    programme: Some(PartyProgramme {
                        live: None,
                        occurrence: None,
                        channel: None,
                        queue_revision: 1,
                        queue: vec![],
                        blocked: false,
                    }),
                    media: None,
                    timeline: PlaybackTimeline {
                        clock_id: boot,
                        anchor_us: 0,
                        position_us: 0,
                        rate_ppm: 0,
                    },
                    members: vec![PartyMember {
                        id: Uuid::new_v4(),
                        host: true,
                        yours: true,
                        can_host: false,
                        name: Text::new("Viewer").unwrap(),
                        platform: Text::new("Desktop").unwrap(),
                        health: PartyHealth::Browsing,
                    }],
                },
            },
        ));
        assert!(continuous(&state) && view(&state).browsing);
        state.remote.party.page = Page::People;
        let before = state.domains.player.state.playback_attempt;
        let message = if home {
            let here = layout::visit(&state);
            let key = {
                let shown = layout::snapshot(&state).unwrap();
                shown.occurrences(&shown.wire().rows[0]).nth(2).unwrap().0
            };
            let click = actions::layout_message(
                &state,
                here,
                key.clone(),
                layout::poster_key(here, &key),
                Action::Play,
            )
            .expect("Home offers Play");
            let task =
                crate::domains::ui::update::update_ui(&mut state, click).task;
            let mut stream = iced_runtime::task::into_stream(task).unwrap();
            loop {
                match stream.next().await {
                    Some(iced_runtime::Action::Output(
                        message @ DomainMessage::Ui(UiMessage::Library(
                            LibraryUiMessage::HomeAction(
                                actions::Message::LayoutLoaded(..),
                            ),
                        )),
                    )) => break message,
                    Some(_) => {}
                    None => panic!("Home never answered its Play"),
                }
            }
        } else {
            // Details has the episode loaded and sends the message itself.
            state
                .domains
                .library
                .state
                .repo_accessor
                .upsert(episode_reference(20), &LibraryId(Uuid::from_u128(5)))
                .unwrap();
            DomainMessage::Ui(PlaybackMessage::PlayMediaWithId(episode).into())
        };
        server.join().unwrap();
        drop(crate::update::update(&mut state, message));
        tick(&mut state, &mut vec![]);
        let offered = matches!(state.remote.party.page, Page::Selection(_));
        let solo = state.domains.player.state.playback_attempt != before
            && state.domains.ui.state.navigation.playing();
        assert!(active(&state) && view(&state).browsing);
        assert!(offered && !solo, "from_home={home}");
    }
}
