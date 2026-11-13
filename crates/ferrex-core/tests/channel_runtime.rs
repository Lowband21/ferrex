//! Observable channel semantics independent of the database/engine adapters.
use ferrex_core::{api::types::channels::*, application::channels::*};
use ferrex_model::{EpisodeID, LibraryId, MediaID, MovieID};
use uuid::Uuid;

fn definition(media: &[MediaID]) -> ChannelDefinition {
    ChannelDefinition {
        id: Uuid::now_v7(),
        schema_version: 1,
        revision: 0,
        archived: false,
        collection_source_state: None,
        preview: ChannelPreview {
            preview_id: Uuid::now_v7(),
            schema_version: 1,
            expires_at: i64::MAX,
            content_hash: "fixture".into(),
            request: ChannelPreviewRequest {
                title: "Fixture".into(),
                library_id: LibraryId(Uuid::now_v7()),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: media.to_vec(),
                },
                policy: ChannelPolicy::default(),
            },
            entries: media
                .iter()
                .enumerate()
                .map(|(i, id)| ChannelEntry {
                    occurrence_id: Uuid::now_v7(),
                    media_id: *id,
                    title: format!("Item {i}"),
                    duration_ms: Some(600_000),
                    resume_position_ms: 0,
                    source_media_id: *id,
                    locked: false,
                })
                .collect(),
            warnings: vec![],
            authoring_provenance: None,
            collection_source: None,
        },
    }
}
fn request(
    mode: &ChannelMode,
    session: &ChannelSession,
    device: Uuid,
    command: ChannelCommand,
) -> ChannelCommandRequest {
    ChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: mode.revision,
        expected_session_revision: Some(session.revision),
        expected_definition_revision: None,
        device_id: device,
        command,
    }
}
fn observation(
    ticket: ChannelPlaybackTicket,
    sequence: u64,
    position_ms: u64,
) -> ChannelPlaybackObservation {
    ChannelPlaybackObservation {
        ticket,
        local_engine_generation: 7,
        event_sequence: sequence,
        position_ms,
        duration_ms: Some(600_000),
    }
}

#[test]
fn a123_b60_a123_then_exact_mixed_queue_and_stale_eof() {
    let movie = MediaID::Movie(MovieID(Uuid::now_v7()));
    let episode = MediaID::Episode(EpisodeID(Uuid::now_v7()));
    let final_movie = MediaID::Movie(MovieID(Uuid::now_v7()));
    let a = definition(&[movie, episode, final_movie]);
    let b = definition(&[movie]);
    let mut sessions = vec![new_channel_session(&a), new_channel_session(&b)];
    let mut mode = ChannelMode::default();
    let device = Uuid::now_v7();
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Start { channel_id: a.id },
    );
    let started = apply_channel_command(&mut mode, &mut sessions, &r).unwrap();
    assert!(started.watch_observation.is_none());
    let old_a = started.response.directive.unwrap();
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Switch {
            channel_id: b.id,
            observation: Some(observation(old_a.clone(), 1, 123_000)),
        },
    );
    let b_ticket = apply_channel_command(&mut mode, &mut sessions, &r)
        .unwrap()
        .response
        .directive
        .unwrap();
    assert_eq!(sessions[0].position_ms, 123_000);
    let r = request(
        &mode,
        &sessions[1],
        device,
        ChannelCommand::Switch {
            channel_id: a.id,
            observation: Some(observation(b_ticket, 1, 60_000)),
        },
    );
    let returned = apply_channel_command(&mut mode, &mut sessions, &r)
        .unwrap()
        .response
        .directive
        .unwrap();
    assert_eq!(returned.resume_position_ms, 123_000);
    assert_eq!(sessions[1].position_ms, 60_000);
    let before = (mode.clone(), sessions.clone());
    let stale = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Advance {
            ticket: old_a.clone(),
            reason: ChannelAdvanceReason::Eof,
            observation: Some(observation(old_a, 2, 600_000)),
        },
    );
    assert!(matches!(
        apply_channel_command(&mut mode, &mut sessions, &stale),
        Err(ChannelContractError::Conflict(_))
    ));
    assert_eq!((mode.clone(), sessions.clone()), before);
    let eof = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Advance {
            ticket: returned.clone(),
            reason: ChannelAdvanceReason::Eof,
            observation: Some(observation(returned, 2, 600_000)),
        },
    );
    let next = apply_channel_command(&mut mode, &mut sessions, &eof).unwrap();
    assert!(next.watch_observation.is_some());
    let episode_ticket = next.response.directive.unwrap();
    assert_eq!(episode_ticket.media_id, episode);
    assert!(matches!(
        apply_channel_command(&mut mode, &mut sessions, &eof),
        Err(ChannelContractError::Conflict(_))
    ));
    let skip = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Advance {
            ticket: episode_ticket,
            reason: ChannelAdvanceReason::UserSkip,
            observation: None,
        },
    );
    let next = apply_channel_command(&mut mode, &mut sessions, &skip).unwrap();
    assert!(next.watch_observation.is_none());
    assert_eq!(next.response.directive.unwrap().media_id, final_movie);
}

