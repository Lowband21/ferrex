use super::*;
use ferrex_core::player_prelude::{AuthToken, LibraryId, MediaID, MovieID};
use ferrex_model::channels::CanonicalProvider;
use ferrex_player_api::{services::api::ApiService, testing::TestApiService};
use ferrex_player_auth::types::{AuthenticationFlow, AuthenticationMode};
use ferrex_player_playback::channel_mode::{
    OrdinaryEngineObservation, OrdinaryObservationQueue,
};
use std::sync::Arc;

pub(super) async fn fixture() -> (State, Begin, OrdinaryViewingBinding) {
    let service = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let user = service.fetch_current_user().await.unwrap();
    let mut state = State::new("http://127.0.0.1:9".into());
    state.api_service = service;
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user: user.clone(),
        mode: AuthenticationMode::Online,
    };
    crate::connection::testing::bind(&mut state);
    let client = ferrex_player_api::ApiClient::new("http://127.0.0.1:9".into());
    client
        .set_token(Some(AuthToken {
            access_token: "fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }))
        .await;
    let api = client.personal_channel_api().unwrap();
    let scope = Scope::capture(&state).unwrap();
    state.ordinary_playback.scope = Some(scope.clone());
    state.ordinary_playback.api = Some(api.clone());
    let media_id = MediaID::Movie(MovieID::new_uuid());
    let binding = OrdinaryViewingBinding {
        version: 1,
        viewing_id: Uuid::new_v4(),
        media_id,
        canonical_media_key: CanonicalMediaKey::Movie {
            provider: CanonicalProvider::Tmdb,
            movie_id: 1,
        },
        device_id: Uuid::new_v4(),
        delivery_id: Uuid::new_v4(),
        server_generation: 1,
        revision: 1,
        progress_policy: ChannelProgressPolicy::Ordinary,
    };
    let request = BeginOrdinaryViewingRequest {
        intent: OrdinaryViewingStartIntent::ReplayFromBeginning,
        command_id: Uuid::new_v4(),
        media_id,
        resume_viewing_id: None,
    };
    let begin = Begin {
        channel_occurrence: None,
        require_identified: false,
        prepared: Some(api.prepare_ordinary_viewing(&request).unwrap()),
        request,
        start: Start {
            start_paused: false,
            catch_up: None,
            _admitted: super::super::update::Admitted::for_test(),
            media: MediaFile {
                id: Uuid::new_v4(),
                media_id,
                path: "fixture.mkv".into(),
                filename: "fixture.mkv".into(),
                size: 1,
                discovered_at: Default::default(),
                created_at: Default::default(),
                media_file_metadata: None,
                library_id: LibraryId(Uuid::new_v4()),
            },
            attempt: state.domains.player.state.playback_attempt,
            replay: true,
            position: Some(0.0),
            duration: 100.0,
            backend: BackendRequest::Auto,
        },
        fence: Fence::capture(&state).unwrap(),
        api,
        device: Some(binding.device_id),
        item_revision: None,
        sending: true,
        held: false,
        deliver: true,
        previous: None,
    };
    (state, begin, binding)
}

#[tokio::test]
async fn ordinary_root_uncertain_begin_keeps_replay_identity_and_rejects_unrelated_callbacks()
 {
    let (mut state, begin, binding) = fixture().await;
    let original = begin.request.clone();
    state.ordinary_playback.begin = Some(begin);
    let _ = update(
        &mut state,
        Message::Began(
            original.command_id,
            Err(invalid(PersonalDelivery::Uncertain)),
        ),
    );
    assert_eq!(
        state.ordinary_playback.begin.as_ref().unwrap().request,
        original
    );
    assert!(state.domains.player.state.identified_playback.is_none());
    let _ = update(&mut state, Message::Ready(Uuid::new_v4(), Ok(None)));
    let _ = update(
        &mut state,
        Message::Began(Uuid::new_v4(), Ok((binding.clone(), None))),
    );
    let _ = update(&mut state, Message::Retry);
    let retry = state.ordinary_playback.begin.as_ref().unwrap();
    assert_eq!(retry.request, original);
    assert_eq!(
        retry.prepared.as_ref().unwrap().command_id(),
        original.command_id
    );
    assert_eq!(retry.start.position, Some(0.0));
    assert!(retry.sending);
    // A later navigation settles the receipt without opening the old decoder.
    state.domains.player.state.begin_playback_attempt();
    let _ = update(
        &mut state,
        Message::Began(original.command_id, Ok((binding, None))),
    );
    assert!(state.ordinary_playback.begin.is_none());
    assert!(state.domains.player.state.identified_playback.is_none());
    assert!(state.domains.player.state.current_media_id.is_none());
}

#[tokio::test]
async fn cancelling_a_failed_start_cannot_block_a_later_play() {
    let (mut state, begin, binding) = fixture().await;
    let command = begin.request.command_id;
    state.ordinary_playback.begin = Some(begin);
    let _ = update(
        &mut state,
        Message::Began(command, Err(invalid(PersonalDelivery::Rejected))),
    );
    assert!(state.ordinary_playback.retry_available());
    cancel_pending(&mut state);
    assert!(state.ordinary_playback.error.is_none());
    assert!(!state.ordinary_playback.retry_available());
    let _ = update(&mut state, Message::Began(command, Ok((binding, None))));
    assert!(state.domains.player.state.current_media_id.is_none());
}

#[tokio::test]
async fn ordinary_root_observation_retry_preserves_actual_sample_and_matching_receipt_closes_old_delivery()
 {
    let (mut state, begin, binding) = fixture().await;
    let mut queue = OrdinaryObservationQueue::new(binding.clone());
    assert!(queue.capture(OrdinaryEngineObservation {
        local_engine_generation: 3,
        event_sequence: 7,
        position_ms: 42_000,
        duration_ms: Some(100_000),
        terminal: OrdinaryViewingTerminal::Stop,
    }));
    let request = queue.dispatch().unwrap();
    state
        .domains
        .player
        .state
        .ordinary_observations
        .insert(binding.delivery_id, queue);
    let prepared = begin.api.prepare_ordinary_observation(&request).unwrap();
    state.ordinary_playback.writes.insert(
        binding.delivery_id,
        Write {
            request: request.clone(),
            prepared,
            api: begin.api,
            sending: true,
        },
    );
    let _ = update(
        &mut state,
        Message::Observed(
            binding.delivery_id,
            Err(invalid(PersonalDelivery::Uncertain)),
        ),
    );
    cancel_pending(&mut state);
    assert!(state.ordinary_playback.retry_available());
    state.domains.player.state.last_valid_position = 999.0;
    let _ = update(&mut state, Message::Retry);
    let retry = state
        .ordinary_playback
        .writes
        .get(&binding.delivery_id)
        .unwrap();
    assert_eq!(retry.request, request);
    assert_eq!(retry.prepared.command_id(), request.command_id);
    let _ = before_finite(
        &mut state,
        ferrex_core::api::types::channels::ChannelCommand::Start {
            channel_id: Uuid::new_v4(),
        },
    );
    assert!(state.ordinary_playback.deferred.is_some());
    let receipt = OrdinaryViewingReceipt {
        command_id: request.command_id,
        viewing_id: binding.viewing_id,
        accepted_event_sequence: request.event_sequence,
        viewing_revision: 2,
        ordinary_watch_revision: 2,
        global_watch_revision: 1,
        completion_applied: false,
        playback_closed: true,
    };
    let mut wrong = receipt.clone();
    wrong.viewing_id = Uuid::new_v4();
    let _ = update(
        &mut state,
        Message::Observed(binding.delivery_id, Ok(wrong)),
    );
    assert_eq!(
        state.domains.player.state.ordinary_observations[&binding.delivery_id]
            .pending(),
        Some(&request)
    );
    assert!(state.ordinary_playback.deferred.is_some());
    let _ = update(
        &mut state,
        Message::Observed(binding.delivery_id, Ok(receipt)),
    );
    assert!(
        !state
            .domains
            .player
            .state
            .ordinary_observations
            .contains_key(&binding.delivery_id)
    );
    assert!(
        !state
            .ordinary_playback
            .writes
            .contains_key(&binding.delivery_id)
    );
    assert!(state.domains.player.state.current_media_id.is_none());
    assert!(state.ordinary_playback.deferred.is_none());
    assert_eq!(
        state.ordinary_playback.watch_read.unwrap().projections,
        Projections::AlreadyInvalidated
    );
}

#[tokio::test]
async fn watch_readback_does_not_refresh_home_twice_but_explicit_retry_can() {
    use crate::domains::ui::home_rows::runtime::layout;
    use ferrex_core::player_prelude::UserWatchState;

    let mut state = Box::pin(layout::tests::fixture()).await;
    assert!(layout::begin(&mut state).is_none());
    drop(read_after_invalidation(&mut state));
    let first = state.ordinary_playback.watch_read.unwrap();
    state.ordinary_playback.watch_revision += 1;
    // Another acknowledgement arrives mid-read. It has already scheduled its
    // own Home refresh, so only the progress read needs to catch up here.
    drop(refresh_watch(&mut state, Projections::AlreadyInvalidated));
    assert_eq!(state.ordinary_playback.watch_read.unwrap().id, first.id);
    let _ = update(
        &mut state,
        Message::Watch(first.id, Ok(UserWatchState::new())),
    );
    let latest = state.ordinary_playback.watch_read.unwrap();
    assert_ne!(first.id, latest.id);
    assert_eq!(latest.revision, state.ordinary_playback.watch_revision);
    let _ = update(&mut state, Message::Watch(first.id, Err(())));
    assert_eq!(state.ordinary_playback.watch_read.unwrap().id, latest.id);
    let _ = update(
        &mut state,
        Message::Watch(latest.id, Ok(UserWatchState::new())),
    );
    assert!(state.ordinary_playback.watch_read.is_none());
    assert!(state.domains.media.state.user_watch_state.is_some());
    assert!(layout::begin(&mut state).is_none());

    let _ = update(&mut state, Message::RefreshWatch);
    let explicit = state.ordinary_playback.watch_read.unwrap();
    let _ = update(
        &mut state,
        Message::Watch(explicit.id, Ok(UserWatchState::new())),
    );
    assert!(layout::begin(&mut state).is_some());
}

#[tokio::test]
async fn ordinary_root_replacement_account_revokes_pending_begin_and_old_unkeyed_progress()
 {
    let (mut state, begin, binding) = fixture().await;
    let id = begin.request.command_id;
    retain_identified_item(&mut state, binding.media_id);
    assert!(refuses_unkeyed_progress(&state, binding.media_id));
    state.ordinary_playback.begin = Some(begin);
    state.api_service = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    crate::connection::testing::bind(&mut state);
    let _ = update(&mut state, Message::Began(id, Ok((binding, None))));
    assert!(state.ordinary_playback.begin.is_none());
    assert!(state.ordinary_playback.identified_media.is_empty());
    assert!(state.domains.player.state.identified_playback.is_none());
}

#[tokio::test]
async fn ordinary_connected_projection_keeps_issued_delivery_and_original_reporter_fences()
 {
    use ferrex_core::api::types::companion::connected::{
        IdentifiedObservation, PlaybackContext,
    };
    use ferrex_player_playback::contract::{
        EventSequence, PlaybackCapabilities, PlaybackSnapshot, PlaybackTarget,
        SessionGeneration,
    };

    for remote_start in [false, true] {
        let (mut state, begin, mut issued) = Box::pin(fixture()).await;
        if remote_start {
            issued.revision = 9;
        }
        assert_eq!(connected_inputs(&state), (None, None));
        if remote_start {
            let initial_viewing_revision = issued.revision;
            // Reuse the existing fixture at the released consumer boundary. These
            // are the original Started fields and one queue installed by the
            // producer contract; this is not a fabricated native drain/start proof.
            // A new canonical issuance starts from its actual current row9.
            // The queue retains binding9 while only its independent row advances.
            let reporter = issued.clone();
            assert!(
                OrdinaryObservationQueue::with_viewing_revision(
                    reporter.clone(),
                    0
                )
                .is_none(),
                "the real lower constructor refuses malformed issuance9/row0"
            );
            let player = &mut state.domains.player.state;
            player.current_media_id = Some(issued.media_id);
            player.identified_playback =
                Some(IdentifiedPlaybackBinding::Ordinary(issued.clone()));
            player
                .accepted_ordinary_deliveries
                .insert(issued.delivery_id);
            player.ordinary_observations.insert(
                issued.delivery_id,
                OrdinaryObservationQueue::with_viewing_revision(
                    reporter,
                    initial_viewing_revision,
                )
                .expect("canonical issued9/row9"),
            );
            assert!(!accept_connected_start(
                &mut state,
                crate::domains::companion_receiver::runtime::StartedOrdinary {
                    binding: issued.clone(), initial_viewing_revision: 0,
                },
            ), "issuance9 with malformed initial row0 is refused by adoption, not by the serializer");
            assert!(state.ordinary_playback.connected_issued.is_none());
            assert!(accept_connected_start(
                &mut state,
                crate::domains::companion_receiver::runtime::StartedOrdinary {
                    binding: issued.clone(),
                    initial_viewing_revision,
                },
            ));
            assert_eq!(
                state.domains.player.state.ordinary_observations.len(),
                1
            );
            assert!(state.ordinary_playback.begin.is_none());
        } else {
            let command = begin.request.command_id;
            state.ordinary_playback.begin = Some(begin);
            let mut invalid_generation = issued.clone();
            invalid_generation.server_generation = i64::MAX as u64 + 1;
            let mut invalid_revision = issued.clone();
            invalid_revision.revision = i64::MAX as u64 + 1;
            for invalid_binding in [invalid_generation, invalid_revision] {
                drop(update(
                    &mut state,
                    Message::Began(command, Ok((invalid_binding, None))),
                ));
                assert!(
                    state.domains.player.state.identified_playback.is_none(),
                    "normal Begin must refuse ledger counters outside signed range"
                );
                assert!(state.ordinary_playback.connected_issued.is_none());
                assert_eq!(
                    state
                        .ordinary_playback
                        .begin
                        .as_ref()
                        .unwrap()
                        .request
                        .command_id,
                    command
                );
            }
            // Keep the original normal Begin case. Its returned source-resolution
            // task is deliberately not polled.
            let _ = update(
                &mut state,
                Message::Began(command, Ok((issued.clone(), None))),
            );
        }
        let context = Some(PlaybackContext::Ordinary {
            binding: issued.clone(),
        });
        assert_eq!(connected_inputs(&state), (context.clone(), None));
        assert_eq!(
            state.ordinary_playback.connected_issued.as_ref(),
            Some(&issued)
        );

        let generation = SessionGeneration::INITIAL;
        let mut event = EventSequence::new(7);
        let mut snapshot = PlaybackSnapshot::new(
            generation,
            PlaybackTarget::MPV_NATIVE_WINDOW,
            PlaybackCapabilities::default(),
        );
        snapshot.position = std::time::Duration::from_millis(42_000);
        snapshot.duration = Some(std::time::Duration::from_secs(100));
        snapshot.last_position_sequence = Some(event);
        state.domains.player.state.test_snapshot = Some(snapshot);
        let queue = state
            .domains
            .player
            .state
            .ordinary_observations
            .get_mut(&issued.delivery_id)
            .unwrap();
        assert!(queue.capture(OrdinaryEngineObservation {
            local_engine_generation: generation.get(),
            event_sequence: event.get(),
            position_ms: 42_000,
            duration_ms: Some(100_000),
            terminal: OrdinaryViewingTerminal::Heartbeat,
        }));
        let mut request = queue.dispatch().unwrap();
        let mut original_bytes = serde_json::to_vec(&request).unwrap();
        // The reporter owns this immutable request; the root only prepares its
        // existing HTTP task, which is also not polled.
        let _ = update(&mut state, Message::Observe(request.clone()));
        assert_eq!(
            connected_inputs(&state),
            (
                context.clone(),
                Some(IdentifiedObservation::Ordinary {
                    request: request.clone(),
                })
            )
        );

        if remote_start {
            let packet: serde_json::Value =
                serde_json::from_slice(&original_bytes).unwrap();
            assert_eq!(packet["binding"]["revision"], 9);
            assert_eq!(packet["expected_viewing_revision"], 9);
            assert_eq!(
                state.ordinary_playback.writes[&issued.delivery_id]
                    .prepared
                    .command_id(),
                request.command_id
            );
            eprintln!(
                "ordinary-ledger-packet-before-ack: {}",
                String::from_utf8(original_bytes.clone()).unwrap()
            );
            assert_eq!(request.binding.revision, 9);
            assert_eq!(request.expected_viewing_revision, 9);
            assert_eq!(
                serde_json::to_vec(
                    &state.ordinary_playback.writes[&issued.delivery_id]
                        .request
                )
                .unwrap(),
                original_bytes
            );
            let prepared_command = state.ordinary_playback.writes
                [&issued.delivery_id]
                .prepared
                .command_id();
            drop(update(
                &mut state,
                Message::Observed(
                    issued.delivery_id,
                    Err(invalid(PersonalDelivery::Uncertain)),
                ),
            ));
            drop(update(&mut state, Message::Retry));
            assert_eq!(
                serde_json::to_vec(
                    &state.ordinary_playback.writes[&issued.delivery_id]
                        .request
                )
                .unwrap(),
                original_bytes
            );
            assert_eq!(
                state.ordinary_playback.writes[&issued.delivery_id]
                    .prepared
                    .command_id(),
                prepared_command
            );
            assert_eq!(
                state.domains.player.state.ordinary_observations
                    [&issued.delivery_id]
                    .pending(),
                Some(&request)
            );
            let receipt = OrdinaryViewingReceipt {
                command_id: request.command_id,
                viewing_id: issued.viewing_id,
                accepted_event_sequence: request.event_sequence,
                viewing_revision: 10,
                ordinary_watch_revision: 1,
                global_watch_revision: 1,
                completion_applied: false,
                playback_closed: false,
            };
            // The actual original acknowledgement passes through the existing
            // adapter and Player reducer, advancing its one queue's row only.
            drop(update(
                &mut state,
                Message::Observed(issued.delivery_id, Ok(receipt)),
            ));
            assert!(matches!(&state.domains.player.state.identified_playback,
            Some(IdentifiedPlaybackBinding::Ordinary(binding)) if binding == &issued));
            assert_eq!(
                connected_inputs(&state),
                (context.clone(), None),
                "acknowledged row10 keeps immutable issuance9 and its original context"
            );
            assert_eq!(
                state.ordinary_playback.connected_issued.as_ref(),
                Some(&issued)
            );
            let queue = &state.domains.player.state.ordinary_observations
                [&issued.delivery_id];
            assert_eq!(queue.binding(), &issued);
            assert_eq!(queue.viewing_revision(), 10);
            event = event.next().unwrap();
            state
                .domains
                .player
                .state
                .test_snapshot
                .as_mut()
                .unwrap()
                .last_position_sequence = Some(event);
            let queue = state
                .domains
                .player
                .state
                .ordinary_observations
                .get_mut(&issued.delivery_id)
                .unwrap();
            assert!(queue.capture(OrdinaryEngineObservation {
                local_engine_generation: generation.get(),
                event_sequence: event.get(),
                position_ms: 42_000,
                duration_ms: Some(100_000),
                terminal: OrdinaryViewingTerminal::Heartbeat,
            }));
            request = queue.dispatch().unwrap();
            assert_eq!(request.binding.revision, 9);
            assert_eq!(request.expected_viewing_revision, 10);
            original_bytes = serde_json::to_vec(&request).unwrap();
            drop(update(&mut state, Message::Observe(request.clone())));
            let packet: serde_json::Value =
                serde_json::from_slice(&original_bytes).unwrap();
            assert_eq!(packet["binding"]["revision"], 9);
            assert_eq!(packet["expected_viewing_revision"], 10);
            assert_eq!(
                state.ordinary_playback.writes[&issued.delivery_id]
                    .prepared
                    .command_id(),
                request.command_id
            );
            eprintln!(
                "ordinary-ledger-packet-after-ack: {}",
                String::from_utf8(original_bytes.clone()).unwrap()
            );
            assert_eq!(
                connected_inputs(&state),
                (
                    context.clone(),
                    Some(IdentifiedObservation::Ordinary {
                        request: request.clone()
                    })
                ),
                "the next original packet keeps binding9 and uses actual row10"
            );
        }

        // Global watch projections do not replace delivery identity or row CAS.
        state.ordinary_playback.watch_revision = 999;
        assert_eq!(connected_inputs(&state).0, context);
        let original_binding =
            state.domains.player.state.identified_playback.clone();
        if let Some(IdentifiedPlaybackBinding::Ordinary(current)) =
            state.domains.player.state.identified_playback.as_mut()
        {
            current.revision += 1;
        } else {
            panic!("acknowledged ordinary delivery missing");
        }
        assert_eq!(
            connected_inputs(&state),
            (None, None),
            "changed immutable issuance is refused, never normalized as a row update"
        );
        state.domains.player.state.identified_playback = original_binding;
        assert_eq!(
            connected_inputs(&state).1,
            Some(IdentifiedObservation::Ordinary {
                request: request.clone()
            })
        );

        let sample = state.domains.player.state.test_snapshot.as_mut().unwrap();
        sample.generation = generation.next().unwrap();
        assert_eq!(connected_inputs(&state), (context.clone(), None));
        let sample = state.domains.player.state.test_snapshot.as_mut().unwrap();
        sample.generation = generation;
        sample.last_position_sequence = event.next();
        assert_eq!(connected_inputs(&state), (context.clone(), None));
        state
            .domains
            .player
            .state
            .test_snapshot
            .as_mut()
            .unwrap()
            .last_position_sequence = Some(event);

        let current = state.domains.player.state.identified_playback.clone();
        let media = state.domains.player.state.current_media_id.take();
        assert_eq!(
            connected_inputs(&state),
            (None, None),
            "a stale identified binding cannot stand in for the current player"
        );
        state.domains.player.state.current_media_id = media;
        state.domains.player.state.pending_identified_playback =
            current.clone();
        assert_eq!(connected_inputs(&state), (None, None));
        state.domains.player.state.pending_identified_playback = None;
        state.domains.player.state.channel_suspended = true;
        assert_eq!(connected_inputs(&state), (None, None));
        state.domains.player.state.channel_suspended = false;
        if let Some(IdentifiedPlaybackBinding::Ordinary(binding)) =
            state.domains.player.state.identified_playback.as_mut()
        {
            binding.delivery_id = Uuid::new_v4();
        }
        assert_eq!(connected_inputs(&state), (None, None));
        state.domains.player.state.identified_playback = current;

        // An API is replaced only with its server, which is a new epoch of
        // the lifecycle (D6); that fence is the session's, tested there.
        state.domains.auth.state.is_authenticated = false;
        assert_eq!(connected_inputs(&state), (None, None));
        state.domains.auth.state.is_authenticated = true;
        assert_eq!(connected_inputs(&state).0, context);
        assert_eq!(
            serde_json::to_vec(
                &state.ordinary_playback.writes[&issued.delivery_id].request
            )
            .unwrap(),
            original_bytes
        );
        assert_eq!(
            state.domains.player.state.ordinary_observations
                [&issued.delivery_id]
                .pending(),
            Some(&request)
        );
    }
}

/// D6 acceptance: when Ready follows Unavailable, the reads on screen are
/// refreshed by themselves. Progress recorded elsewhere while this device
/// was offline shows on the detail page the user is on once the connection
/// returns, and the page stays.
#[tokio::test]
async fn ready_after_unavailable_shows_the_watch_progress_recorded_meanwhile_on_the_same_page()
 {
    use crate::common::messages::DomainMessage as Domain;
    use crate::domains::ui::{
        messages::UiMessage, playback_ui::PlaybackMessage, types::ViewState,
        views::detail::page,
    };
    use ferrex_core::player_prelude::UpdateProgressRequest;
    use ferrex_model::media_type::VideoMediaType;
    use ferrex_presentation::play_intent::ProgressFact;
    use futures::StreamExt;

    let (mut state, _, binding) = fixture().await;
    let media = binding.media_id;
    let MediaID::Movie(movie_id) = media else {
        panic!("a movie fixture");
    };
    state.domains.ui.state.view = ViewState::MovieDetail { movie_id };
    state.domains.media.state.user_watch_state =
        Some(state.api_service.get_watch_state().await.unwrap());
    assert!(matches!(
        page::progress(&state, media),
        ProgressFact::Absent
    ));
    let snapshot = state.content_access.as_deref().cloned().unwrap();
    drop(crate::connection::testing::reverify(
        &mut state,
        Err(ferrex_presentation::connection_lifecycle::ConnectionFailure::Network),
    ));
    assert!(!state.connection.network_actions());
    state
        .api_service
        .update_progress(&UpdateProgressRequest {
            media_id: *media.as_uuid(),
            media_type: VideoMediaType::Movie,
            position: 600.0,
            duration: 6000.0,
            episode: None,
            last_media_uuid: None,
        })
        .await
        .unwrap();

    // The connection returns: the lifecycle reports the same session
    // restored, and the watch read it starts answers.
    let mut tasks = vec![crate::connection::testing::reverify(
        &mut state,
        Ok(snapshot),
    )];
    assert!(state.connection.network_actions());
    let mut read = false;
    while let Some(task) = tasks.pop() {
        let Some(mut actions) = iced_runtime::task::into_stream(task) else {
            continue;
        };
        while let Some(action) = actions.next().await {
            let iced_runtime::Action::Output(message) = action else {
                continue;
            };
            let mut inner = &message;
            while let Domain::ContentScoped { message, .. }
            | Domain::EndpointScoped { message, .. } = inner
            {
                inner = message;
            }
            if matches!(
                inner,
                Domain::Ui(UiMessage::Playback(PlaybackMessage::Ordinary(
                    Message::Watch(..)
                )))
            ) {
                read = true;
                tasks.push(crate::update::update(&mut state, message));
            }
        }
    }
    assert!(read, "Ready after Unavailable reads the watch state again");
    assert!(matches!(
        page::progress(&state, media),
        ProgressFact::Recorded { row } if row.position_ms > 0
    ));
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::MovieDetail { movie_id: shown } if shown == movie_id
    ));
}

