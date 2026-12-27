//! Changed transactional/auth boundaries for the actual canonical manual Next caller.
use super::*;
#[path = "../support/empty_schedule.rs"]
mod empty_schedule;
use ferrex_core::{
    api::types::channels::*,
    database::repositories::channels::PostgresChannelRepository,
};

pub(super) async fn finite_source(
    pool: &PgPool,
    next: bool,
) -> Result<Fixture> {
    if !next {
        return Ok(Box::pin(channel_source::fixture_source(pool)).await?.0);
    }
    let (mut f, channels, _, mut draft) =
        Box::pin(channel_start::finite(pool)).await?;
    let id = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'next.mkv',100)")
        .bind(file).bind(draft.library_id.0).bind(id).bind(format!("/fixture/controls/{id}.mkv")).execute(pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,589,'Next target',1)")
        .bind(id).bind(draft.library_id.0).bind(file).execute(pool).await?;
    let next = MediaID::Movie(MovieID(id));
    let ChannelSource::Manual { media_ids } = &mut draft.source else {
        unreachable!()
    };
    media_ids.push(next);
    let preview = channels.preview(f.owner, draft).await?;
    let definition = channels
        .save(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
        )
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
    Box::pin(super::personal::started(
        &mut f,
        request.operation_id,
        &permit,
        packet.snapshot,
    ))
    .await?;
    Ok(f)
}

pub(super) async fn packet(
    f: &Fixture,
    request: &SubmitCommand,
) -> Result<AuthorizeChannelNext> {
    let source = Box::pin(authorize(f, request)).await?;
    assert!(source.prepared.is_none());
    let mut paused = f.snapshot.clone();
    paused.sequence += 1;
    paused.state = RuntimeState::Paused;
    paused.position = Some(ConfirmedPosition {
        event_sequence: 77,
        position_ms: if request.action == Action::NextTurn {
            600_000
        } else {
            120_000
        },
        duration_ms: Some(if request.action == Action::NextTurn {
            600_000
        } else {
            200_000
        }),
    });
    let observation =
        match channel_source::channel_checkpoint(f, &paused).await? {
            IdentifiedObservation::PersonalChannel { mut request } => {
                let PersonalChannelCommand::Checkpoint { observation } =
                    request.command
                else {
                    unreachable!()
                };
                request.command = PersonalChannelCommand::SkipTurn {
                    ticket: observation.ticket.clone(),
                    observation: Some(observation),
                };
                IdentifiedObservation::PersonalChannel { request }
            }
            other => other,
        };
    let mut runtime = paused.clone();
    runtime.sequence += 1;
    runtime.fence.local_generation += 1;
    runtime.context = None;
    runtime.position = None;
    runtime.state = RuntimeState::Idle;
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    Ok(AuthorizeChannelNext {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        source_execution_id: source.execution_id,
        expected_queue_revision: queue.revision,
        source_snapshot: paused,
        observation,
        runtime,
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 3,
            drained_through: 3,
        },
    })
}

