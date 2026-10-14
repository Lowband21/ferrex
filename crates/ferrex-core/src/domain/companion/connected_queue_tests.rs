use super::*;
use crate::api::types::channels::{
    ChannelAdvanceReason, ChannelCommand, ChannelCommandRequest,
};
use crate::domain::{
    companion::connected::queue::*,
    watch::{
        OrdinaryViewingObservationRequest, OrdinaryViewingStartIntent,
        OrdinaryViewingTerminal,
    },
};
use ferrex_model::channels::ChannelPlaybackObservation;

fn entry() -> QueueEntry {
    QueueEntry {
        entry_id: Uuid::new_v4(),
        operation_id: Uuid::new_v4(),
        target: StartTarget::OrdinaryMedia {
            media_id: MediaID::Movie(MovieID::new_uuid()),
            intent: OrdinaryViewingStartIntent::Resume,
        },
    }
}
fn ordinary_boundary(queue: &ConnectedQueue) -> EofBoundary {
    let snapshot = snapshot();
    let PlaybackContext::Ordinary { binding } =
        snapshot.context.clone().unwrap()
    else {
        unreachable!()
    };
    EofBoundary {
        operation_id: Uuid::new_v4(),
        expected_queue_revision: queue.snapshot().revision,
        expected: snapshot.expected(),
        eof: IdentifiedObservation::Ordinary {
            request: OrdinaryViewingObservationRequest {
                command_id: Uuid::new_v4(),
                binding,
                local_engine_generation: snapshot.fence.local_generation,
                event_sequence: 11,
                position_ms: 100_000,
                duration_ms: Some(100_000),
                terminal: OrdinaryViewingTerminal::Eof,
                expected_viewing_revision: 4,
            },
        },
    }
}
fn finite_boundary(queue: &ConnectedQueue) -> EofBoundary {
    let mut request = ordinary_boundary(queue);
    let ticket = ChannelPlaybackTicket {
        directive_id: Uuid::new_v4(),
        channel_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        occurrence_id: Uuid::new_v4(),
        server_generation: 2,
        lease_epoch: None,
        media_id: MediaID::Movie(MovieID::new_uuid()),
        resume_position_ms: 0,
    };
    request.expected.context = Some(PlaybackContext::FiniteChannel {
        mode_revision: 3,
        session_revision: 7,
        ticket: ticket.clone(),
    });
    request.eof = IdentifiedObservation::FiniteChannel {
        request: ChannelCommandRequest {
            command_id: Uuid::new_v4(),
            expected_mode_revision: 3,
            expected_session_revision: Some(7),
            expected_definition_revision: Some(2),
            device_id: Uuid::new_v4(),
            command: ChannelCommand::Advance {
                ticket: ticket.clone(),
                reason: ChannelAdvanceReason::Eof,
                observation: Some(ChannelPlaybackObservation {
                    ticket,
                    local_engine_generation: request
                        .expected
                        .fence
                        .local_generation,
                    event_sequence: 12,
                    position_ms: 100_000,
                    duration_ms: Some(100_000),
                }),
            },
        },
    };
    request
}
fn retained() -> RetainedContinuation {
    RetainedContinuation {
        token_id: Uuid::new_v4(),
        context: ContextKind::FiniteChannel,
    }
}

#[test]
fn connected_queue_eof_choice_and_two_oneoffs_retain_exact_channel_continuation()
 {
    let mut queue = ConnectedQueue::default();
    let first = entry();
    let second = entry();
    queue.append(1, first.clone()).unwrap();
    queue.append(2, second.clone()).unwrap();
    let boundary = finite_boundary(&queue);
    let choice = queue.select_eof(boundary.clone()).unwrap();
    assert_eq!(
        choice,
        BoundaryChoice::StartEntry {
            entry: first.clone()
        }
    );
    let selected = queue.clone();
    assert_eq!(queue.select_eof(boundary.clone()).unwrap(), choice);
    assert_eq!(queue, selected);
    let mut changed = boundary.clone();
    changed.expected.snapshot_sequence += 1;
    assert_eq!(
        queue.select_eof(changed),
        Err(ConnectedError::CommandIdReused)
    );
    assert!(
        queue
            .remove(queue.snapshot().revision, first.entry_id)
            .is_err()
    );
    assert!(
        queue
            .started_entry(boundary.operation_id, first.entry_id)
            .is_err()
    );
    assert_eq!(queue, selected);
    let continuation = retained();
    queue
        .finished(boundary.operation_id, Some(continuation.clone()))
        .unwrap();
    assert_eq!(
        queue.snapshot().entries,
        vec![first.clone(), second.clone()]
    );
    let before_start = queue.clone();
    assert!(
        queue
            .started_entry(boundary.operation_id, second.entry_id)
            .is_err()
    );
    assert_eq!(queue, before_start);
    queue
        .started_entry(boundary.operation_id, first.entry_id)
        .unwrap();
    assert_eq!(queue.snapshot().entries, vec![second.clone()]);
    assert_eq!(queue.retained_token_id(), Some(continuation.token_id));
    let oneoff_eof = ordinary_boundary(&queue);
    queue.select_eof(oneoff_eof.clone()).unwrap();
    queue.finished(oneoff_eof.operation_id, None).unwrap();
    queue
        .started_entry(oneoff_eof.operation_id, second.entry_id)
        .unwrap();
    let last_eof = ordinary_boundary(&queue);
    assert_eq!(
        queue.select_eof(last_eof.clone()).unwrap(),
        BoundaryChoice::ResumeRetained {
            continuation: continuation.clone()
        }
    );
    queue.finished(last_eof.operation_id, None).unwrap();
    let before_resume = queue.clone();
    assert!(
        queue
            .resumed(last_eof.operation_id, Some(continuation.clone()))
            .is_err()
    );
    assert_eq!(queue, before_resume);
    queue.resumed(last_eof.operation_id, None).unwrap();
    assert!(queue.snapshot().entries.is_empty());
    assert_eq!(queue.retained_token_id(), None);
    assert!(!queue.snapshot().boundary_pending);
    assert!(queue.resumed(last_eof.operation_id, None).is_err());
}

