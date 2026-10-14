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
        prepared: Some(api.prepare_ordinary_viewing(&request).unwrap()),
        request,
        start: Start {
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
            external: false,
            replay: true,
            position: Some(0.0),
            duration: 100.0,
            backend: BackendRequest::Auto,
        },
        fence: Fence::capture(&state).unwrap(),
        api,
        device: Some(binding.device_id),
        sending: true,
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
        Message::Began(Uuid::new_v4(), Ok(binding.clone())),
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
    let _ =
        update(&mut state, Message::Began(original.command_id, Ok(binding)));
    assert!(state.ordinary_playback.begin.is_none());
    assert!(state.domains.player.state.identified_playback.is_none());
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
    let _ = update(&mut state, Message::Began(id, Ok(binding)));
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

    let (mut state, begin, issued) = Box::pin(fixture()).await;
    assert_eq!(connected_inputs(&state), (None, None));
    let command = begin.request.command_id;
    state.ordinary_playback.begin = Some(begin);
    // The actual acknowledged Begin installs the normal player delivery. Its
    // returned source-resolution task is deliberately not polled.
    let _ = update(&mut state, Message::Began(command, Ok(issued.clone())));
    let context = Some(PlaybackContext::Ordinary {
        binding: issued.clone(),
    });
    assert_eq!(connected_inputs(&state), (context.clone(), None));
    assert_eq!(
        state.ordinary_playback.connected_issued.as_ref(),
        Some(&issued)
    );

    let generation = SessionGeneration::INITIAL;
    let event = EventSequence::new(7);
    let mut snapshot = PlaybackSnapshot::new(
        generation,
        PlaybackTarget::MPV_NATIVE_WINDOW,
        PlaybackCapabilities::default(),
    );
    snapshot.position = std::time::Duration::from_millis(42_000);
    snapshot.duration = Some(std::time::Duration::from_secs(100));
    snapshot.last_position_sequence = Some(event);
    state.domains.player.state.external_mpv_snapshot = Some(snapshot);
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
    let request = queue.dispatch().unwrap();
    let original_bytes = serde_json::to_vec(&request).unwrap();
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

    // Advancing watch rows or the current delivery receipt does not rewrite
    // the original issuance fence or the outstanding reporter's bytes.
    state.ordinary_playback.watch_revision = 999;
    if let Some(IdentifiedPlaybackBinding::Ordinary(current)) =
        state.domains.player.state.identified_playback.as_mut()
    {
        current.revision += 1;
    } else {
        panic!("acknowledged ordinary delivery missing");
    }
    assert_eq!(connected_inputs(&state).0, context);
    assert_eq!(
        connected_inputs(&state).1,
        Some(IdentifiedObservation::Ordinary {
            request: request.clone()
        })
    );

    let sample = state
        .domains
        .player
        .state
        .external_mpv_snapshot
        .as_mut()
        .unwrap();
    sample.generation = generation.next().unwrap();
    assert_eq!(connected_inputs(&state), (context.clone(), None));
    let sample = state
        .domains
        .player
        .state
        .external_mpv_snapshot
        .as_mut()
        .unwrap();
    sample.generation = generation;
    sample.last_position_sequence = event.next();
    assert_eq!(connected_inputs(&state), (context.clone(), None));
    state
        .domains
        .player
        .state
        .external_mpv_snapshot
        .as_mut()
        .unwrap()
        .last_position_sequence = Some(event);

    let current = state.domains.player.state.identified_playback.clone();
    state.domains.player.state.pending_identified_playback = current.clone();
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

    let api = state.api_service.clone();
    state.api_service = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    assert_eq!(connected_inputs(&state), (None, None));
    state.api_service = api;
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
        state.domains.player.state.ordinary_observations[&issued.delivery_id]
            .pending(),
        Some(&request)
    );
}
