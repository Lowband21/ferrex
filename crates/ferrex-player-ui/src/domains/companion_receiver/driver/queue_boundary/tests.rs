//! SDK/native counter admission only; no process-local native proof is minted.
use super::*;
use ferrex_core::{
    api::types::channels::{
        CanonicalMediaKey, CanonicalProvider, ChannelProgressPolicy,
    },
    domain::watch::{
        OrdinaryViewingBinding, OrdinaryViewingObservationRequest,
        OrdinaryViewingTerminal,
    },
    player_prelude::{MediaID, MovieID},
};

#[test]
fn original_eof_keeps_delivery_row_and_native_counters_independent() {
    let device = Uuid::from_u128(9);
    let binding = OrdinaryViewingBinding {
        version: 1,
        viewing_id: Uuid::from_u128(30),
        delivery_id: Uuid::from_u128(31),
        media_id: MediaID::Movie(MovieID::new_uuid()),
        canonical_media_key: CanonicalMediaKey::Movie {
            provider: CanonicalProvider::Tmdb,
            movie_id: 550,
        },
        device_id: device,
        server_generation: 3,
        revision: 9,
        progress_policy: ChannelProgressPolicy::Ordinary,
    };
    let eof = IdentifiedObservation::Ordinary {
        request: OrdinaryViewingObservationRequest {
            command_id: Uuid::from_u128(32),
            binding: binding.clone(),
            expected_viewing_revision: 10,
            local_engine_generation: 71,
            event_sequence: 91,
            position_ms: 1000,
            duration_ms: None,
            terminal: OrdinaryViewingTerminal::Eof,
        },
    };
    let snapshot = ReceiverSnapshot {
        native_observation_revision: None,
        version: 1,
        fence: ReceiverFence {
            incarnation: Uuid::from_u128(5),
            control_epoch: 1,
            local_generation: 29,
        },
        sequence: 8,
        context: Some(PlaybackContext::Ordinary { binding }),
        state: RuntimeState::Ended,
        position: Some(ConfirmedPosition {
            event_sequence: 19,
            position_ms: 1000,
            duration_ms: None,
        }),
        volume: None,
        audio_tracks: vec![],
        subtitle_tracks: vec![],
        selected_audio: None,
        selected_subtitle: None,
        capabilities: ReceiverCapabilities {
            contexts: vec![ContextKind::Ordinary],
            actions: vec![ActionKind::QueueMove, ActionKind::QueueRemove],
        },
    };
    let bytes = serde_json::to_vec(&eof).unwrap();
    assert!(admit_original_eof(&eof, &snapshot, device, Some(9)).is_ok());
    assert!(admit_original_eof(&eof, &snapshot, device, Some(10)).is_ok());
    assert!(admit_original_eof(&eof, &snapshot, device, Some(11)).is_err());
    assert_eq!(bytes, serde_json::to_vec(&eof).unwrap());
    let mut malformed = eof.clone();
    let IdentifiedObservation::Ordinary { request } = &mut malformed else {
        unreachable!()
    };
    request.expected_viewing_revision = 0;
    assert!(
        admit_original_eof(&malformed, &snapshot, device, Some(9)).is_err()
    );
    let mut rewritten = eof.clone();
    let IdentifiedObservation::Ordinary { request } = &mut rewritten else {
        unreachable!()
    };
    request.binding.revision = 10;
    assert!(
        admit_original_eof(&rewritten, &snapshot, device, Some(9)).is_err()
    );
    let mut changed_sample = snapshot.clone();
    changed_sample.position.as_mut().unwrap().duration_ms = Some(1000);
    assert!(
        admit_original_eof(&eof, &changed_sample, device, Some(9)).is_err()
    );
}
