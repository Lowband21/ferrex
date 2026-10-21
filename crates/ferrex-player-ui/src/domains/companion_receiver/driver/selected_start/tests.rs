use super::super::super::enrollment::tests::{Reply, serve};
use super::super::native_load::native_context;
use super::super::tests::receiver;
use super::*;
use ferrex_core::{
    api::types::channels::{
        CanonicalMediaKey, CanonicalProvider, ChannelPlaybackTicket,
        ChannelProgressPolicy, ChannelViewingBinding,
        PersonalChannelPlaybackTicket,
    },
    player_prelude::{MediaID, MovieID},
};
use ferrex_player_playback::companion_receiver::ReceiverPlaybackContext as NativeContext;
fn ticket() -> ChannelPlaybackTicket {
    ChannelPlaybackTicket {
        directive_id: Uuid::from_u128(11),
        channel_id: Uuid::from_u128(12),
        session_id: Uuid::from_u128(13),
        occurrence_id: Uuid::from_u128(14),
        server_generation: 9,
        lease_epoch: None,
        media_id: MediaID::Movie(MovieID(Uuid::from_u128(15))),
        resume_position_ms: 10,
    }
}
fn personal() -> PreparedPlayback {
    PreparedPlayback::PersonalChannel {
        mode_revision: 7,
        session_revision: 8,
        ticket: PersonalChannelPlaybackTicket {
            ticket: ticket(),
            viewing_binding: ChannelViewingBinding {
                version: 1,
                turn_id: Uuid::from_u128(16),
                source_id: Uuid::from_u128(17),
                viewing_id: Uuid::from_u128(18),
                canonical_media_key: CanonicalMediaKey::Movie {
                    provider: CanonicalProvider::Tmdb,
                    movie_id: 19,
                },
                progress_policy: ChannelProgressPolicy::Independent,
                cursor_id: Some(Uuid::from_u128(20)),
                cursor_cycle: Some(3),
            },
        },
        initial_viewing_revision: 0,
        resume_position_ms: 10,
    }
}
fn empty() -> ReceiverSnapshot {
    ReceiverSnapshot {
        native_observation_revision: None,
        version: 1,
        fence: ReceiverFence {
            incarnation: Uuid::from_u128(5),
            control_epoch: 1,
            local_generation: 1,
        },
        sequence: 1,
        context: None,
        state: RuntimeState::Idle,
        position: None,
        volume: None,
        audio_tracks: vec![],
        subtitle_tracks: vec![],
        selected_audio: None,
        selected_subtitle: None,
        capabilities: ReceiverCapabilities::default(),
    }
}
fn delivery() -> CommandDelivery {
    CommandDelivery {
        event_sequence: 1,
        payload_digest: "original-channel-digest".into(),
        receipt: CommandReceipt {
            version: 1,
            operation_id: Uuid::from_u128(6),
            sequence: 1,
            accepted_at: chrono::Utc::now(),
            expires_at: chrono::Utc::now() + chrono::Duration::seconds(30),
            expected: empty().expected(),
            action: Action::PlaySelected {
                target: StartTarget::PersonalChannel {
                    channel_id: ticket().channel_id,
                },
                placement: Placement::Now,
            },
            execution: Execution::Pending,
            execution_id: None,
            observed: None,
            reason: None,
        },
    }
}
#[test]
fn channel_selected_prepared_identity_preserves_personal_policy_and_refuses_cross_context_or_zero_revision()
 {
    let p = personal();
    let action = delivery().receipt.action;
    let (context, initial, resume) =
        admit_prepared_selection(&p, &action, Uuid::from_u128(9)).unwrap();
    assert_eq!((initial, resume), (0, 10));
    let NativeContext::PersonalChannel(native) = native_context(&context)
    else {
        panic!("personal identity lost")
    };
    let PlaybackContext::PersonalChannel { ticket, .. } = context else {
        panic!()
    };
    assert_eq!(native, ticket);
    assert_eq!(
        native.viewing_binding.progress_policy,
        ChannelProgressPolicy::Independent
    );
    let wrong = Action::PlaySelected {
        target: StartTarget::FiniteChannel {
            channel_id: ticket.ticket.channel_id,
        },
        placement: Placement::Now,
    };
    assert!(admit_prepared_selection(&p, &wrong, Uuid::from_u128(9)).is_err());
    let wrong = Action::PlaySelected {
        target: StartTarget::PersonalChannel {
            channel_id: Uuid::new_v4(),
        },
        placement: Placement::Now,
    };
    assert!(admit_prepared_selection(&p, &wrong, Uuid::from_u128(9)).is_err());
    let mut old = p.clone();
    if let PreparedPlayback::PersonalChannel { mode_revision, .. } = &mut old {
        *mode_revision = 0;
    }
    assert!(
        admit_prepared_selection(&old, &action, Uuid::from_u128(9)).is_err()
    );
    let mut malformed = p;
    if let PreparedPlayback::PersonalChannel { ticket, .. } = &mut malformed {
        ticket.viewing_binding.viewing_id = Uuid::nil();
    }
    assert!(
        admit_prepared_selection(&malformed, &action, Uuid::from_u128(9))
            .is_err()
    );
}
#[tokio::test]
async fn channel_selected_lost_authorization_recovers_only_original_get_facts_without_native_permission()
 {
    let original = delivery();
    let operation = original.receipt.operation_id;
    let mut receipt = original.receipt.clone();
    receipt.sequence = 2;
    receipt.execution = Execution::Authorized;
    receipt.execution_id = Some(Uuid::from_u128(21));
    let prepared = personal();
    let expected = empty().expected();
    let (url, server) = serve(2, move |request| {
        if request.method == "POST" {
            assert_eq!(
                request.path,
                format!(
                    "/api/v1/companion/connected/commands/{operation}/authorize-channel-start"
                )
            );
            let request: AuthorizeCommand =
                serde_json::from_slice(&request.body).unwrap();
            assert_eq!(request.payload_digest, "original-channel-digest");
            Reply {
                status: 200,
                truncate: true,
                data: serde_json::to_value(ChannelStartReply::Prepare {
                    receipt: receipt.clone(),
                    permit: ExecutionPermit {
                        execution_id: receipt.execution_id.unwrap(),
                        operation_id: operation,
                        expires_at: receipt.expires_at,
                        expected: expected.clone(),
                        action: receipt.action.clone(),
                        prepared: Some(prepared.clone()),
                    },
                })
                .unwrap(),
            }
        } else {
            assert_eq!(request.method, "GET");
            assert_eq!(
                request.path,
                format!(
                    "/api/v1/companion/connected/commands/{operation}/selected"
                )
            );
            assert!(request.body.is_empty());
            Reply {
                status: 200,
                truncate: false,
                data: serde_json::to_value(ChannelStartReply::Facts {
                    receipt: receipt.clone(),
                    outcome: Some(ChannelStartOutcome::Prepared),
                    target_failed_before_effect: None,
                })
                .unwrap(),
            }
        }
    });
    let receiver = receiver(url).await;
    let root = tempfile::tempdir().unwrap();
    let mut driver = Driver::open(&receiver, root.path().join("receiver"))
        .await
        .unwrap();
    driver
        .receive(CommandEventPage {
            next_sequence: 1,
            events: vec![original],
        })
        .await
        .unwrap();
    let request = AuthorizeCommand {
        payload_digest: "original-channel-digest".into(),
        snapshot: empty(),
    };
    let post = driver
        .session
        .connected_authorize_channel_start(operation, &request)
        .unwrap();
    let bytes = post.body().unwrap().to_vec();
    driver
        .write(Transition::Authorization {
            operation,
            request: StoredRequest {
                request,
                bytes: bytes.clone(),
            },
        })
        .await
        .unwrap();
    assert!(post.send().await.is_err());
    driver.mark_unknown(operation).await.unwrap();
    let facts = driver.reconcile(operation).await.unwrap();
    assert_eq!(facts.execution, Execution::Authorized);
    let record = &driver.snapshot().records[&operation];
    assert_eq!(record.authorization.as_ref().unwrap().bytes, bytes);
    assert!(
        record.permit.is_none()
            && !record.dispatch_started
            && record.observation.is_none()
    );
    assert!(matches!(
        record.channel_facts,
        Some(ChannelStartReply::Facts {
            outcome: Some(ChannelStartOutcome::Prepared),
            ..
        })
    ));
    assert!(driver.snapshot().executor.is_none());
    server.join().unwrap();
    driver.close().await.unwrap();
}
