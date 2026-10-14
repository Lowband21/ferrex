use super::*;

pub(super) async fn source(pool: &PgPool, kind: u8) -> Result<Fixture> {
    if kind == 0 {
        return fixture(pool).await;
    }
    if kind == 1 {
        return Ok(Box::pin(channel_source::fixture_source(pool)).await?.0);
    }
    let (mut f, _, channel_id) =
        Box::pin(personal::personal_fixture(pool)).await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::PersonalChannel { channel_id },
            placement: Placement::Now,
        },
    );
    Box::pin(f.repo.submit_connected_command(
        f.controller,
        &f.corpus,
        request.clone(),
    ))
    .await?;
    let packet = channel_start::packet(&f, &request).await?;
    let ChannelStartReply::Prepare { permit, .. } =
        Box::pin(f.repo.authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        ))
        .await?
    else {
        unreachable!()
    };
    Box::pin(personal::started(
        &mut f,
        request.operation_id,
        &permit,
        packet.snapshot,
    ))
    .await?;
    f.snapshot.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 35_000,
        duration_ms: Some(200_000),
    });
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    Ok(f)
}
pub(super) async fn authorize(
    f: &Fixture,
    recovery: &SubmitTransferRecovery,
    packet: AuthorizeCommand,
    ordinary: bool,
) -> Result<ExecutionPermit> {
    if ordinary {
        return Ok(Box::pin(f.repo.authorize_connected_command(
            f.receiver,
            &f.corpus,
            recovery.command.operation_id,
            packet,
        ))
        .await?);
    }
    let ChannelStartReply::Prepare { permit, .. } =
        Box::pin(f.repo.authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            recovery.command.operation_id,
            packet,
        ))
        .await?
    else {
        panic!("retained current item must have one first load")
    };
    Ok(permit)
}
async fn unused_transfer_case(pool: PgPool, kind: u8) -> Result<()> {
    let mut f = Box::pin(source(&pool, kind)).await?;
    f.repo = f
        .repo
        .clone()
        .with_connected_idle_starts()
        .with_connected_channel_starts();
    let pair = Box::pin(transfer::pair(&mut f)).await?;
    if kind == 0 {
        let media_id = boundary::movie(&pool, &f, 578).await?;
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
    let source_context = f.snapshot.context.clone().unwrap();
    let old_delivery = match &source_context {
        PlaybackContext::Ordinary { binding } => binding.delivery_id,
        PlaybackContext::FiniteChannel { ticket, .. } => ticket.directive_id,
        PlaybackContext::PersonalChannel { ticket, .. } => {
            ticket.ticket.directive_id
        }
    };
    let viewing: Uuid = sqlx::query_scalar("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND delivery_id=$2")
        .bind(f.owner).bind(old_delivery).fetch_one(&pool).await?;
    let target = match &source_context {
        PlaybackContext::Ordinary { binding } => StartTarget::OrdinaryMedia {
            media_id: binding.media_id,
            intent: OrdinaryViewingStartIntent::Resume,
        },
        PlaybackContext::FiniteChannel { ticket, .. } => {
            StartTarget::FiniteChannel {
                channel_id: ticket.channel_id,
            }
        }
        PlaybackContext::PersonalChannel { ticket, .. } => {
            StartTarget::PersonalChannel {
                channel_id: ticket.ticket.channel_id,
            }
        }
    };
    let (original, _, destination, first) =
        Box::pin(transfer::authorize_pair(&pool, &f, &pair)).await?;
    let committed = watch_snapshot(&pool, f.owner).await?;
    let committed_position: i64 = sqlx::query_scalar("SELECT position_ms FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(viewing).fetch_one(&pool).await?;
    f.repo
        .fail_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            original.operation_id,
            ReportFailure {
                execution_id: first.execution_id,
                kind: FailureKind::Unknown,
            },
        )
        .await?;
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    let positive = Box::pin(f.repo.fail_connected_transfer_destination(
        pair.actor,
        &f.corpus,
        original.operation_id,
        ReportFailure {
            execution_id: first.execution_id,
            kind: FailureKind::BeforeEffect,
        },
    ))
    .await?;
    assert!(
        positive.ownership_committed
            && positive.target_failed_before_effect.is_some()
    );
    let held = watch_snapshot(&pool, f.owner).await?;
    for key in ["events", "global"] {
        assert_eq!(held[key], committed[key]);
    }
    let row: (Uuid,bool,bool,i64) = sqlx::query_as("SELECT device_id,playback_closed,delivery_id IS NULL,position_ms FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(viewing).fetch_one(&pool).await?;
    assert_eq!(row, (pair.client, false, false, committed_position));
    let old_queue = f
        .repo
        .read_own_connected_queue(pair.actor, pair.incarnation)
        .await?;
    f.receiver = pair.actor;
    f.incarnation = pair.incarnation;
    f.grant = pair.grant;
    f.snapshot = destination.runtime;
    if kind == 0 {
        Box::pin(queue_resume::renewed_waiting_receiver(&pool, &mut f)).await?;
    } else {
        f.snapshot.fence.local_generation += 1;
        f.snapshot.sequence += 1;
        f.repo
            .publish_connected_state(
                f.receiver,
                f.incarnation,
                f.snapshot.clone(),
            )
            .await?;
    }
    let current = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let recovery = SubmitTransferRecovery {
        command: command(
            &f,
            Action::PlaySelected {
                target,
                placement: Placement::Now,
            },
        ),
        origin_operation_id: original.operation_id,
        expected_origin_sequence: positive.sequence,
        expected_queue_revision: current.revision,
        retired_queue_revision: (kind == 0).then_some(old_queue.revision),
    };
    if kind == 0 {
        let before =
            Box::pin(queue_resume::return_mutation_facts(&pool, &f)).await?;
        sqlx::raw_sql("CREATE FUNCTION transfer_recovery_admission_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='pending' AND NEW.document->'transfer_recovery' IS NOT NULL THEN RAISE EXCEPTION 'fixture transfer recovery admission'; END IF; RETURN NEW; END $$; CREATE TRIGGER transfer_recovery_admission_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION transfer_recovery_admission_abort();").execute(&pool).await?;
        assert!(
            Box::pin(f.repo.submit_connected_transfer_recovery(
                f.controller,
                &f.corpus,
                recovery.clone()
            ))
            .await
            .is_err()
        );
        assert_eq!(
            Box::pin(queue_resume::return_mutation_facts(&pool, &f)).await?,
            before
        );
        sqlx::raw_sql("DROP TRIGGER transfer_recovery_admission_abort ON companion_connected_operations; DROP FUNCTION transfer_recovery_admission_abort();").execute(&pool).await?;
    }
    Box::pin(f.repo.submit_connected_transfer_recovery(
        f.controller,
        &f.corpus,
        recovery.clone(),
    ))
    .await?;
    let retained: (bool, bool, i64) = sqlx::query_as("SELECT playback_closed,delivery_id IS NULL,position_ms FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(viewing).fetch_one(&pool).await?;
    assert_eq!(retained, (false, true, committed_position));
    let carried = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(carried.entries, old_queue.entries);
    assert_eq!(carried.continuation, old_queue.continuation);
    let packet = channel_start::packet(&f, &recovery.command).await?;
    if kind == 0 {
        let before =
            Box::pin(queue_resume::return_mutation_facts(&pool, &f)).await?;
        sqlx::raw_sql("CREATE FUNCTION transfer_recovery_authorize_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='authorized' AND NEW.document->'transfer_recovery' IS NOT NULL THEN RAISE EXCEPTION 'fixture transfer recovery authorize'; END IF; RETURN NEW; END $$; CREATE TRIGGER transfer_recovery_authorize_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION transfer_recovery_authorize_abort();").execute(&pool).await?;
        assert!(
            Box::pin(authorize(&f, &recovery, packet.clone(), true))
                .await
                .is_err()
        );
        assert_eq!(
            Box::pin(queue_resume::return_mutation_facts(&pool, &f)).await?,
            before
        );
        sqlx::raw_sql("DROP TRIGGER transfer_recovery_authorize_abort ON companion_connected_operations; DROP FUNCTION transfer_recovery_authorize_abort();").execute(&pool).await?;
    }
    let permit =
        Box::pin(authorize(&f, &recovery, packet.clone(), kind == 0)).await?;
    assert_ne!(permit.execution_id, first.execution_id);
    let prepared = permit.prepared.as_ref().unwrap();
    let delivery = match prepared.context() {
        PlaybackContext::Ordinary { binding } => binding.delivery_id,
        PlaybackContext::FiniteChannel { ticket, .. } => ticket.directive_id,
        PlaybackContext::PersonalChannel { ticket, .. } => {
            ticket.ticket.directive_id
        }
    };
    assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND delivery_id=$2").bind(f.owner).bind(delivery).fetch_one(&pool).await?, viewing);
    let after = watch_snapshot(&pool, f.owner).await?;
    for key in ["events", "global"] {
        assert_eq!(after[key], held[key]);
    }
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        carried
    );
    Box::pin(personal::started(
        &mut f,
        recovery.command.operation_id,
        &permit,
        packet.snapshot,
    ))
    .await?;
    let facts = f
        .repo
        .connected_command_receipt(f.controller, recovery.command.operation_id)
        .await?;
    assert_eq!(
        Box::pin(f.repo.submit_connected_transfer_recovery(
            f.controller,
            &f.corpus,
            recovery.clone()
        ))
        .await?,
        facts
    );
    let original_facts = f
        .repo
        .connected_transfer_receipt(
            f.controller,
            &f.corpus,
            original.operation_id,
        )
        .await?;
    let fresh = SubmitTransferRecovery {
        command: command(&f, recovery.command.action.clone()),
        expected_origin_sequence: original_facts.sequence,
        expected_queue_revision: carried.revision,
        retired_queue_revision: None,
        ..recovery
    };
    let before =
        Box::pin(queue_resume::return_mutation_facts(&pool, &f)).await?;
    assert!(matches!(
        Box::pin(f.repo.submit_connected_transfer_recovery(
            f.controller,
            &f.corpus,
            fresh
        ))
        .await,
        Err(CompanionError::Conflict(
            "transfer_recovery_origin_consumed"
        ))
    ));
    assert_eq!(
        Box::pin(queue_resume::return_mutation_facts(&pool, &f)).await?,
        before
    );
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_transfer_recovery_ordinary_prior_history_actual_full_scope_and_queue_carry_are_atomic(
    pool: PgPool,
) -> Result<()> {
    Box::pin(unused_transfer_case(pool, 0)).await
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_transfer_recovery_finite_resumes_same_viewing_item_and_destination(
    pool: PgPool,
) -> Result<()> {
    Box::pin(unused_transfer_case(pool, 1)).await
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_transfer_recovery_personal_resumes_same_viewing_turn_and_destination(
    pool: PgPool,
) -> Result<()> {
    Box::pin(unused_transfer_case(pool, 2)).await
}