#[test]
fn edits_are_atomic_and_never_replace_current_occurrence() {
    let a = definition(&[
        MediaID::Movie(MovieID(Uuid::now_v7())),
        MediaID::Episode(EpisodeID(Uuid::now_v7())),
        MediaID::Movie(MovieID(Uuid::now_v7())),
    ]);
    let mut sessions = vec![new_channel_session(&a)];
    let mut mode = ChannelMode::default();
    let device = Uuid::now_v7();
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Start { channel_id: a.id },
    );
    let ticket = apply_channel_command(&mut mode, &mut sessions, &r)
        .unwrap()
        .response
        .directive
        .unwrap();
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Checkpoint {
            observation: observation(ticket.clone(), 1, 123_000),
        },
    );
    apply_channel_command(&mut mode, &mut sessions, &r).unwrap();
    let current = sessions[0].lineup.entries[0].occurrence_id;
    let future = sessions[0].lineup.entries[2].occurrence_id;
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::ApplyUpcoming {
            channel_id: a.id,
            occurrence_ids: vec![current],
        },
    );
    let before = (mode.clone(), sessions.clone());
    assert!(apply_channel_command(&mut mode, &mut sessions, &r).is_err());
    assert_eq!((mode.clone(), sessions.clone()), before);
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::ApplyUpcoming {
            channel_id: a.id,
            occurrence_ids: vec![future],
        },
    );
    let edit = apply_channel_command(&mut mode, &mut sessions, &r).unwrap();
    assert!(edit.watch_observation.is_none());
    assert!(edit.response.directive.is_none());
    assert_eq!(sessions[0].position_ms, 123_000);
    assert_eq!(sessions[0].ticket.as_ref(), Some(&ticket));
    assert_eq!(
        sessions[0]
            .lineup
            .entries
            .iter()
            .map(|e| e.occurrence_id)
            .collect::<Vec<_>>(),
        vec![current, future]
    );
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Exit { observation: None },
    );
    apply_channel_command(&mut mode, &mut sessions, &r).unwrap();
    assert!(sessions[0].ticket.is_none());
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::ApplyUpcoming {
            channel_id: a.id,
            occurrence_ids: vec![],
        },
    );
    apply_channel_command(&mut mode, &mut sessions, &r).unwrap();
    assert_eq!(sessions[0].lineup.entries.len(), 1);
    assert_eq!(sessions[0].lineup.entries[0].occurrence_id, current);
    assert_eq!(sessions[0].position_ms, 123_000);
}

