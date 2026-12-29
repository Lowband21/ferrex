use super::*;
use ferrex_core::api::types::channels::*;
use ferrex_core::database::repositories::channels::PostgresChannelRepository;

pub(super) async fn fixture_source(
    pool: &PgPool,
) -> Result<(Fixture, PostgresChannelRepository, Uuid)> {
    let (mut f, channels, definition, _) = channel_start::finite(pool).await?;
    f.repo = f
        .repo
        .clone()
        .with_connected_queue()
        .with_connected_channel_replacements();
    for action in [ActionKind::QueueMove, ActionKind::QueueRemove] {
        if !f.snapshot.capabilities.actions.contains(&action) {
            f.snapshot.capabilities.actions.push(action);
        }
    }
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::FiniteChannel {
                channel_id: definition.id,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let packet = channel_start::packet(&f, &request).await?;
    let ChannelStartReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    let mut started = packet.snapshot;
    started.sequence += 1;
    started.context = Some(permit.prepared.as_ref().unwrap().context());
    started.state = RuntimeState::Playing;
    started.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 35_000,
        duration_ms: Some(200_000),
    });
    f.repo
        .observe_connected_command(
            f.receiver,
            &f.corpus,
            request.operation_id,
            ObservedCommand {
                execution_id: permit.execution_id,
                progress: None,
                effect: ObservedEffect::Started {
                    context: started.context.clone().unwrap(),
                    first_position: started.position.clone(),
                },
                snapshot: started.clone(),
            },
        )
        .await?;
    f.snapshot = started;
    Ok((f, channels, definition.id))
}
pub(super) async fn source_packet(
    f: &Fixture,
    request: &SubmitCommand,
) -> Result<AuthorizeChannelSourceReplacement> {
    let source = authorize(f, request).await?;
    assert!(source.prepared.is_none());
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let mut paused = f.snapshot.clone();
    paused.sequence += 1;
    paused.state = RuntimeState::Paused;
    paused.position.as_mut().unwrap().event_sequence += 1;
    let checkpoint = channel_checkpoint(f, &paused).await?;
    let mut runtime = paused.clone();
    runtime.sequence += 1;
    runtime.fence.local_generation += 1;
    runtime.context = None;
    runtime.position = None;
    runtime.state = RuntimeState::Idle;
    Ok(AuthorizeChannelSourceReplacement {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        source_execution_id: source.execution_id,
        expected_queue_revision: queue.revision,
        source_snapshot: paused,
        checkpoint,
        runtime,
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 1,
            drained_through: 1,
        },
    })
}