#[test]
fn only_a_matching_stamped_mutation_rejection_retires_a_delivery() {
    use rejection::{Stage::*, terminal};
    let error = |code, status| {
        PersonalChannelError::from_server_code(code, status, true, true)
    };
    let stale = error("watch_stale_observation", 409);
    assert!(terminal(&stale, Observation));
    assert!(!terminal(&stale, Begin));
    assert!(terminal(
        &error("watch_observation_bounds", 400),
        Observation
    ));
    assert!(terminal(&error("watch_ending_changed", 409), Begin));
    assert!(!terminal(
        &error("watch_stale_observation", 503),
        Observation
    ));
    assert!(!terminal(&error("watch_retry", 503), Observation));
    assert!(!terminal(&error("watch_retry", 503), Begin));
    assert!(!terminal(
        &PersonalChannelError::from_server_code(
            "watch_stale_observation",
            409,
            true,
            false,
        ),
        Observation
    ));
    assert!(!terminal(
        &PersonalChannelError::from_server_code(
            "watch_ending_changed",
            409,
            false,
            true,
        ),
        Begin
    ));
}

#[tokio::test]
async fn stale_recovery_releases_the_attempt_without_reusing_the_old_offset() {
    let (mut state, mut begin, binding) = fixture().await;
    let id = begin.request.command_id;
    begin.request.resume_viewing_id = Some(binding.viewing_id);
    begin.request.intent = OrdinaryViewingStartIntent::Resume;
    begin.prepared =
        Some(begin.api.prepare_ordinary_viewing(&begin.request).unwrap());
    begin.previous = Some(binding.clone());
    let p = &mut state.domains.player.state;
    p.identified_playback =
        Some(IdentifiedPlaybackBinding::Ordinary(binding.clone()));
    p.ordinary_observations.insert(
        binding.delivery_id,
        OrdinaryObservationQueue::new(binding.clone()),
    );
    p.current_media_id = Some(binding.media_id);
    p.current_media = Some(begin.start.media.clone());
    p.ordinary_recovery_pending = true;
    p.pending_resume_position = Some(98.0);
    state.domains.media.state.pending_resume_position = Some(98.0);
    state.domains.ui.state.view = crate::domains::ui::types::ViewState::Player;
    state.ordinary_playback.begin = Some(begin);
    let _ = update(
        &mut state,
        Message::Began(
            id,
            Err(PersonalChannelError::from_server_code(
                "watch_viewing_resume_unavailable",
                409,
                true,
                true,
            )),
        ),
    );
    let p = &state.domains.player.state;
    assert!(!p.ordinary_recovery_pending);
    assert!(p.ordinary_observations.is_empty());
    assert!(p.pending_resume_position.is_none());
    assert!(p.current_media_id.is_none());
    assert!(state.domains.media.state.pending_resume_position.is_none());
    assert!(!state.ordinary_playback.retry_available());
    assert!(state.ordinary_playback.begin.is_none());
    assert!(state.ordinary_playback.watch_read.is_some());
    assert!(
        state
            .ordinary_playback
            .identified_media
            .contains(&binding.media_id)
    );
}