#[test]
fn backwards_confirmed_seek_crash_recovery_and_device_release() {
    let a = definition(&[MediaID::Movie(MovieID(Uuid::now_v7()))]);
    let mut sessions = vec![new_channel_session(&a)];
    let mut mode = ChannelMode::default();
    let device = Uuid::now_v7();
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Start { channel_id: a.id },
    );
    let ticket = apply_channel_command(&mut mode, &mut sessions, &r)
        .unwrap()
        .response
        .directive
        .unwrap();
    for (sequence, position) in [(1, 123_000), (2, 30_000)] {
        let r = request(
            &mode,
            &sessions[0],
            device,
            ChannelCommand::Checkpoint {
                observation: observation(ticket.clone(), sequence, position),
            },
        );
        apply_channel_command(&mut mode, &mut sessions, &r).unwrap();
    }
    let stale = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Checkpoint {
            observation: observation(ticket, 1, 123_000),
        },
    );
    assert!(apply_channel_command(&mut mode, &mut sessions, &stale).is_err());
    assert_eq!(sessions[0].position_ms, 30_000);
    // Serialize/restore durable state; reading creates no transition or directive.
    mode =
        serde_json::from_str(&serde_json::to_string(&mode).unwrap()).unwrap();
    sessions = serde_json::from_str(&serde_json::to_string(&sessions).unwrap())
        .unwrap();
    let other = request(
        &mode,
        &sessions[0],
        Uuid::now_v7(),
        ChannelCommand::Resume { channel_id: a.id },
    );
    assert!(apply_channel_command(&mut mode, &mut sessions, &other).is_err());
    let resume = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Resume { channel_id: a.id },
    );
    let result =
        apply_channel_command(&mut mode, &mut sessions, &resume).unwrap();
    assert_eq!(
        result.response.directive.unwrap().resume_position_ms,
        30_000
    );
    assert!(result.watch_observation.is_none());
    let exit = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Exit { observation: None },
    );
    apply_channel_command(&mut mode, &mut sessions, &exit).unwrap();
    assert!(mode.device_id.is_none());
    assert_eq!(sessions[0].status, ChannelSessionStatus::Paused);
}

#[test]
fn empty_channel_and_failed_switch_leave_prior_cursor_untouched() {
    let a = definition(&[MediaID::Movie(MovieID(Uuid::now_v7()))]);
    let b = definition(&[]);
    let mut sessions = vec![new_channel_session(&a), new_channel_session(&b)];
    let mut mode = ChannelMode::default();
    let device = Uuid::now_v7();
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Start { channel_id: a.id },
    );
    let ticket = apply_channel_command(&mut mode, &mut sessions, &r)
        .unwrap()
        .response
        .directive
        .unwrap();
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Switch {
            channel_id: b.id,
            observation: Some(observation(ticket, 1, 123_000)),
        },
    );
    let before = (mode.clone(), sessions.clone());
    assert!(apply_channel_command(&mut mode, &mut sessions, &r).is_err());
    assert_eq!((mode, sessions), before);
}

#[test]
fn acknowledged_sample_can_pause_without_a_second_watch_write_and_locked_tail_survives()
 {
    let mut a = definition(&[
        MediaID::Movie(MovieID(Uuid::now_v7())),
        MediaID::Movie(MovieID(Uuid::now_v7())),
    ]);
    a.preview.entries[1].locked = true;
    let mut sessions = vec![new_channel_session(&a)];
    let mut mode = ChannelMode::default();
    let device = Uuid::now_v7();
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Start { channel_id: a.id },
    );
    let ticket = apply_channel_command(&mut mode, &mut sessions, &r)
        .unwrap()
        .response
        .directive
        .unwrap();
    let sample = observation(ticket, 1, 123_000);
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Checkpoint {
            observation: sample.clone(),
        },
    );
    assert!(
        apply_channel_command(&mut mode, &mut sessions, &r)
            .unwrap()
            .watch_observation
            .is_some()
    );
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Pause {
            observation: sample,
        },
    );
    let paused = apply_channel_command(&mut mode, &mut sessions, &r).unwrap();
    assert!(paused.watch_observation.is_none());
    assert_eq!(sessions[0].status, ChannelSessionStatus::Paused);
    let before = (mode.clone(), sessions.clone());
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::ApplyUpcoming {
            channel_id: a.id,
            occurrence_ids: vec![],
        },
    );
    assert!(apply_channel_command(&mut mode, &mut sessions, &r).is_err());
    assert_eq!((mode, sessions), before);
}

