//! Actual outer retention/repair of unused Resume and canonical Next issuances.
use super::*;

fn target(context: &PlaybackContext) -> StartTarget {
    match context {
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
    }
}
fn delivery(context: &PlaybackContext) -> Uuid {
    match context {
        PlaybackContext::Ordinary { binding } => binding.delivery_id,
        PlaybackContext::FiniteChannel { ticket, .. } => ticket.directive_id,
        PlaybackContext::PersonalChannel { ticket, .. } => {
            ticket.ticket.directive_id
        }
    }
}

async fn issuance(
    pool: &PgPool,
    kind: u8,
) -> Result<(Fixture, SubmitCommand, ExecutionPermit, ReceiverSnapshot)> {
    if kind == 0 {
        let mut f = fixture(pool).await?;
        f.repo = f.repo.clone().with_connected_idle_starts();
        let pair = Box::pin(transfer::pair(&mut f)).await?;
        let requested = target(f.snapshot.context.as_ref().unwrap());
        let (original, _, destination, permit) =
            Box::pin(transfer::authorize_pair(pool, &f, &pair)).await?;
        let positive = Box::pin(f.repo.fail_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            original.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::BeforeEffect,
            },
        ))
        .await?;
        f.receiver = pair.actor;
        f.incarnation = pair.incarnation;
        f.grant = pair.grant;
        f.snapshot = destination.runtime;
        f.snapshot.sequence += 1;
        f.snapshot.fence.local_generation += 1;
        f.repo
            .publish_connected_state(
                f.receiver,
                f.incarnation,
                f.snapshot.clone(),
            )
            .await?;
        let recovery = SubmitTransferRecovery {
            command: command(
                &f,
                Action::PlaySelected {
                    target: requested,
                    placement: Placement::Now,
                },
            ),
            origin_operation_id: original.operation_id,
            expected_origin_sequence: positive.sequence,
            expected_queue_revision: f
                .repo
                .read_own_connected_queue(f.receiver, f.incarnation)
                .await?
                .revision,
            retired_queue_revision: None,
        };
        Box::pin(f.repo.submit_connected_transfer_recovery(
            f.controller,
            &f.corpus,
            recovery.clone(),
        ))
        .await?;
        let packet = channel_start::packet(&f, &recovery.command).await?;
        let permit = Box::pin(transfer_recovery::authorize(
            &f,
            &recovery,
            packet.clone(),
            true,
        ))
        .await?;
        return Ok((f, recovery.command, permit, packet.snapshot));
    }
    let mut f = if kind == 1 {
        Box::pin(channel_next::finite_source(pool, true)).await?
    } else {
        Box::pin(transfer_recovery::source(pool, 2)).await?
    };
    f.repo = f.repo.clone().with_connected_channel_next();
    let action = if kind == 1 {
        Action::NextItem
    } else {
        Action::NextTurn
    };
    f.snapshot.capabilities.actions.push(action.kind());
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let request = command(&f, action);
    Box::pin(f.repo.submit_connected_command(
        f.controller,
        &f.corpus,
        request.clone(),
    ))
    .await?;
    let packet = Box::pin(channel_next::packet(&f, &request, false)).await?;
    let ChannelStartReply::Prepare { permit, .. } =
        Box::pin(f.repo.authorize_connected_channel_next(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        ))
        .await?
    else {
        panic!("fixture canonical step must prepare")
    };
    Ok((f, request, permit, packet.runtime))
}

