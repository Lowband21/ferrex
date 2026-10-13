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