#[test]
fn failed_load_can_be_skipped_without_claiming_watch_progress() {
    let a = definition(&[
        MediaID::Movie(MovieID(Uuid::now_v7())),
        MediaID::Movie(MovieID(Uuid::now_v7())),
    ]);
    let mut sessions = vec![new_channel_session(&a)];
    let mut mode = ChannelMode::default();
    let device = Uuid::now_v7();
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Start { channel_id: a.id },
    );
    let ticket = apply_channel_command(&mut mode, &mut sessions, &r)
        .unwrap()
        .response
        .directive
        .unwrap();
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::LoadFailed {
            ticket: ticket.clone(),
        },
    );
    assert!(
        apply_channel_command(&mut mode, &mut sessions, &r)
            .unwrap()
            .watch_observation
            .is_none()
    );
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Advance {
            ticket,
            reason: ChannelAdvanceReason::UserSkip,
            observation: None,
        },
    );
    let skipped = apply_channel_command(&mut mode, &mut sessions, &r).unwrap();
    assert!(skipped.watch_observation.is_none());
    assert_eq!(
        skipped.response.directive.unwrap().media_id,
        a.preview.entries[1].media_id
    );
}

#[test]
fn lineup_comparison_ignores_new_occurrence_ids_but_preserves_order_and_locks()
{
    let a = definition(&[
        MediaID::Movie(MovieID(Uuid::now_v7())),
        MediaID::Episode(EpisodeID(Uuid::now_v7())),
    ]);
    let mut repeated = a.preview.entries.clone();
    for entry in &mut repeated {
        entry.occurrence_id = Uuid::now_v7();
    }
    assert_eq!(
        channel_lineup_hash(&a.preview.entries).unwrap(),
        channel_lineup_hash(&repeated).unwrap()
    );
    repeated.swap(0, 1);
    assert_ne!(
        channel_lineup_hash(&a.preview.entries).unwrap(),
        channel_lineup_hash(&repeated).unwrap()
    );
    repeated.swap(0, 1);
    repeated[0].locked = true;
    assert_ne!(
        channel_lineup_hash(&a.preview.entries).unwrap(),
        channel_lineup_hash(&repeated).unwrap()
    );
}

#[test]
fn exhaustion_stops_and_only_explicit_start_creates_a_fresh_cycle() {
    let a = definition(&[MediaID::Movie(MovieID(Uuid::now_v7()))]);
    let mut sessions = vec![new_channel_session(&a)];
    let mut mode = ChannelMode::default();
    let device = Uuid::now_v7();
    let first_occurrence = sessions[0].lineup.entries[0].occurrence_id;
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Start { channel_id: a.id },
    );
    let ticket = apply_channel_command(&mut mode, &mut sessions, &r)
        .unwrap()
        .response
        .directive
        .unwrap();
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Advance {
            ticket: ticket.clone(),
            reason: ChannelAdvanceReason::Eof,
            observation: Some(observation(ticket, 1, 600_000)),
        },
    );
    let end = apply_channel_command(&mut mode, &mut sessions, &r).unwrap();
    assert!(end.response.directive.is_none());
    assert_eq!(sessions[0].status, ChannelSessionStatus::Exhausted);
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Resume { channel_id: a.id },
    );
    assert!(apply_channel_command(&mut mode, &mut sessions, &r).is_err());
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Start { channel_id: a.id },
    );
    let start = apply_channel_command(&mut mode, &mut sessions, &r).unwrap();
    let ticket = start.response.directive.unwrap();
    assert_ne!(ticket.occurrence_id, first_occurrence);
    assert_eq!(ticket.resume_position_ms, 0);
    assert!(start.watch_observation.is_none());
}

