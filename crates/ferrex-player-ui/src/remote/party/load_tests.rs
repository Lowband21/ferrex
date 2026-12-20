//! A cold guest reads metadata over a disposable HTTP connection and enters
//! the ordinary admission path. Stop before any stream ticket or decoder.
use super::*;
use crate::domains::ui::{
    home_rows::runtime::layout::tests::fixture_transport, messages::UiMessage,
};
use ferrex_core::{
    api::types::{ApiResponse, media_references::*},
    player_prelude::{LibraryId, MovieBatchId},
};
use ferrex_player_api::testing::media_fixtures::movie_reference;
use ferrex_player_playback::contract::{
    PlaybackCapabilities, PlaybackSnapshot, PlaybackTarget,
};
use futures::StreamExt;

#[tokio::test]
async fn watch_party_cold_guest_uses_the_live_grant_and_only_the_new_player() {
    for revoke in [true, false] {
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
                request: PartyRequest::Join {
                    code: Text::new("ABC234").unwrap(),
                },
            },
            1,
        );
        let ClientFrame::Intent { id: request, .. } = admission.outgoing[0]
        else {
            panic!()
        };
        let snapshot = PartySnapshot {
            room,
            code: None,
            shared: true,
            waiting: false,
            revision: 3,
            sequence: 6,
            programme: Some(PartyProgramme {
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
                .map(|host| PartyMember {
                    id: Uuid::new_v4(),
                    host,
                    yours: !host,
                    can_host: false,
                    name: Text::new("Viewer").unwrap(),
                    platform: Text::new("Desktop").unwrap(),
                    health: PartyHealth::Loading,
                })
                .collect(),
        };
        let task =
            receive(&mut state, PartyEvent::Joined { request, snapshot });
        let mut stream = iced_runtime::task::into_stream(task).unwrap();
        let Some(iced_runtime::Action::Output(DomainMessage::Remote(hydrated))) =
            stream.next().await
        else {
            panic!("missing metadata response");
        };
        server.join().unwrap();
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
        let mut starts = iced_runtime::task::into_stream(task).unwrap();
        let start = loop {
            match starts.next().await {
                Some(iced_runtime::Action::Output(DomainMessage::Ui(
                    UiMessage::Playback(PlaybackMessage::Ordinary(
                        ordinary::Message::Start(value),
                    )),
                ))) => break value,
                Some(_) => {}
                None => panic!("no ordinary start for the admitted guest"),
            }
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
        player.external_mpv_snapshot = Some(old);
        tick(&mut state, &mut vec![]);
        assert!(active(&state) && state.remote.party.bound.is_none());
        // End crosses the prepared kickoff. Do not open it a turn later.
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