pub(super) async fn channel_checkpoint(
    f: &Fixture,
    paused: &ReceiverSnapshot,
) -> Result<IdentifiedObservation> {
    let sample = paused.position.as_ref().unwrap();
    let device = f
        .repo
        .connected_receiver_enrollment(f.receiver, f.incarnation)
        .await?
        .receiver
        .client_device_id;
    let checkpoint = match paused.context.as_ref().unwrap() {
        PlaybackContext::FiniteChannel {
            ticket,
            mode_revision,
            session_revision,
        } => IdentifiedObservation::FiniteChannel {
            request: ChannelCommandRequest {
                command_id: Uuid::now_v7(),
                device_id: device,
                expected_mode_revision: *mode_revision,
                expected_session_revision: Some(*session_revision),
                expected_definition_revision: None,
                command: ChannelCommand::Checkpoint {
                    observation: ChannelPlaybackObservation {
                        ticket: ticket.clone(),
                        local_engine_generation: 11,
                        event_sequence: 80,
                        position_ms: sample.position_ms,
                        duration_ms: sample.duration_ms,
                    },
                },
            },
        },
        PlaybackContext::PersonalChannel {
            ticket,
            mode_revision,
            session_revision,
        } => IdentifiedObservation::PersonalChannel {
            request: PersonalChannelCommandRequest {
                command_id: Uuid::now_v7(),
                device_id: device,
                expected_mode_revision: *mode_revision,
                expected_session_revision: Some(*session_revision),
                expected_definition_revision: None,
                command: PersonalChannelCommand::Checkpoint {
                    observation: PersonalChannelPlaybackObservation {
                        ticket: ticket.clone(),
                        local_engine_generation: 11,
                        event_sequence: 80,
                        position_ms: sample.position_ms,
                        duration_ms: sample.duration_ms,
                    },
                },
            },
        },
        _ => unreachable!(),
    };
    Ok(checkpoint)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_source_normal_first_checkpoint_suspends_once_before_ordinary_and_rolls_back_with_target(
    pool: PgPool,
) -> Result<()> {
    let (f, channels, channel) = fixture_source(&pool).await?;
    let target = boundary::movie(&pool, &f, 561).await?;
    let future = boundary::movie(&pool, &f, 562).await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::OrdinaryMedia {
                media_id: target,
                intent: OrdinaryViewingStartIntent::Resume,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let mut packet = source_packet(&f, &request).await?;
    f.repo
        .submit_connected_command(
            f.controller,
            &f.corpus,
            command(
                &f,
                Action::PlaySelected {
                    target: StartTarget::OrdinaryMedia {
                        media_id: future,
                        intent: OrdinaryViewingStartIntent::Resume,
                    },
                    placement: Placement::Next,
                },
            ),
        )
        .await?;
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;

    let IdentifiedObservation::FiniteChannel {
        request: checkpoint,
    } = &packet.checkpoint
    else {
        unreachable!()
    };
    let normal = channels.command(f.owner, checkpoint.clone()).await?;
    let before = channel_start::domain_state(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .authorize_connected_channel_source_replacement(
                f.receiver,
                &f.corpus,
                request.operation_id,
                packet.clone()
            )
            .await,
        Err(CompanionError::Conflict("queue_changed"))
    ));
    assert_eq!(channel_start::domain_state(&pool, f.owner).await?, before);
    packet.expected_queue_revision = queue.revision;
    packet.request_id = Uuid::now_v7();
    packet.issued_at = Utc::now();
    sqlx::raw_sql("CREATE FUNCTION channel_source_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='authorized' AND NEW.document->'prepared_start' IS NOT NULL THEN RAISE EXCEPTION 'fixture channel source final save'; END IF; RETURN NEW; END $$; CREATE TRIGGER channel_source_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION channel_source_test_abort();").execute(&pool).await?;
    assert!(
        f.repo
            .authorize_connected_channel_source_replacement(
                f.receiver,
                &f.corpus,
                request.operation_id,
                packet.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(channel_start::domain_state(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        queue
    );
    sqlx::raw_sql("DROP TRIGGER channel_source_test_abort ON companion_connected_operations; DROP FUNCTION channel_source_test_abort();").execute(&pool).await?;
    let ChannelStartReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_channel_source_replacement(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    assert_eq!(
        permit.prepared.as_ref().unwrap().context().media_id(),
        target
    );
    let session = channels.session(f.owner, channel).await?;
    assert_eq!(session.cursor, 0);
    assert_eq!(session.position_ms, 35_000);
    assert!(session.ticket.is_none());
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        queue
    );
    let exact: serde_json::Value = sqlx::query_scalar("SELECT request#>'{request,request,heartbeat,request}' FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='suspend'").bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(exact, serde_json::to_value(checkpoint)?);
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM watch_events WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(
        events as usize,
        before["watch"]["events"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0)
    );
    // The original checkpoint committed, but ordinary playback now owns
    // the screen. Retrying the same command must require reconciliation.
    let replay = channels.command(f.owner, checkpoint.clone()).await;
    assert!(
        matches!(&replay, Err(ferrex_core::error::MediaError::Conflict(code))
            if code == "channel_receipt_reconcile_required"),
        "{replay:?}"
    );
    let acknowledgement: serde_json::Value = sqlx::query_scalar("SELECT response FROM channel_receipts WHERE owner_id=$1 AND command_id=$2")
        .bind(f.owner).bind(checkpoint.command_id).fetch_one(&pool).await?;
    assert_eq!(acknowledgement, serde_json::to_value(normal)?);
    let committed = channel_start::domain_state(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .authorize_connected_channel_source_replacement(
                f.receiver,
                &f.corpus,
                request.operation_id,
                packet.clone()
            )
            .await?,
        ChannelStartReply::Facts { .. }
    ));
    assert_eq!(
        channel_start::domain_state(&pool, f.owner).await?,
        committed
    );
    let mut started = packet.runtime;
    started.sequence += 1;
    started.context = Some(permit.prepared.as_ref().unwrap().context());
    started.state = RuntimeState::Playing;
    f.repo
        .observe_connected_command(
            f.receiver,
            &f.corpus,
            request.operation_id,
            ObservedCommand {
                execution_id: permit.execution_id,
                progress: None,
                effect: ObservedEffect::Started {
                    context: started.context.clone().unwrap(),
                    first_position: None,
                },
                snapshot: started,
            },
        )
        .await?;
    let mut stale = checkpoint.clone();
    stale.command_id = Uuid::now_v7();
    if let ChannelCommand::Checkpoint { observation } = &mut stale.command {
        observation.event_sequence += 1;
    }
    assert!(channels.command(f.owner, stale).await.is_err());
    assert_eq!(
        channel_start::domain_state(&pool, f.owner).await?,
        committed
    );
    let crypto = recovery::crypto()?;
    let token = recovery::refresh_token(&pool, &crypto, f.receiver).await?;
    let renewed = recovery::rotate(&pool, crypto, &token).await?;
    let retirement = RetireReceiverCommand {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        original_auth_session_id: f.receiver.auth_session_id,
        execution_id: permit.execution_id,
        expected: permit.expected.fence.clone(),
        quiescence: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 2,
            drained_through: 2,
        },
    };
    let mut reused_witness = retirement.clone();
    reused_witness.quiescence.witness_id = packet.closed_executor.witness_id;
    let mut reused_executor = retirement;
    reused_executor.quiescence.executor_instance_id =
        packet.closed_executor.executor_instance_id;
    for invalid in [reused_witness, reused_executor] {
        assert!(matches!(
            f.repo
                .retire_connected_receiver_command(
                    renewed,
                    &f.corpus,
                    request.operation_id,
                    invalid
                )
                .await,
            Err(CompanionError::Conflict("observation_mismatch"))
        ));
        assert_eq!(
            channel_start::domain_state(&pool, f.owner).await?,
            committed
        );
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_source_same_channel_now_updates_only_known_suspend_fences_and_resumes_current_item(
    pool: PgPool,
) -> Result<()> {
    let (f, channels, channel) = fixture_source(&pool).await?;
    let Some(PlaybackContext::FiniteChannel { ticket: old, .. }) =
        &f.snapshot.context
    else {
        unreachable!()
    };
    let viewing: Uuid = sqlx::query_scalar("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND delivery_id=$2").bind(f.owner).bind(old.directive_id).fetch_one(&pool).await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::FiniteChannel {
                channel_id: channel,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let packet = source_packet(&f, &request).await?;
    let IdentifiedObservation::FiniteChannel {
        request: checkpoint,
    } = &packet.checkpoint
    else {
        unreachable!()
    };
    channels.command(f.owner, checkpoint.clone()).await?;
    let ChannelStartReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_channel_source_replacement(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    let PreparedPlayback::FiniteChannel {
        ticket,
        resume_position_ms,
        ..
    } = permit.prepared.as_ref().unwrap()
    else {
        unreachable!()
    };
    assert_eq!(ticket.media_id, old.media_id);
    assert_eq!(ticket.session_id, old.session_id);
    assert_eq!(ticket.occurrence_id, old.occurrence_id);
    assert_eq!(*resume_position_ms, 35_000);
    assert_ne!(ticket.directive_id, old.directive_id);
    assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND delivery_id=$2").bind(f.owner).bind(ticket.directive_id).fetch_one(&pool).await?, viewing);
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert!(queue.continuation.is_none());
    let (accepted, applied): (serde_json::Value,serde_json::Value) = sqlx::query_as("SELECT o.document#>'{channel_selection,request}',a.request#>'{request,request}' FROM companion_connected_operations o JOIN companion_connected_domain_attempts a ON a.owner_id=o.owner_id AND a.operation_id=o.id AND a.phase='start' WHERE o.owner_id=$1 AND o.id=$2").bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(accepted["command_id"], applied["command_id"]);
    assert_eq!(
        accepted["expected_definition_revision"],
        applied["expected_definition_revision"]
    );
    assert!(
        applied["expected_mode_revision"].as_u64().unwrap()
            > accepted["expected_mode_revision"].as_u64().unwrap()
    );
    assert!(
        applied["expected_session_revision"].as_u64().unwrap()
            > accepted["expected_session_revision"].as_u64().unwrap()
    );
    let committed = channel_start::domain_state(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .authorize_connected_channel_source_replacement(
                f.receiver,
                &f.corpus,
                request.operation_id,
                packet
            )
            .await?,
        ChannelStartReply::Facts { .. }
    ));
    assert_eq!(
        channel_start::domain_state(&pool, f.owner).await?,
        committed
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_source_unused_ordinary_target_allows_explicit_fresh_start_while_source_stays_parked(
    pool: PgPool,
) -> Result<()> {
    let (mut f, channels, channel) = fixture_source(&pool).await?;
    let target = boundary::movie(&pool, &f, 563).await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::OrdinaryMedia {
                media_id: target,
                intent: OrdinaryViewingStartIntent::Resume,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let packet = source_packet(&f, &request).await?;
    let ChannelStartReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_channel_source_replacement(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    let source_before = channels.session(f.owner, channel).await?;
    let positive = f
        .repo
        .fail_connected_command(
            f.receiver,
            request.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::BeforeEffect,
            },
        )
        .await?;
    assert_eq!(positive.execution, Execution::Unknown);
    let facts = f
        .repo
        .connected_channel_start_facts(f.controller, request.operation_id)
        .await?;
    assert!(matches!(
        facts,
        ChannelStartReply::Facts {
            target_failed_before_effect: Some(_),
            ..
        }
    ));
    f.snapshot = packet.runtime;
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let fresh = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::OrdinaryMedia {
                media_id: target,
                intent: OrdinaryViewingStartIntent::Resume,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, fresh.clone())
        .await?;
    let authorization = channel_start::packet(&f, &fresh).await?;
    let fresh_permit = f
        .repo
        .authorize_connected_command(
            f.receiver,
            &f.corpus,
            fresh.operation_id,
            authorization.clone(),
        )
        .await?;
    assert_eq!(
        fresh_permit.prepared.as_ref().unwrap().context().media_id(),
        target
    );
    assert_ne!(fresh_permit.execution_id, permit.execution_id);
    assert_eq!(channels.session(f.owner, channel).await?, source_before);
    assert!(source_before.ticket.is_none());
    assert_eq!(source_before.position_ms, 35_000);
    assert!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?
            .continuation
            .is_none()
    );
    let mut started = authorization.snapshot;
    started.sequence += 1;
    started.context = Some(fresh_permit.prepared.as_ref().unwrap().context());
    started.state = RuntimeState::Playing;
    f.repo
        .observe_connected_command(
            f.receiver,
            &f.corpus,
            fresh.operation_id,
            ObservedCommand {
                execution_id: fresh_permit.execution_id,
                progress: None,
                effect: ObservedEffect::Started {
                    context: started.context.clone().unwrap(),
                    first_position: None,
                },
                snapshot: started,
            },
        )
        .await?;
    assert_eq!(channels.session(f.owner, channel).await?, source_before);
    Ok(())
}