#[test]
fn paused_user_skip_advances_without_observation_but_decoder_events_stay_fenced()
 {
    let a = definition(&[
        MediaID::Movie(MovieID(Uuid::now_v7())),
        MediaID::Episode(EpisodeID(Uuid::now_v7())),
    ]);
    let mut sessions = vec![new_channel_session(&a)];
    let mut mode = ChannelMode::default();
    let device = Uuid::now_v7();
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Start { channel_id: a.id },
    );
    let ticket = apply_channel_command(&mut mode, &mut sessions, &r)
        .unwrap()
        .response
        .directive
        .unwrap();
    let r = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Pause {
            observation: observation(ticket.clone(), 1, 42_000),
        },
    );
    let paused = apply_channel_command(&mut mode, &mut sessions, &r).unwrap();
    assert_eq!(paused.watch_observation.unwrap().position_ms, 42_000);
    let before = (mode.clone(), sessions.clone());
    for command in [
        ChannelCommand::Advance {
            ticket: ticket.clone(),
            reason: ChannelAdvanceReason::Eof,
            observation: Some(observation(ticket.clone(), 2, 600_000)),
        },
        ChannelCommand::LoadFailed {
            ticket: ticket.clone(),
        },
        ChannelCommand::Advance {
            ticket: ticket.clone(),
            reason: ChannelAdvanceReason::UserSkip,
            observation: Some(observation(ticket.clone(), 2, 45_000)),
        },
    ] {
        let r = request(&mode, &sessions[0], device, command);
        assert!(apply_channel_command(&mut mode, &mut sessions, &r).is_err());
        assert_eq!((mode.clone(), sessions.clone()), before);
    }
    let command = ChannelCommand::Advance {
        ticket: ticket.clone(),
        reason: ChannelAdvanceReason::UserSkip,
        observation: None,
    };
    let mut stale = request(&mode, &sessions[0], device, command.clone());
    stale.expected_session_revision = Some(sessions[0].revision - 1);
    assert!(apply_channel_command(&mut mode, &mut sessions, &stale).is_err());
    let mut stale_ticket = ticket.clone();
    stale_ticket.directive_id = Uuid::now_v7();
    let stale = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Advance {
            ticket: stale_ticket,
            reason: ChannelAdvanceReason::UserSkip,
            observation: None,
        },
    );
    assert!(apply_channel_command(&mut mode, &mut sessions, &stale).is_err());
    assert_eq!((mode.clone(), sessions.clone()), before);
    let r = request(&mode, &sessions[0], device, command);
    let advanced = apply_channel_command(&mut mode, &mut sessions, &r).unwrap();
    assert!(advanced.watch_observation.is_none());
    let next = advanced.response.directive.unwrap();
    assert_eq!(next.media_id, a.preview.entries[1].media_id);
    assert_ne!(next.occurrence_id, ticket.occurrence_id);
    assert_eq!(next.resume_position_ms, 0);
    assert_eq!(sessions[0].cursor, 1);
    assert_eq!(sessions[0].status, ChannelSessionStatus::Playing);
}

#[test]
fn collection_source_capability_absence_and_unknown_versions_disable_authoring()
{
    let legacy = serde_json::to_value(ChannelCapabilities::default()).unwrap();
    assert!(legacy.get("collection_source").is_none());
    let mut future = legacy.clone();
    future["collection_source"] = serde_json::json!({"version":2,"max_logical_members":{"future":"shape"}});
    let decoded: ChannelCapabilities = serde_json::from_value(future).unwrap();
    assert!(!decoded.collection_source.unwrap().supports_v1());
    assert!(CollectionSourceCapability::default().supports_v1());
    let old: ChannelCapabilities = serde_json::from_value(legacy).unwrap();
    assert!(old.collection_source.is_none());
    assert!(old.item_navigation_version.is_none());
    assert!(old.retained_resume_version.is_none());
}