async fn recovery_case(pool: &PgPool, kind: u8) -> Result<()> {
    let (mut f, mut origin, mut permit, mut runtime) =
        Box::pin(issuance(pool, kind)).await?;
    let requested = target(&permit.prepared.as_ref().unwrap().context());
    let viewing: Uuid = sqlx::query_scalar("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND delivery_id=$2")
        .bind(f.owner).bind(delivery(&permit.prepared.as_ref().unwrap().context())).fetch_one(pool).await?;
    let history = watch_snapshot(pool, f.owner).await?;
    let position: i64 = sqlx::query_scalar("SELECT position_ms FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(viewing).fetch_one(pool).await?;
    for turn in 0..if kind == 0 { 2 } else { 1 } {
        let unknown = Box::pin(f.repo.fail_connected_command(
            f.receiver,
            origin.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::Unknown,
            },
        ))
        .await?;
        let denied = SubmitPlaybackRecovery {
            command: command(
                &f,
                Action::PlaySelected {
                    target: requested.clone(),
                    placement: Placement::Now,
                },
            ),
            origin_operation_id: origin.operation_id,
            expected_origin_sequence: unknown.sequence,
            expected_queue_revision: f
                .repo
                .read_own_connected_queue(f.receiver, f.incarnation)
                .await?
                .revision,
            retired_queue_revision: None,
        };
        let before =
            Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?;
        assert!(matches!(
            Box::pin(f.repo.submit_connected_playback_recovery(
                f.controller,
                &f.corpus,
                denied
            ))
            .await,
            Err(CompanionError::Conflict("positive_no_dispatch_required"))
        ));
        assert_eq!(
            Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?,
            before
        );
        Box::pin(f.repo.fail_connected_command(
            f.receiver,
            origin.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::BeforeEffect,
            },
        ))
        .await?;
        assert_eq!(
            watch_snapshot(pool, f.owner).await?["events"],
            history["events"]
        );
        f.snapshot = runtime.clone();
        f.snapshot.sequence += 1;
        f.snapshot.fence.local_generation += 1;
        if !f
            .snapshot
            .capabilities
            .actions
            .contains(&ActionKind::PlaySelected)
        {
            f.snapshot
                .capabilities
                .actions
                .push(ActionKind::PlaySelected);
        }
        if kind == 0 && turn == 1 {
            Box::pin(queue_resume::renewed_waiting_receiver(pool, &mut f))
                .await?;
        } else {
            f.repo
                .publish_connected_state(
                    f.receiver,
                    f.incarnation,
                    f.snapshot.clone(),
                )
                .await?;
        }
        let sequence = f
            .repo
            .connected_command_receipt(f.controller, origin.operation_id)
            .await?
            .sequence;
        let recovery = SubmitPlaybackRecovery {
            command: command(
                &f,
                Action::PlaySelected {
                    target: requested.clone(),
                    placement: Placement::Now,
                },
            ),
            origin_operation_id: origin.operation_id,
            expected_origin_sequence: sequence,
            expected_queue_revision: f
                .repo
                .read_own_connected_queue(f.receiver, f.incarnation)
                .await?
                .revision,
            retired_queue_revision: None,
        };
        let before =
            Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?;
        sqlx::raw_sql("CREATE FUNCTION playback_recovery_save_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='pending' AND NEW.document->'transfer_recovery'->>'command_origin'='true' THEN RAISE EXCEPTION 'fixture playback recovery admission'; END IF; RETURN NEW; END $$; CREATE TRIGGER playback_recovery_save_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION playback_recovery_save_abort();").execute(pool).await?;
        assert!(
            Box::pin(f.repo.submit_connected_playback_recovery(
                f.controller,
                &f.corpus,
                recovery.clone()
            ))
            .await
            .is_err()
        );
        assert_eq!(
            Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?,
            before
        );
        sqlx::raw_sql("DROP TRIGGER playback_recovery_save_abort ON companion_connected_operations; DROP FUNCTION playback_recovery_save_abort();").execute(pool).await?;
        Box::pin(f.repo.submit_connected_playback_recovery(
            f.controller,
            &f.corpus,
            recovery.clone(),
        ))
        .await?;
        let held: (bool,bool,i64) = sqlx::query_as("SELECT playback_closed,delivery_id IS NULL,position_ms FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(viewing).fetch_one(pool).await?;
        assert_eq!(held, (false, true, position));
        let packet = channel_start::packet(&f, &recovery.command).await?;
        let before =
            Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?;
        sqlx::raw_sql("CREATE FUNCTION playback_recovery_authorize_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='authorized' AND NEW.document->'transfer_recovery'->>'command_origin'='true' THEN RAISE EXCEPTION 'fixture playback recovery authorize'; END IF; RETURN NEW; END $$; CREATE TRIGGER playback_recovery_authorize_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION playback_recovery_authorize_abort();").execute(pool).await?;
        assert!(
            Box::pin(transfer_recovery::authorize(
                &f,
                &recovery,
                packet.clone(),
                kind == 0
            ))
            .await
            .is_err()
        );
        assert_eq!(
            Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?,
            before
        );
        sqlx::raw_sql("DROP TRIGGER playback_recovery_authorize_abort ON companion_connected_operations; DROP FUNCTION playback_recovery_authorize_abort();").execute(pool).await?;
        let next = Box::pin(transfer_recovery::authorize(
            &f,
            &recovery,
            packet.clone(),
            kind == 0,
        ))
        .await?;
        assert_ne!(next.execution_id, permit.execution_id);
        assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND delivery_id=$2").bind(f.owner).bind(delivery(&next.prepared.as_ref().unwrap().context())).fetch_one(pool).await?, viewing);
        let after = watch_snapshot(pool, f.owner).await?;
        assert_eq!(after["events"], history["events"]);
        assert_eq!(after["global"], history["global"]);
        let facts = f
            .repo
            .connected_command_receipt(
                f.controller,
                recovery.command.operation_id,
            )
            .await?;
        assert_eq!(
            Box::pin(f.repo.submit_connected_playback_recovery(
                f.controller,
                &f.corpus,
                recovery.clone()
            ))
            .await?,
            facts
        );
        let old_facts = f
            .repo
            .connected_command_receipt(f.controller, origin.operation_id)
            .await?;
        let stale = SubmitPlaybackRecovery {
            command: command(&f, recovery.command.action.clone()),
            expected_origin_sequence: old_facts.sequence,
            ..recovery.clone()
        };
        let before =
            Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?;
        assert!(matches!(
            Box::pin(f.repo.submit_connected_playback_recovery(
                f.controller,
                &f.corpus,
                stale
            ))
            .await,
            Err(CompanionError::Conflict(
                "playback_recovery_origin_consumed"
            ))
        ));
        assert_eq!(
            Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?,
            before
        );
        origin = recovery.command;
        permit = next;
        runtime = packet.snapshot;
    }
    Box::pin(personal::started(
        &mut f,
        origin.operation_id,
        &permit,
        runtime,
    ))
    .await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_playback_recovery_ordinary_resume_prior_history_can_be_repaired_twice_with_actual_full_refresh(
    pool: PgPool,
) -> Result<()> {
    Box::pin(recovery_case(&pool, 0)).await
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_playback_recovery_finite_next_keeps_completed_step_and_repairs_same_new_item(
    pool: PgPool,
) -> Result<()> {
    Box::pin(recovery_case(&pool, 1)).await
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_playback_recovery_personal_skip_keeps_observation_turn_and_repairs_same_new_item(
    pool: PgPool,
) -> Result<()> {
    Box::pin(recovery_case(&pool, 2)).await
}