async fn next_case(pool: &PgPool, personal: bool, no_load: bool) -> Result<()> {
    let mut f = if personal {
        Box::pin(transfer_recovery::source(pool, 2)).await?
    } else {
        Box::pin(finite_source(pool, !no_load)).await?
    };
    if personal {
        if no_load {
            let Some(PlaybackContext::PersonalChannel { ticket, .. }) =
                &f.snapshot.context
            else {
                unreachable!()
            };
            empty_schedule::clear_future_sources(
                &PostgresChannelRepository::new(pool.clone()),
                f.owner,
                ticket.ticket.channel_id,
                super::personal::negotiation(),
            )
            .await?;
        }
        // Both canonical outcome scenarios share this disposable database.
        sqlx::query(
            "UPDATE libraries SET name=$1 WHERE name='Connected controls'",
        )
        .bind(format!("Manual Next ordinary fixture {}", f.owner))
        .execute(pool)
        .await?;
    }
    let action = if personal {
        Action::NextTurn
    } else {
        Action::NextItem
    };
    f.snapshot.capabilities.contexts =
        vec![f.snapshot.context.as_ref().unwrap().kind()];
    f.snapshot.capabilities.actions = vec![action.kind()];
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let request = command(&f, action);
    let before =
        Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?;
    assert!(matches!(
        Box::pin(f.repo.submit_connected_command(
            f.controller,
            &f.corpus,
            request.clone()
        ))
        .await,
        Err(CompanionError::Conflict("unsupported_action"))
    ));
    assert_eq!(
        Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?,
        before
    );
    f.repo = f.repo.clone().with_connected_channel_next();
    Box::pin(f.repo.submit_connected_command(
        f.controller,
        &f.corpus,
        request.clone(),
    ))
    .await?;
    let packet = Box::pin(packet(&f, &request)).await?;
    let before =
        Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?;
    let mut wrong = packet.clone();
    wrong.closed_executor.drained_through = 2;
    assert!(
        Box::pin(f.repo.authorize_connected_channel_next(
            f.receiver,
            &f.corpus,
            request.operation_id,
            wrong
        ))
        .await
        .is_err()
    );
    assert_eq!(
        Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?,
        before
    );
    if personal {
        let mut wrong = packet.clone();
        let IdentifiedObservation::PersonalChannel { request: raw } =
            &mut wrong.observation
        else {
            unreachable!()
        };
        let PersonalChannelCommand::SkipTurn {
            observation: Some(observation),
            ..
        } = &raw.command
        else {
            unreachable!()
        };
        raw.command = PersonalChannelCommand::Checkpoint {
            observation: observation.clone(),
        };
        assert!(
            Box::pin(f.repo.authorize_connected_channel_next(
                f.receiver,
                &f.corpus,
                request.operation_id,
                wrong
            ))
            .await
            .is_err()
        );
        assert_eq!(
            Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?,
            before
        );
    }
    if !no_load {
        // The final command save fails after the real checkpoint/skip and issue.
        sqlx::raw_sql("CREATE FUNCTION channel_next_save_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.document->'channel_next' IS NOT NULL THEN RAISE EXCEPTION 'fixture manual Next save'; END IF; RETURN NEW; END $$; CREATE TRIGGER channel_next_save_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION channel_next_save_abort();").execute(pool).await?;
        assert!(
            Box::pin(f.repo.authorize_connected_channel_next(
                f.receiver,
                &f.corpus,
                request.operation_id,
                packet.clone()
            ))
            .await
            .is_err()
        );
        assert_eq!(
            Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?,
            before
        );
        sqlx::raw_sql("DROP TRIGGER channel_next_save_abort ON companion_connected_operations; DROP FUNCTION channel_next_save_abort();").execute(pool).await?;
    }
    let source_delivery = match packet.source_snapshot.context.as_ref().unwrap()
    {
        PlaybackContext::FiniteChannel { ticket, .. } => ticket.directive_id,
        PlaybackContext::PersonalChannel { ticket, .. } => {
            ticket.ticket.directive_id
        }
        _ => unreachable!(),
    };
    let source_viewing: Uuid = sqlx::query_scalar("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND delivery_id=$2").bind(f.owner).bind(source_delivery).fetch_one(pool).await?;
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let reply = Box::pin(f.repo.authorize_connected_channel_next(
        f.receiver,
        &f.corpus,
        request.operation_id,
        packet.clone(),
    ))
    .await?;
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        queue
    );
    let row: (bool,bool,i64) = sqlx::query_as("SELECT playback_closed,completion_recorded,position_ms FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(source_viewing).fetch_one(pool).await?;
    assert_eq!(
        row,
        (false, false, if personal { 600_000 } else { 120_000 })
    );
    let (finish, fact): (serde_json::Value, serde_json::Value) = sqlx::query_as("SELECT request,first_fact FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='finish'").bind(f.owner).bind(request.operation_id).fetch_one(pool).await?;
    let sealed = &finish["request"]["request"];
    if let IdentifiedObservation::PersonalChannel { request } =
        &packet.observation
    {
        assert_eq!(sealed["request"], serde_json::to_value(request)?);
        assert_eq!(
            fact["observation_command_id"],
            serde_json::json!(request.command_id)
        );
    } else if let IdentifiedObservation::FiniteChannel {
        request: checkpoint,
    } = &packet.observation
    {
        let observe: serde_json::Value = sqlx::query_scalar("SELECT request FROM channel_receipts WHERE owner_id=$1 AND command_id=$2").bind(f.owner).bind(checkpoint.command_id).fetch_one(pool).await?;
        assert_eq!(observe["command"], serde_json::to_value(checkpoint)?);
        assert!(fact["observation_command_id"].is_null());
        assert_eq!(
            sealed["expected"]["session_revision"],
            sealed["request"]["expected_session_revision"]
        );
    }
    match reply {
        ChannelStartReply::Prepare { permit, .. } => {
            assert!(
                !no_load
                    && permit.prepared.is_some()
                    && permit.execution_id != packet.source_execution_id
            );
            Box::pin(super::personal::started(
                &mut f,
                request.operation_id,
                &permit,
                packet.runtime.clone(),
            ))
            .await?;
        }
        ChannelStartReply::Facts { outcome, .. } => {
            assert!(no_load);
            assert_eq!(
                outcome,
                Some(if personal {
                    ChannelStartOutcome::Waiting
                } else {
                    ChannelStartOutcome::Exhausted
                })
            );
        }
    }
    let after = Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?;
    assert!(matches!(
        Box::pin(f.repo.authorize_connected_channel_next(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone()
        ))
        .await?,
        ChannelStartReply::Facts { .. }
    ));
    let mut changed = packet;
    changed.closed_executor.witness_id = Uuid::now_v7();
    assert!(
        Box::pin(f.repo.authorize_connected_channel_next(
            f.receiver,
            &f.corpus,
            request.operation_id,
            changed
        ))
        .await
        .is_err()
    );
    assert!(matches!(
        Box::pin(
            f.repo.connected_channel_start_facts(
                f.controller,
                request.operation_id
            )
        )
        .await?,
        ChannelStartReply::Facts { .. }
    ));
    Box::pin(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, request),
    )
    .await?;
    assert_eq!(
        Box::pin(queue_resume::return_mutation_facts(pool, &f)).await?,
        after
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_next_finite_preserves_actual_checkpoint_then_skip_first_only_and_exhausted(
    pool: PgPool,
) -> Result<()> {
    for no_load in [false, true] {
        Box::pin(next_case(&pool, false, no_load)).await?;
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_next_personal_uses_original_skip_never_completes_at_threshold_and_waits(
    pool: PgPool,
) -> Result<()> {
    for no_load in [false, true] {
        Box::pin(next_case(&pool, true, no_load)).await?;
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_next_due_queue_refuses_at_admission_and_again_after_native_closure(
    pool: PgPool,
) -> Result<()> {
    let (mut f, _, _) = Box::pin(channel_source::fixture_source(&pool)).await?;
    f.repo = f.repo.clone().with_connected_channel_next();
    f.snapshot.capabilities.actions.push(ActionKind::NextItem);
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let request = command(&f, Action::NextItem);
    Box::pin(f.repo.submit_connected_command(
        f.controller,
        &f.corpus,
        request.clone(),
    ))
    .await?;
    let mut packet = Box::pin(packet(&f, &request)).await?;
    let queued = boundary::movie(&pool, &f, 590).await?;
    Box::pin(f.repo.submit_connected_command(
        f.controller,
        &f.corpus,
        command(
            &f,
            Action::PlaySelected {
                target: StartTarget::OrdinaryMedia {
                    media_id: queued,
                    intent: OrdinaryViewingStartIntent::Resume,
                },
                placement: Placement::Next,
            },
        ),
    ))
    .await?;
    packet.expected_queue_revision = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?
        .revision;
    let before =
        Box::pin(queue_resume::return_mutation_facts(&pool, &f)).await?;
    assert!(matches!(
        Box::pin(f.repo.authorize_connected_channel_next(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone()
        ))
        .await,
        Err(CompanionError::Conflict("manual_next_queue_policy_pending"))
    ));
    assert_eq!(
        Box::pin(queue_resume::return_mutation_facts(&pool, &f)).await?,
        before
    );
    f.repo
        .fail_connected_command(
            f.receiver,
            request.operation_id,
            ReportFailure {
                execution_id: packet.source_execution_id,
                kind: FailureKind::BeforeEffect,
            },
        )
        .await?;
    let before =
        Box::pin(queue_resume::return_mutation_facts(&pool, &f)).await?;
    assert!(matches!(
        Box::pin(f.repo.submit_connected_command(
            f.controller,
            &f.corpus,
            command(&f, Action::NextItem)
        ))
        .await,
        Err(CompanionError::Conflict("manual_next_queue_policy_pending"))
    ));
    assert_eq!(
        Box::pin(queue_resume::return_mutation_facts(&pool, &f)).await?,
        before
    );
    Ok(())
}