#[tokio::test]
async fn stale_observation_stops_only_its_writer_and_keeps_the_legacy_fence() {
    let (mut state, _, binding) = fixture().await;
    let mut queue = OrdinaryObservationQueue::new(binding.clone());
    let sample = OrdinaryEngineObservation {
        local_engine_generation: 3,
        event_sequence: 7,
        position_ms: 42_000,
        duration_ms: Some(100_000),
        terminal: OrdinaryViewingTerminal::Heartbeat,
    };
    assert!(queue.capture(sample.clone()));
    let request = queue.dispatch().unwrap();
    assert!(queue.capture(OrdinaryEngineObservation {
        event_sequence: 8,
        position_ms: 45_000,
        ..sample
    }));
    let delivery = binding.delivery_id;
    let identified = IdentifiedPlaybackBinding::Ordinary(binding.clone());
    let p = &mut state.domains.player.state;
    p.ordinary_observations.insert(delivery, queue);
    p.identified_playback = Some(identified.clone());
    p.current_media_id = Some(binding.media_id);
    finish::opened(&mut state, &binding, 42, false);
    let _ = observe(&mut state, request.clone());
    let _ = update(
        &mut state,
        Message::Observed(
            delivery,
            Err(PersonalChannelError::from_server_code(
                "watch_retry",
                503,
                true,
                true,
            )),
        ),
    );
    // It repeats by itself. Whoever does not want to wait can still ask.
    assert!(!state.ordinary_playback.retry_available());
    assert!(state.ordinary_playback.server_away());
    let _ = update(&mut state, Message::Retry);
    assert_eq!(state.ordinary_playback.writes[&delivery].request, request);
    let _ = update(
        &mut state,
        Message::Observed(
            delivery,
            Err(PersonalChannelError::from_server_code(
                "watch_viewing_binding_changed",
                409,
                true,
                true,
            )),
        ),
    );
    // A delayed dispatch and periodic reconciliation cannot revive the write.
    let _ = update(&mut state, Message::Observe(request));
    let _ = synchronize(&mut state);
    assert!(!pending_samples(&state));
    assert!(state.ordinary_playback.writes.is_empty());
    assert!(!state.ordinary_playback.retry_available());
    assert!(!state.ordinary_playback.finish.owns(delivery));
    assert!(state.ordinary_playback.watch_read.is_some());
    assert!(
        state
            .ordinary_playback
            .identified_media
            .contains(&binding.media_id)
    );
    assert_eq!(
        state.domains.player.state.identified_playback,
        Some(identified)
    );
    assert_eq!(
        state.domains.player.state.current_media_id,
        Some(binding.media_id)
    );
}