#[test]
fn explicit_takeover_preserves_cursor_and_fences_previous_owner() {
    let definition = definition(&[MediaID::Movie(MovieID::new_uuid())]);
    let mut sessions = vec![new_channel_session(&definition)];
    let mut mode = ChannelMode::default();
    let first = Uuid::now_v7();
    let next = Uuid::now_v7();
    let start = request(
        &mode,
        &sessions[0],
        first,
        ChannelCommand::Start {
            channel_id: definition.id,
        },
    );
    let old = apply_channel_command(&mut mode, &mut sessions, &start)
        .unwrap()
        .response
        .directive
        .unwrap();
    let checkpoint = request(
        &mode,
        &sessions[0],
        first,
        ChannelCommand::Checkpoint {
            observation: observation(old.clone(), 1, 123_000),
        },
    );
    apply_channel_command(&mut mode, &mut sessions, &checkpoint).unwrap();
    let resume = request(
        &mode,
        &sessions[0],
        next,
        ChannelCommand::Resume {
            channel_id: definition.id,
        },
    );
    assert!(apply_channel_command(&mut mode, &mut sessions, &resume).is_err());
    let takeover = request(
        &mode,
        &sessions[0],
        next,
        ChannelCommand::TakeOver {
            channel_id: definition.id,
        },
    );
    let response = apply_channel_command(&mut mode, &mut sessions, &takeover)
        .unwrap()
        .response;
    let ticket = response.directive.unwrap();
    assert_eq!(ticket.resume_position_ms, 123_000);
    assert_eq!(ticket.occurrence_id, old.occurrence_id);
    assert_ne!(ticket.directive_id, old.directive_id);
    assert!(ticket.server_generation > old.server_generation);
    assert_eq!(mode.device_id, Some(next));
    let stale = request(
        &mode,
        &sessions[0],
        first,
        ChannelCommand::Checkpoint {
            observation: observation(old, 2, 124_000),
        },
    );
    assert!(apply_channel_command(&mut mode, &mut sessions, &stale).is_err());
    assert_eq!(sessions[0].position_ms, 123_000);
}

#[test]
fn explicit_item_navigation_follows_occurrences_replays_zero_and_fences_old_tickets()
 {
    let repeated = MediaID::Episode(EpisodeID(Uuid::now_v7()));
    let last = MediaID::Movie(MovieID(Uuid::now_v7()));
    let definition = definition(&[repeated, repeated, last]);
    let mut sessions = vec![new_channel_session(&definition)];
    let mut mode = ChannelMode::default();
    let device = Uuid::now_v7();
    let start = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::Start {
            channel_id: definition.id,
        },
    );
    let first = apply_channel_command(&mut mode, &mut sessions, &start)
        .unwrap()
        .response
        .directive
        .unwrap();
    let lineup = sessions[0].lineup.id;
    let next = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::NextItem {
            ticket: first.clone(),
            observation: Some(observation(first.clone(), 1, 590_000)),
        },
    );
    let advanced =
        apply_channel_command(&mut mode, &mut sessions, &next).unwrap();
    let second = advanced.response.directive.unwrap();
    assert_eq!(sessions[0].cursor, 1);
    assert_eq!(second.media_id, repeated);
    assert_ne!(first.occurrence_id, second.occurrence_id);
    assert_eq!(advanced.watch_observation.unwrap().position_ms, 590_000);
    let back = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::PreviousItem {
            ticket: second.clone(),
            observation: None,
        },
    );
    let replay = apply_channel_command(&mut mode, &mut sessions, &back)
        .unwrap()
        .response
        .directive
        .unwrap();
    assert_eq!(sessions[0].cursor, 0);
    assert_ne!(sessions[0].lineup.id, lineup);
    assert_eq!(replay.session_id, first.session_id);
    assert_eq!(replay.channel_id, first.channel_id);
    assert_eq!(replay.resume_position_ms, 0);
    assert_ne!(replay.occurrence_id, first.occurrence_id);
    let before = (mode.clone(), sessions.clone());
    assert!(apply_channel_command(&mut mode, &mut sessions, &next).is_err());
    assert_eq!((mode.clone(), sessions.clone()), before);
    let unavailable = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::PreviousItem {
            ticket: replay.clone(),
            observation: None,
        },
    );
    assert!(
        apply_channel_command(&mut mode, &mut sessions, &unavailable).is_err()
    );
    assert_eq!((mode.clone(), sessions.clone()), before);
    let forward = request(
        &mode,
        &sessions[0],
        device,
        ChannelCommand::NextItem {
            ticket: replay,
            observation: None,
        },
    );
    let replay_second =
        apply_channel_command(&mut mode, &mut sessions, &forward)
            .unwrap()
            .response
            .directive
            .unwrap();
    assert_eq!(sessions[0].cursor, 1);
    assert_eq!(replay_second.media_id, second.media_id);
    assert_ne!(replay_second.occurrence_id, second.occurrence_id);
    assert_eq!(replay_second.resume_position_ms, 0);
}