#[test]
fn connected_queue_transfer_preserves_order_and_replaces_token_once_without_public_locator()
 {
    let mut source = ConnectedQueue::default();
    let first = entry();
    let second = entry();
    let third = entry();
    for next in [first.clone(), second.clone(), third.clone()] {
        source.append(source.snapshot().revision, next).unwrap();
    }
    let boundary = finite_boundary(&source);
    source.select_eof(boundary.clone()).unwrap();
    let old_token = retained();
    source
        .finished(boundary.operation_id, Some(old_token.clone()))
        .unwrap();
    source
        .started_entry(boundary.operation_id, first.entry_id)
        .unwrap();
    source
        .move_before(
            source.snapshot().revision,
            third.entry_id,
            Some(second.entry_id),
        )
        .unwrap();
    let mut destination = ConnectedQueue::default();
    let original_source = source.clone();
    let original_destination = destination.clone();
    assert!(
        source
            .transfer_to(source.snapshot().revision, &mut destination, 1, None)
            .is_err()
    );
    assert_eq!(source, original_source);
    assert_eq!(destination, original_destination);
    let successor = retained();
    let source_revision = source.snapshot().revision;
    source
        .transfer_to(
            source_revision,
            &mut destination,
            1,
            Some(successor.clone()),
        )
        .unwrap();
    assert_eq!(destination.snapshot().entries, vec![third, second]);
    assert_eq!(destination.retained_token_id(), Some(successor.token_id));
    assert_eq!(source.retained_token_id(), None);
    assert!(source.snapshot().entries.is_empty());
    let public = serde_json::to_string(&destination.snapshot()).unwrap();
    assert!(!public.contains(&successor.token_id.to_string()));
    let after_source = source.clone();
    let after_destination = destination.clone();
    assert!(
        source
            .transfer_to(source_revision, &mut destination, 1, Some(successor))
            .is_err()
    );
    assert_eq!(source, after_source);
    assert_eq!(destination, after_destination);
}

#[test]
fn connected_queue_normal_advance_cannot_be_reinterpreted_and_refusals_do_not_mutate()
 {
    let mut queue = ConnectedQueue::default();
    let boundary = ordinary_boundary(&queue);
    assert_eq!(
        queue.select_eof(boundary.clone()).unwrap(),
        BoundaryChoice::AdvanceNormally
    );
    assert!(queue.append(queue.snapshot().revision, entry()).is_err());
    queue.advanced_normally(boundary.operation_id).unwrap();
    assert!(queue.select_eof(boundary).is_err());
    let first = entry();
    queue
        .append(queue.snapshot().revision, first.clone())
        .unwrap();
    let before = queue.clone();
    assert!(
        queue
            .move_before(
                queue.snapshot().revision,
                first.entry_id,
                Some(Uuid::new_v4())
            )
            .is_err()
    );
    assert_eq!(queue, before);
    let mut channel = entry();
    channel.target = StartTarget::FiniteChannel {
        channel_id: Uuid::new_v4(),
    };
    assert_eq!(
        queue.append(queue.snapshot().revision, channel),
        Err(ConnectedError::UnsupportedAction)
    );
    assert_eq!(queue, before);
    queue
        .remove(queue.snapshot().revision, first.entry_id)
        .unwrap();
    assert!(queue.snapshot().entries.is_empty());
}
