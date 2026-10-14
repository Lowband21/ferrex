use super::*;
async fn follow_eof(pool: &PgPool, f: &mut Fixture) -> Result<MediaID> {
    let eof = boundary::eof(pool, f).await?;
    Box::pin(f.repo.submit_connected_queue_boundary(
        f.receiver,
        &f.corpus,
        f.incarnation,
        eof.clone(),
    ))
    .await?;
    let (runtime, reply) = Box::pin(boundary::prepare(f, &eof)).await?;
    let QueueBoundaryReply::Prepare { permit, .. } = reply else {
        panic!("actual queued/retained follow-up")
    };
    let media = permit.prepared.context().media_id();
    boundary::started(f, permit, runtime.runtime).await?;
    Ok(media)
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queued_oneoff_positive_failure_fresh_recovery_preserves_future_and_channel_return_atomically(
    pool: PgPool,
) -> Result<()> {
    let (mut f, next, _, channel) =
        Box::pin(boundary::finite_oneoff_fixture(&pool)).await?;
    f.repo = f.repo.clone().with_connected_idle_starts();
    let retry_target = boundary::movie(&pool, &f, 566).await?;
    let future = boundary::movie(&pool, &f, 567).await?;
    for media_id in [retry_target, future] {
        Box::pin(f.repo.submit_connected_command(
            f.controller,
            &f.corpus,
            command(
                &f,
                Action::PlaySelected {
                    target: StartTarget::OrdinaryMedia {
                        media_id,
                        intent: OrdinaryViewingStartIntent::Resume,
                    },
                    placement: Placement::Next,
                },
            ),
        ))
        .await?;
    }
    let eof = boundary::eof(&pool, &f).await?;
    Box::pin(f.repo.submit_connected_queue_boundary(
        f.receiver,
        &f.corpus,
        f.incarnation,
        eof.clone(),
    ))
    .await?;
    let (preparation, reply) = Box::pin(boundary::prepare(&f, &eof)).await?;
    let QueueBoundaryReply::Prepare { permit: first, .. } = reply else {
        unreachable!()
    };
    assert_eq!(first.prepared.context().media_id(), retry_target);
    let unknown = Box::pin(f.repo.fail_connected_queue_boundary(
        f.receiver,
        &f.corpus,
        eof.operation_id,
        ReportFailure {
            execution_id: first.execution_id,
            kind: FailureKind::Unknown,
        },
    ))
    .await?;
    f.snapshot = preparation.runtime;
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let make_intent = |f: &Fixture, queue: &QueueSnapshot, sequence| {
        SubmitQueuedPlaybackRecovery {
            command: command(
                &f,
                Action::PlaySelected {
                    target: StartTarget::OrdinaryMedia {
                        media_id: retry_target,
                        intent: OrdinaryViewingStartIntent::Resume,
                    },
                    placement: Placement::Now,
                },
            ),
            origin_operation_id: eof.operation_id,
            expected_origin_sequence: sequence,
            expected_queue_revision: queue.revision,
            retired_queue_revision: None,
        }
    };
    let rejected = Box::pin(f.repo.submit_connected_queued_playback_recovery(
        f.controller,
        &f.corpus,
        make_intent(&f, &queue, unknown.sequence),
    ))
    .await;
    let Err(error) = rejected else {
        panic!("Unknown must not admit fresh recovery");
    };
    assert!(
        matches!(
            error,
            CompanionError::Conflict("positive_no_dispatch_required")
        ),
        "unexpected Unknown refusal: {error}"
    );
    let positive = Box::pin(f.repo.fail_connected_queue_boundary(
        f.receiver,
        &f.corpus,
        eof.operation_id,
        ReportFailure {
            execution_id: first.execution_id,
            kind: FailureKind::BeforeEffect,
        },
    ))
    .await?;
    assert!(
        positive.eof_accepted && positive.target_failed_before_effect.is_some()
    );
    // Persist the original native no-dispatch fact before allocating a new scope.
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert!(
        !queue.boundary_pending,
        "positive cleanup settles original target uncertainty"
    );
    let origin_phases:serde_json::Value=sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(a) ORDER BY phase) FROM companion_connected_domain_attempts a WHERE owner_id=$1 AND operation_id=$2").bind(f.owner).bind(eof.operation_id).fetch_one(&pool).await?;
    let return_token:Uuid=sqlx::query_scalar("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2").bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    assert_eq!(queue.entries.len(), 1);
    assert_eq!(
        queue.entries[0].target,
        StartTarget::OrdinaryMedia {
            media_id: future,
            intent: OrdinaryViewingStartIntent::Resume
        }
    );
    let current_origin = f
        .repo
        .connected_queue_boundary_receipt(f.receiver, eof.operation_id)
        .await?;
    let recovery = make_intent(&f, &queue, current_origin.sequence);
    sqlx::query("UPDATE companion_connected_operations SET retained_until=clock_timestamp()-interval '1 second' WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(eof.operation_id).execute(&pool).await?;
    Box::pin(f.repo.submit_connected_queued_playback_recovery(
        f.controller,
        &f.corpus,
        recovery.clone(),
    ))
    .await?;
    assert_eq!(sqlx::query_scalar::<_,serde_json::Value>("SELECT jsonb_agg(to_jsonb(a) ORDER BY phase) FROM companion_connected_domain_attempts a WHERE owner_id=$1 AND operation_id=$2").bind(f.owner).bind(eof.operation_id).fetch_one(&pool).await?,origin_phases);
    let packet = channel_start::packet(&f, &recovery.command).await?;
    let before = channel_start::domain_state(&pool, f.owner).await?;
    let origin_before_failed_authorization: serde_json::Value = sqlx::query_scalar("SELECT document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(eof.operation_id).fetch_one(&pool).await?;
    sqlx::raw_sql("CREATE FUNCTION queued_recovery_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='authorized' AND NEW.document->'queued_playback_recovery' IS NOT NULL THEN RAISE EXCEPTION 'fixture queued recovery final save'; END IF; RETURN NEW; END $$; CREATE TRIGGER queued_recovery_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION queued_recovery_test_abort();").execute(&pool).await?;
    assert!(
        Box::pin(f.repo.authorize_connected_command(
            f.receiver,
            &f.corpus,
            recovery.command.operation_id,
            packet.clone()
        ))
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
    assert_eq!(sqlx::query_scalar::<_,serde_json::Value>("SELECT document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(eof.operation_id).fetch_one(&pool).await?, origin_before_failed_authorization);
    sqlx::raw_sql("DROP TRIGGER queued_recovery_test_abort ON companion_connected_operations; DROP FUNCTION queued_recovery_test_abort();").execute(&pool).await?;
    let permit = Box::pin(f.repo.authorize_connected_command(
        f.receiver,
        &f.corpus,
        recovery.command.operation_id,
        packet.clone(),
    ))
    .await?;
    assert_eq!(
        permit.prepared.as_ref().unwrap().context().media_id(),
        retry_target
    );
    assert_ne!(permit.execution_id, first.execution_id);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        queue
    );
    assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2").bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?,return_token);
    assert_eq!(sqlx::query_scalar::<_,serde_json::Value>("SELECT jsonb_agg(to_jsonb(a) ORDER BY phase) FROM companion_connected_domain_attempts a WHERE owner_id=$1 AND operation_id=$2").bind(f.owner).bind(eof.operation_id).fetch_one(&pool).await?,origin_phases);
    let committed = channel_start::domain_state(&pool, f.owner).await?;
    assert!(matches!(
        Box::pin(f.repo.authorize_connected_command(
            f.receiver,
            &f.corpus,
            recovery.command.operation_id,
            packet.clone()
        ))
        .await,
        Err(CompanionError::Conflict("execution_already_authorized"))
    ));
    assert_eq!(
        channel_start::domain_state(&pool, f.owner).await?,
        committed
    );
    Box::pin(f.repo.submit_connected_queued_playback_recovery(
        f.controller,
        &f.corpus,
        recovery.clone(),
    ))
    .await?;
    assert_eq!(
        channel_start::domain_state(&pool, f.owner).await?,
        committed
    );
    personal::started(
        &mut f,
        recovery.command.operation_id,
        &permit,
        packet.snapshot,
    )
    .await?;
    assert_eq!(Box::pin(follow_eof(&pool, &mut f)).await?, future);
    assert_eq!(Box::pin(follow_eof(&pool, &mut f)).await?, next);
    assert_eq!(
        f.snapshot.context.as_ref().unwrap().kind(),
        ContextKind::FiniteChannel
    );
    let returned = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert!(
        returned.entries.is_empty()
            && returned.continuation.is_none()
            && !returned.boundary_pending
    );
    assert_eq!(ferrex_core::database::repositories::channels::PostgresChannelRepository::new(pool.clone()).session(f.owner,channel).await?.cursor,1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queued_oneoff_recovery_carries_exact_retired_queue_only_with_fresh_full_family_explicit_cas(
    pool: PgPool,
) -> Result<()> {
    let (mut f, next, _, channel) =
        Box::pin(boundary::finite_oneoff_fixture(&pool)).await?;
    f.repo = f.repo.clone().with_connected_idle_starts();
    let retry_target = boundary::movie(&pool, &f, 568).await?;
    let future = boundary::movie(&pool, &f, 569).await?;
    for media_id in [retry_target, future] {
        Box::pin(f.repo.submit_connected_command(
            f.controller,
            &f.corpus,
            command(
                &f,
                Action::PlaySelected {
                    target: StartTarget::OrdinaryMedia {
                        media_id,
                        intent: OrdinaryViewingStartIntent::Resume,
                    },
                    placement: Placement::Next,
                },
            ),
        ))
        .await?;
    }
    let eof = boundary::eof(&pool, &f).await?;
    Box::pin(f.repo.submit_connected_queue_boundary(
        f.receiver,
        &f.corpus,
        f.incarnation,
        eof.clone(),
    ))
    .await?;
    let (preparation, reply) = Box::pin(boundary::prepare(&f, &eof)).await?;
    let QueueBoundaryReply::Prepare { permit: first, .. } = reply else {
        unreachable!()
    };
    Box::pin(f.repo.fail_connected_queue_boundary(
        f.receiver,
        &f.corpus,
        eof.operation_id,
        ReportFailure {
            execution_id: first.execution_id,
            kind: FailureKind::BeforeEffect,
        },
    ))
    .await?;
    let old_incarnation = f.incarnation;
    let old_receiver = f.receiver;
    let old_queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let old_token:Uuid=sqlx::query_scalar("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2").bind(f.owner).bind(old_incarnation).fetch_one(&pool).await?;
    let crypto = recovery::crypto()?;
    let token = recovery::refresh_token(&pool, &crypto, f.receiver).await?;
    let renewed = recovery::rotate(&pool, crypto, &token).await?;
    let original = Box::pin(f.repo.recover_connected_queue_boundary(
        renewed,
        &f.corpus,
        eof.operation_id,
        RecoverCommand {
            original_auth_session_id: old_receiver.auth_session_id,
        },
    ))
    .await?;
    assert_eq!(original.queue, old_queue);
    assert!(original.last_receipt.target_failed_before_effect.is_some());
    let current = Box::pin(f.repo.register(
        renewed,
        RegisterReceiver {
            request_id: Uuid::now_v7(),
            issued_at: Utc::now(),
            expected_incarnation: Some(old_incarnation),
            platform: ReceiverPlatform::AndroidTv,
            protocol_version: 1,
            supported_actions: vec![],
        },
    ))
    .await?;
    f.receiver = renewed;
    f.incarnation = current.incarnation;
    f.snapshot = preparation.runtime;
    f.snapshot.fence = ReceiverFence {
        incarnation: current.incarnation,
        control_epoch: 0,
        local_generation: 1,
    };
    f.snapshot.sequence = 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let selection = Box::pin(f.repo.select(
        f.controller,
        SelectTarget {
            request_id: Uuid::now_v7(),
            issued_at: Utc::now(),
            target_device_session_id: current.device_session_id,
            expected_incarnation: current.incarnation,
        },
    ))
    .await?;
    f.grant = Box::pin(f.repo.connect_selection(
        f.controller,
        ConnectSelection {
            request_id: Uuid::now_v7(),
            issued_at: Utc::now(),
            selection_grant_id: selection.grant_id,
            expected_revision: selection.revision as u64,
        },
    ))
    .await?;
    let destination = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert!(
        destination.entries.is_empty() && destination.continuation.is_none()
    );
    let intent = SubmitQueuedPlaybackRecovery {
        command: command(
            &f,
            Action::PlaySelected {
                target: StartTarget::OrdinaryMedia {
                    media_id: retry_target,
                    intent: OrdinaryViewingStartIntent::Resume,
                },
                placement: Placement::Now,
            },
        ),
        origin_operation_id: eof.operation_id,
        expected_origin_sequence: original.last_receipt.sequence,
        expected_queue_revision: destination.revision,
        retired_queue_revision: Some(old_queue.revision),
    };
    let before = channel_start::domain_state(&pool, f.owner).await?;
    let mut missing = intent.clone();
    missing.retired_queue_revision = None;
    assert!(matches!(
        Box::pin(f.repo.submit_connected_queued_playback_recovery(
            f.controller,
            &f.corpus,
            missing
        ))
        .await,
        Err(CompanionError::Conflict("old_queue_recovery_required"))
    ));
    let mut stale = intent.clone();
    stale.retired_queue_revision = Some(old_queue.revision - 1);
    assert!(matches!(
        Box::pin(f.repo.submit_connected_queued_playback_recovery(
            f.controller,
            &f.corpus,
            stale
        ))
        .await,
        Err(CompanionError::Conflict("queue_changed"))
    ));
    assert_eq!(channel_start::domain_state(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        destination
    );
    let trigger = format!(
        "CREATE FUNCTION queue_carry_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.id='{}'::uuid THEN RAISE EXCEPTION 'fixture recovery admission final save'; END IF; RETURN NEW; END $$; CREATE TRIGGER queue_carry_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION queue_carry_test_abort();",
        intent.command.operation_id
    );
    sqlx::raw_sql(&trigger).execute(&pool).await?;
    assert!(
        Box::pin(f.repo.submit_connected_queued_playback_recovery(
            f.controller,
            &f.corpus,
            intent.clone()
        ))
        .await
        .is_err()
    );
    assert_eq!(channel_start::domain_state(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        destination
    );
    assert_eq!(
        Box::pin(f.repo.recover_connected_queue_boundary(
            renewed,
            &f.corpus,
            eof.operation_id,
            RecoverCommand {
                original_auth_session_id: old_receiver.auth_session_id
            }
        ))
        .await?
        .queue,
        old_queue
    );
    sqlx::raw_sql("DROP TRIGGER queue_carry_test_abort ON companion_connected_operations; DROP FUNCTION queue_carry_test_abort();").execute(&pool).await?;
    Box::pin(f.repo.submit_connected_queued_playback_recovery(
        f.controller,
        &f.corpus,
        intent.clone(),
    ))
    .await?;
    let moved = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(moved.entries, old_queue.entries);
    assert_eq!(moved.continuation, old_queue.continuation);
    assert_eq!(moved.revision, destination.revision + 1);
    assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2").bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?,old_token);
    let retired = Box::pin(f.repo.recover_connected_queue_boundary(
        renewed,
        &f.corpus,
        eof.operation_id,
        RecoverCommand {
            original_auth_session_id: old_receiver.auth_session_id,
        },
    ))
    .await?;
    assert!(
        retired.queue.entries.is_empty()
            && retired.queue.continuation.is_none()
    );
    assert_eq!(retired.queue.revision, old_queue.revision + 1);
    let committed = channel_start::domain_state(&pool, f.owner).await?;
    Box::pin(f.repo.submit_connected_queued_playback_recovery(
        f.controller,
        &f.corpus,
        intent.clone(),
    ))
    .await?;
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        moved
    );
    assert_eq!(
        channel_start::domain_state(&pool, f.owner).await?,
        committed
    );
    let packet = channel_start::packet(&f, &intent.command).await?;
    let permit = Box::pin(f.repo.authorize_connected_command(
        f.receiver,
        &f.corpus,
        intent.command.operation_id,
        packet.clone(),
    ))
    .await?;
    assert_eq!(
        permit.prepared.as_ref().unwrap().context().media_id(),
        retry_target
    );
    personal::started(
        &mut f,
        intent.command.operation_id,
        &permit,
        packet.snapshot,
    )
    .await?;
    assert_eq!(Box::pin(follow_eof(&pool, &mut f)).await?, future);
    assert_eq!(Box::pin(follow_eof(&pool, &mut f)).await?, next);
    assert_eq!(ferrex_core::database::repositories::channels::PostgresChannelRepository::new(pool.clone()).session(f.owner,channel).await?.cursor,1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_explicit_queue_head_after_real_stop_preserves_future_and_return_atomically(
    pool: PgPool,
) -> Result<()> {
    let (mut f, next, _, channel) =
        Box::pin(boundary::finite_oneoff_fixture(&pool)).await?;
    f.repo = f.repo.clone().with_connected_idle_starts();
    let head = boundary::movie(&pool, &f, 570).await?;
    let future = boundary::movie(&pool, &f, 571).await?;
    for media_id in [head, future] {
        Box::pin(f.repo.submit_connected_command(
            f.controller,
            &f.corpus,
            command(
                &f,
                Action::PlaySelected {
                    target: StartTarget::OrdinaryMedia {
                        media_id,
                        intent: OrdinaryViewingStartIntent::Resume,
                    },
                    placement: Placement::Next,
                },
            ),
        ))
        .await?;
    }
    // Native Stop arrives through the normal ordinary reporter. No EOF is made.
    let Some(PlaybackContext::Ordinary { binding }) =
        f.snapshot.context.clone()
    else {
        unreachable!()
    };
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(binding.viewing_id).fetch_one(&pool).await?;
    PostgresWatchStatusRepository::new(pool.clone())
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            binding.device_id,
            binding.viewing_id,
            &OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                binding,
                local_engine_generation: f.snapshot.fence.local_generation,
                event_sequence: 2,
                position_ms: 35_000,
                duration_ms: Some(200_000),
                terminal: OrdinaryViewingTerminal::Stop,
                expected_viewing_revision: revision as u64,
            },
        )
        .await?;
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    f.snapshot.context = None;
    f.snapshot.position = None;
    f.snapshot.state = RuntimeState::Idle;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let return_token: Uuid = sqlx::query_scalar("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    let intent = SubmitQueuePlaybackResume {
        command: command(
            &f,
            Action::PlaySelected {
                target: StartTarget::OrdinaryMedia {
                    media_id: head,
                    intent: OrdinaryViewingStartIntent::Resume,
                },
                placement: Placement::Now,
            },
        ),
        expected_queue_revision: queue.revision,
        retired_queue: None,
    };
    let before = channel_start::domain_state(&pool, f.owner).await?;
    let mut wrong = intent.clone();
    wrong.command.operation_id = Uuid::now_v7();
    wrong.command.action = Action::PlaySelected {
        target: StartTarget::OrdinaryMedia {
            media_id: future,
            intent: OrdinaryViewingStartIntent::Resume,
        },
        placement: Placement::Now,
    };
    assert!(matches!(
        Box::pin(f.repo.submit_connected_queue_return_resume(
            f.controller,
            &f.corpus,
            wrong
        ))
        .await,
        Err(CompanionError::Conflict("queue_head_changed"))
    ));
    let mut stale = intent.clone();
    stale.command.operation_id = Uuid::now_v7();
    stale.expected_queue_revision -= 1;
    assert!(matches!(
        Box::pin(f.repo.submit_connected_queue_return_resume(
            f.controller,
            &f.corpus,
            stale
        ))
        .await,
        Err(CompanionError::Conflict("queue_changed"))
    ));
    assert_eq!(channel_start::domain_state(&pool, f.owner).await?, before);
    // Admission pins the accepted enqueue before pruning its expired history.
    sqlx::query("UPDATE companion_connected_operations SET retained_until=clock_timestamp()-interval '1 second' WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(queue.entries[0].operation_id).execute(&pool).await?;
    Box::pin(f.repo.submit_connected_queue_return_resume(
        f.controller,
        &f.corpus,
        intent.clone(),
    ))
    .await?;
    let packet = channel_start::packet(&f, &intent.command).await?;
    let before = channel_start::domain_state(&pool, f.owner).await?;
    sqlx::raw_sql("CREATE FUNCTION queued_entry_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='authorized' AND NEW.document->'queued_entry_resume' IS NOT NULL THEN RAISE EXCEPTION 'fixture queued entry final save'; END IF; RETURN NEW; END $$; CREATE TRIGGER queued_entry_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION queued_entry_test_abort();").execute(&pool).await?;
    assert!(
        Box::pin(f.repo.authorize_connected_command(
            f.receiver,
            &f.corpus,
            intent.command.operation_id,
            packet.clone()
        ))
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
    sqlx::raw_sql("DROP TRIGGER queued_entry_test_abort ON companion_connected_operations; DROP FUNCTION queued_entry_test_abort();").execute(&pool).await?;
    let permit = Box::pin(f.repo.authorize_connected_command(
        f.receiver,
        &f.corpus,
        intent.command.operation_id,
        packet.clone(),
    ))
    .await?;
    assert_eq!(permit.prepared.as_ref().unwrap().context().media_id(), head);
    let remaining = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(remaining.entries, queue.entries[1..]);
    assert_eq!(remaining.revision, queue.revision + 1);
    assert_eq!(remaining.continuation, queue.continuation);
    assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2").bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?, return_token);
    let committed = channel_start::domain_state(&pool, f.owner).await?;
    assert!(matches!(
        Box::pin(f.repo.authorize_connected_command(
            f.receiver,
            &f.corpus,
            intent.command.operation_id,
            packet.clone()
        ))
        .await,
        Err(CompanionError::Conflict("execution_already_authorized"))
    ));
    Box::pin(f.repo.submit_connected_queue_return_resume(
        f.controller,
        &f.corpus,
        intent.clone(),
    ))
    .await?;
    assert_eq!(
        channel_start::domain_state(&pool, f.owner).await?,
        committed
    );
    personal::started(
        &mut f,
        intent.command.operation_id,
        &permit,
        packet.snapshot,
    )
    .await?;
    assert_eq!(Box::pin(follow_eof(&pool, &mut f)).await?, future);
    assert_eq!(Box::pin(follow_eof(&pool, &mut f)).await?, next);
    assert_eq!(
        f.snapshot.context.as_ref().unwrap().kind(),
        ContextKind::FiniteChannel
    );
    assert_eq!(ferrex_core::database::repositories::channels::PostgresChannelRepository::new(pool.clone()).session(f.owner,channel).await?.cursor, 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queued_oneoff_recovery_consumes_delivered_origins_and_only_latest_unused_successor_can_retry_even_after_pruning(
    pool: PgPool,
) -> Result<()> {
    let (mut f, _, _, _) =
        Box::pin(boundary::finite_oneoff_fixture(&pool)).await?;
    f.repo = f.repo.clone().with_connected_idle_starts();
    let target = boundary::movie(&pool, &f, 574).await?;
    let future = boundary::movie(&pool, &f, 575).await?;
    for media_id in [target, future] {
        Box::pin(f.repo.submit_connected_command(
            f.controller,
            &f.corpus,
            command(
                &f,
                Action::PlaySelected {
                    target: StartTarget::OrdinaryMedia {
                        media_id,
                        intent: OrdinaryViewingStartIntent::Resume,
                    },
                    placement: Placement::Next,
                },
            ),
        ))
        .await?;
    }
    let eof = boundary::eof(&pool, &f).await?;
    Box::pin(f.repo.submit_connected_queue_boundary(
        f.receiver,
        &f.corpus,
        f.incarnation,
        eof.clone(),
    ))
    .await?;
    let (runtime, reply) = Box::pin(boundary::prepare(&f, &eof)).await?;
    let QueueBoundaryReply::Prepare { permit, .. } = reply else {
        unreachable!()
    };
    Box::pin(f.repo.fail_connected_queue_boundary(
        f.receiver,
        &f.corpus,
        eof.operation_id,
        ReportFailure {
            execution_id: permit.execution_id,
            kind: FailureKind::BeforeEffect,
        },
    ))
    .await?;
    f.snapshot = runtime.runtime;
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let make = |f: &Fixture, origin, sequence, revision| {
        SubmitQueuedPlaybackRecovery {
            command: command(
                f,
                Action::PlaySelected {
                    target: StartTarget::OrdinaryMedia {
                        media_id: target,
                        intent: OrdinaryViewingStartIntent::Resume,
                    },
                    placement: Placement::Now,
                },
            ),
            origin_operation_id: origin,
            expected_origin_sequence: sequence,
            expected_queue_revision: revision,
            retired_queue_revision: None,
        }
    };
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let original = f
        .repo
        .connected_queue_boundary_receipt(f.receiver, eof.operation_id)
        .await?;
    let r1 = make(&f, eof.operation_id, original.sequence, queue.revision);
    Box::pin(f.repo.submit_connected_queued_playback_recovery(
        f.controller,
        &f.corpus,
        r1.clone(),
    ))
    .await?;
    let packet1 = channel_start::packet(&f, &r1.command).await?;
    let permit1 = Box::pin(f.repo.authorize_connected_command(
        f.receiver,
        &f.corpus,
        r1.command.operation_id,
        packet1.clone(),
    ))
    .await?;
    assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT (document->>'queued_recovery_successor')::uuid FROM companion_connected_operations WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(eof.operation_id).fetch_one(&pool).await?, r1.command.operation_id);
    // This successor was genuinely unused, with its own original positive proof
    // and actual ordinary cleanup. Only it may supply the next Retry origin.
    Box::pin(f.repo.fail_connected_command(
        f.receiver,
        r1.command.operation_id,
        ReportFailure {
            execution_id: permit1.execution_id,
            kind: FailureKind::BeforeEffect,
        },
    ))
    .await?;
    f.snapshot = packet1.snapshot;
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let r1_fact = f
        .repo
        .connected_command_receipt(f.receiver, r1.command.operation_id)
        .await?;
    assert_eq!(r1_fact.execution, Execution::FailedBeforeEffect);
    let current = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let r2 = make(
        &f,
        r1.command.operation_id,
        r1_fact.sequence,
        current.revision,
    );
    Box::pin(f.repo.submit_connected_queued_playback_recovery(
        f.controller,
        &f.corpus,
        r2.clone(),
    ))
    .await?;
    let packet2 = channel_start::packet(&f, &r2.command).await?;
    let permit2 = Box::pin(f.repo.authorize_connected_command(
        f.receiver,
        &f.corpus,
        r2.command.operation_id,
        packet2.clone(),
    ))
    .await?;
    assert_ne!(permit1.execution_id, permit2.execution_id);
    personal::started(
        &mut f,
        r2.command.operation_id,
        &permit2,
        packet2.snapshot,
    )
    .await?;
    // Actual normal Stop after successful delivery. The receiver is again idle,
    // so stale positive ancestry must be fenced independently of receiver_busy.
    let Some(PlaybackContext::Ordinary { binding }) =
        f.snapshot.context.clone()
    else {
        unreachable!()
    };
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(binding.viewing_id).fetch_one(&pool).await?;
    PostgresWatchStatusRepository::new(pool.clone())
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            binding.device_id,
            binding.viewing_id,
            &OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                binding,
                local_engine_generation: f.snapshot.fence.local_generation,
                event_sequence: 2,
                position_ms: 35_000,
                duration_ms: Some(200_000),
                terminal: OrdinaryViewingTerminal::Stop,
                expected_viewing_revision: revision as u64,
            },
        )
        .await?;
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    f.snapshot.context = None;
    f.snapshot.position = None;
    f.snapshot.state = RuntimeState::Idle;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let before = channel_start::domain_state(&pool, f.owner).await?;
    let current = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    for (origin, sequence) in [
        (eof.operation_id, original.sequence),
        (r1.command.operation_id, r1_fact.sequence),
    ] {
        assert!(matches!(
            Box::pin(f.repo.submit_connected_queued_playback_recovery(
                f.controller,
                &f.corpus,
                make(&f, origin, sequence, current.revision)
            ))
            .await,
            Err(CompanionError::Conflict("queued_recovery_origin_consumed"))
        ));
    }
    // Same submitted IDs remain factual after real delivery/Stop; no new Begin,
    // permit or queue transition appears when either old request is replayed.
    for request in [&r1, &r2] {
        let facts = f
            .repo
            .connected_command_receipt(
                f.controller,
                request.command.operation_id,
            )
            .await?;
        assert_eq!(
            Box::pin(f.repo.submit_connected_queued_playback_recovery(
                f.controller,
                &f.corpus,
                request.clone()
            ))
            .await?,
            facts
        );
    }
    assert_eq!(channel_start::domain_state(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        current
    );

    // Simulate an issued pre-fix successor without its private tombstone. Before
    // retention prunes R2, legacy first facts must seal R1's consumption forever
    // while that original origin remains readable. No receipt/phase is edited.
    sqlx::query("UPDATE companion_connected_operations SET document=document-'queued_recovery_successor' WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(r1.command.operation_id).execute(&pool).await?;
    sqlx::query("UPDATE companion_connected_operations SET retained_until=clock_timestamp()-interval '1 second' WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(r2.command.operation_id).execute(&pool).await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    Box::pin(f.repo.submit_connected_command(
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
    ))
    .await?;
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT (document->>'queued_recovery_successor')::uuid FROM companion_connected_operations WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(r1.command.operation_id).fetch_one(&pool).await?, r2.command.operation_id);
    assert!(!sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND id=$2)").bind(f.owner).bind(r2.command.operation_id).fetch_one(&pool).await?);
    let before = channel_start::domain_state(&pool, f.owner).await?;
    let current = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert!(matches!(
        Box::pin(f.repo.submit_connected_queued_playback_recovery(
            f.controller,
            &f.corpus,
            make(
                &f,
                r1.command.operation_id,
                r1_fact.sequence,
                current.revision
            )
        ))
        .await,
        Err(CompanionError::Conflict("queued_recovery_origin_consumed"))
    ));
    assert_eq!(channel_start::domain_state(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        current
    );
    Ok(())
}
