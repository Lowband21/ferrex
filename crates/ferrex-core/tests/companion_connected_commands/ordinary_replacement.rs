use super::recovery::{crypto, refresh_token, rotate};

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_selected_ordinary_replacement_distinct_watch_and_native_counters_keep_original_stop(
    pool: PgPool,
) -> Result<()> {
    let (f, request, quiesce) = busy(&pool).await?;
    let Some(PlaybackContext::Ordinary { binding }) =
        f.snapshot.context.as_ref()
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
                binding: binding.clone(),
                local_engine_generation: 3,
                event_sequence: 40,
                position_ms: 42_000,
                duration_ms: Some(100_000),
                terminal: OrdinaryViewingTerminal::Heartbeat,
                expected_viewing_revision: revision as u64,
            },
        )
        .await?;
    let mut packet = closed(&pool, &f, &quiesce).await?;
    let IdentifiedObservation::Ordinary { request: stopped } =
        &mut packet.stopped
    else {
        unreachable!()
    };
    stopped.local_engine_generation = 3;
    stopped.event_sequence = 41;
    let original = stopped.clone();
    let before = watch_snapshot(&pool, f.owner).await?;
    for field in 0..4 {
        let mut invalid = packet.clone();
        let IdentifiedObservation::Ordinary { request: stopped } =
            &mut invalid.stopped
        else {
            unreachable!()
        };
        match field {
            0 => stopped.expected_viewing_revision -= 1,
            1 => stopped.event_sequence = 40,
            2 => stopped.binding.delivery_id = Uuid::now_v7(),
            _ => stopped.position_ms += 1,
        }
        assert!(
            f.repo
                .authorize_connected_ordinary_replacement(
                    f.receiver,
                    &f.corpus,
                    request.operation_id,
                    invalid
                )
                .await
                .is_err()
        );
        assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    }
    let reply = f
        .repo
        .authorize_connected_ordinary_replacement(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        )
        .await?;
    let OrdinaryReplacementReply::Prepare { permit, .. } = reply else {
        unreachable!()
    };
    let saved: serde_json::Value = sqlx::query_scalar("SELECT request#>'{request,request}' FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='finish'")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(saved, serde_json::to_value(original)?);
    let Some(PreparedPlayback::Ordinary {
        binding,
        initial_viewing_revision,
        ..
    }) = &permit.prepared
    else {
        unreachable!()
    };
    let mut snapshot = packet.runtime.clone();
    snapshot.sequence += 1;
    snapshot.context = Some(PlaybackContext::Ordinary {
        binding: binding.clone(),
    });
    snapshot.state = RuntimeState::Playing;
    snapshot.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 12_345,
        duration_ms: Some(200_000),
    });
    let progress = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        binding: binding.clone(),
        local_engine_generation: 5,
        event_sequence: 10,
        position_ms: 12_345,
        duration_ms: Some(200_000),
        terminal: OrdinaryViewingTerminal::Heartbeat,
        expected_viewing_revision: *initial_viewing_revision,
    };
    let observed = f
        .repo
        .observe_connected_command(
            f.receiver,
            &f.corpus,
            request.operation_id,
            ObservedCommand {
                execution_id: permit.execution_id,
                effect: ObservedEffect::Started {
                    context: snapshot.context.clone().unwrap(),
                    first_position: snapshot.position.clone(),
                },
                snapshot,
                progress: Some(IdentifiedObservation::Ordinary {
                    request: progress.clone(),
                }),
            },
        )
        .await?;
    assert_eq!(observed.execution, Execution::Observed);
    let committed = watch_snapshot(&pool, f.owner).await?;
    PostgresWatchStatusRepository::new(pool.clone())
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            binding.device_id,
            binding.viewing_id,
            &progress,
        )
        .await?;
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    Ok(())
}
use super::*;

pub(super) async fn busy(
    pool: &PgPool,
) -> Result<(Fixture, SubmitCommand, ExecutionPermit)> {
    let mut f = fixture(pool).await?;
    f.repo = f.repo.clone().with_connected_ordinary_replacements();
    f.snapshot
        .capabilities
        .actions
        .push(ActionKind::PlaySelected);
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::OrdinaryMedia {
                media_id: f.snapshot.context.as_ref().unwrap().media_id(),
                intent: OrdinaryViewingStartIntent::Resume,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let permit = authorize(&f, &request).await?;
    assert!(permit.prepared.is_none());
    assert_eq!(permit.expected, f.snapshot.expected());
    Ok((f, request, permit))
}

pub(super) async fn closed(
    pool: &PgPool,
    f: &Fixture,
    quiesce: &ExecutionPermit,
) -> Result<AuthorizeOrdinaryReplacement> {
    let Some(PlaybackContext::Ordinary { binding }) =
        f.snapshot.context.clone()
    else {
        unreachable!()
    };
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(binding.viewing_id).fetch_one(pool).await?;
    let position = ConfirmedPosition {
        event_sequence: 2,
        position_ms: 45_000,
        duration_ms: Some(200_000),
    };
    let mut source = f.snapshot.clone();
    source.sequence += 1;
    source.state = RuntimeState::Paused;
    source.position = Some(position.clone());
    let mut runtime = source.clone();
    runtime.sequence += 1;
    runtime.fence.local_generation += 1;
    runtime.context = None;
    runtime.position = None;
    runtime.state = RuntimeState::Idle;
    runtime.audio_tracks.clear();
    runtime.subtitle_tracks.clear();
    runtime.selected_audio = None;
    runtime.selected_subtitle = None;
    Ok(AuthorizeOrdinaryReplacement {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        source_execution_id: quiesce.execution_id,
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 1,
            drained_through: 1,
        },
        source_snapshot: source,
        runtime,
        stopped: IdentifiedObservation::Ordinary {
            request: OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                binding,
                local_engine_generation: f.snapshot.fence.local_generation,
                event_sequence: position.event_sequence,
                position_ms: position.position_ms,
                duration_ms: position.duration_ms,
                terminal: OrdinaryViewingTerminal::Stop,
                expected_viewing_revision: revision as u64,
            },
        },
    })
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_selected_ordinary_replacement_joins_normal_first_stop_and_starts_once(
    pool: PgPool,
) -> Result<()> {
    let (f, request, quiesce) = busy(&pool).await?;
    let packet = closed(&pool, &f, &quiesce).await?;
    let IdentifiedObservation::Ordinary { request: stopped } = &packet.stopped
    else {
        unreachable!()
    };
    PostgresWatchStatusRepository::new(pool.clone())
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            stopped.binding.device_id,
            stopped.binding.viewing_id,
            stopped,
        )
        .await?;
    let reply = f
        .repo
        .authorize_connected_ordinary_replacement(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        )
        .await?;
    let OrdinaryReplacementReply::Prepare { receipt, permit } = reply else {
        unreachable!()
    };
    assert_eq!(receipt.execution, Execution::Authorized);
    assert_ne!(permit.execution_id, quiesce.execution_id);
    assert_eq!(permit.expected, packet.runtime.expected());
    let Some(PreparedPlayback::Ordinary {
        binding,
        resume_position_ms,
        ..
    }) = &permit.prepared
    else {
        unreachable!()
    };
    assert_ne!(binding.viewing_id, stopped.binding.viewing_id);
    assert_eq!(*resume_position_ms, 45_000);
    let stop_receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM watch_command_receipts WHERE owner_id=$1 AND command_id=$2",
    )
    .bind(f.owner)
    .bind(stopped.command_id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(stop_receipts, 1);
    let source: (i64, bool) = sqlx::query_as("SELECT revision,playback_closed FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(stopped.binding.viewing_id).fetch_one(&pool).await?;
    assert_eq!(source, (stopped.expected_viewing_revision as i64 + 1, true));
    let phases: i64 = sqlx::query_scalar("SELECT count(*) FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND first_fact IS NOT NULL")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(phases, 2);
    let committed = watch_snapshot(&pool, f.owner).await?;
    assert_eq!(
        f.repo
            .authorize_connected_ordinary_replacement(
                f.receiver,
                &f.corpus,
                request.operation_id,
                packet.clone()
            )
            .await?,
        OrdinaryReplacementReply::Facts {
            receipt: receipt.clone(),
            target_failed_before_effect: None,
        }
    );
    let mut changed = packet.clone();
    changed.closed_executor.witness_id = Uuid::now_v7();
    assert!(
        f.repo
            .authorize_connected_ordinary_replacement(
                f.receiver,
                &f.corpus,
                request.operation_id,
                changed
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    assert_eq!(
        f.repo
            .connected_command_receipt(f.controller, request.operation_id)
            .await?
            .execution,
        Execution::Authorized
    );
    let mut started = packet.runtime.clone();
    started.sequence += 1;
    started.context = Some(PlaybackContext::Ordinary {
        binding: binding.clone(),
    });
    started.state = RuntimeState::Playing;
    let report = ObservedCommand {
        execution_id: permit.execution_id,
        progress: None,
        effect: ObservedEffect::Started {
            context: started.context.clone().unwrap(),
            first_position: None,
        },
        snapshot: started,
    };
    let settled = f
        .repo
        .observe_connected_command(
            f.receiver,
            &f.corpus,
            request.operation_id,
            report,
        )
        .await?;
    assert_eq!(settled.execution, Execution::Observed);
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_selected_ordinary_replacement_requires_positive_closure_and_rolls_back_both_hooks(
    pool: PgPool,
) -> Result<()> {
    let (f, request, quiesce) = busy(&pool).await?;
    let packet = closed(&pool, &f, &quiesce).await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    for bad in 0..5 {
        let mut invalid = packet.clone();
        match bad {
            0 => invalid.closed_executor.drained_through = 0,
            1 => invalid.source_snapshot.state = RuntimeState::Playing,
            2 => {
                let IdentifiedObservation::Ordinary { request: stopped } =
                    &mut invalid.stopped
                else {
                    unreachable!()
                };
                stopped.terminal = OrdinaryViewingTerminal::Heartbeat;
            }
            3 => {
                invalid.runtime.fence.local_generation =
                    f.snapshot.fence.local_generation
            }
            _ => invalid.source_execution_id = Uuid::now_v7(),
        }
        assert!(
            f.repo
                .authorize_connected_ordinary_replacement(
                    f.receiver,
                    &f.corpus,
                    request.operation_id,
                    invalid
                )
                .await
                .is_err()
        );
        assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    }
    sqlx::raw_sql("CREATE FUNCTION connected_test_abort_replacement() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='authorized' AND NEW.document ? 'replacement' THEN RAISE EXCEPTION 'fixture replacement save failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER connected_test_abort_replacement BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION connected_test_abort_replacement();")
        .execute(&pool).await?;
    assert!(
        f.repo
            .authorize_connected_ordinary_replacement(
                f.receiver,
                &f.corpus,
                request.operation_id,
                packet.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let phases: i64 = sqlx::query_scalar("SELECT count(*) FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(phases, 0);
    let facts = f
        .repo
        .connected_command_receipt(f.controller, request.operation_id)
        .await?;
    assert_eq!(facts.execution_id, Some(quiesce.execution_id));
    assert_eq!(
        f.repo
            .read_connected_state(f.controller, f.grant.grant_id)
            .await?
            .unwrap()
            .fence,
        f.snapshot.fence
    );
    sqlx::query("DROP TRIGGER connected_test_abort_replacement ON companion_connected_operations").execute(&pool).await?;
    let OrdinaryReplacementReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_ordinary_replacement(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    f.repo
        .fail_connected_command(
            f.receiver,
            request.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::Unknown,
            },
        )
        .await?;
    let failed = f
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
    assert_eq!(failed.execution, Execution::Unknown);
    assert_eq!(
        failed.reason.as_deref(),
        Some("replacement_source_closed_load_failed_before_effect")
    );
    assert_eq!(
        f.repo
            .fail_connected_command(
                f.receiver,
                request.operation_id,
                ReportFailure {
                    execution_id: permit.execution_id,
                    kind: FailureKind::Unknown,
                }
            )
            .await?,
        failed
    );
    let target_fact = ReplacementTargetBeforeEffect {
        execution_id: permit.execution_id,
        expected: packet.runtime.fence.clone(),
    };
    let read_facts = f
        .repo
        .authorize_connected_ordinary_replacement(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        )
        .await?;
    assert!(
        matches!(read_facts, OrdinaryReplacementReply::Facts { target_failed_before_effect: Some(ref fact), .. } if fact == &target_fact)
    );
    let persisted: serde_json::Value = sqlx::query_scalar("SELECT document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(
        persisted["replacement_target_before_effect"],
        serde_json::to_value(&target_fact)?
    );
    let before_contradiction = watch_snapshot(&pool, f.owner).await?;
    let before_status: (i64, serde_json::Value) = sqlx::query_as("SELECT sequence,snapshot FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    let Some(PreparedPlayback::Ordinary {
        binding,
        initial_viewing_revision,
        ..
    }) = &permit.prepared
    else {
        unreachable!()
    };
    let position = ConfirmedPosition {
        event_sequence: 1,
        position_ms: 1_234,
        duration_ms: Some(200_000),
    };
    let mut started = packet.runtime.clone();
    started.sequence += 1;
    started.context = Some(PlaybackContext::Ordinary {
        binding: binding.clone(),
    });
    started.state = RuntimeState::Playing;
    started.position = Some(position.clone());
    let contradicting = ObservedCommand {
        execution_id: permit.execution_id,
        effect: ObservedEffect::Started {
            context: started.context.clone().unwrap(),
            first_position: Some(position.clone()),
        },
        snapshot: started,
        progress: Some(IdentifiedObservation::Ordinary {
            request: OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                binding: binding.clone(),
                local_engine_generation: packet.runtime.fence.local_generation,
                event_sequence: position.event_sequence,
                position_ms: position.position_ms,
                duration_ms: position.duration_ms,
                terminal: OrdinaryViewingTerminal::Heartbeat,
                expected_viewing_revision: *initial_viewing_revision,
            },
        }),
    };
    assert!(
        f.repo
            .observe_connected_command(
                f.receiver,
                &f.corpus,
                request.operation_id,
                contradicting
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before_contradiction);
    let unchanged: serde_json::Value = sqlx::query_scalar("SELECT document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(unchanged, persisted);
    let after_status: (i64, serde_json::Value) = sqlx::query_as("SELECT sequence,snapshot FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    assert_eq!(after_status, before_status);
    f.repo
        .local_supersession(
            f.receiver,
            f.incarnation,
            LocalSupersession {
                expected_control_epoch: 0,
                local_sequence: 1,
            },
        )
        .await?;
    let locally_retired = f
        .repo
        .authorize_connected_ordinary_replacement(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet,
        )
        .await?;
    assert!(
        matches!(locally_retired, OrdinaryReplacementReply::Facts { receipt, target_failed_before_effect: Some(fact) }
        if receipt.execution == Execution::Superseded
            && receipt.reason.as_deref() == Some("authority_or_local_control_effect_unknown") && fact == target_fact)
    );
    let c = crypto()?;
    let token = refresh_token(&pool, &c, f.receiver).await?;
    let renewed = rotate(&pool, c, &token).await?;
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
            dispatch_barrier: 0,
            drained_through: 0,
        },
    };
    let retired = f
        .repo
        .retire_connected_receiver_command(
            renewed,
            &f.corpus,
            request.operation_id,
            retirement.clone(),
        )
        .await?;
    assert_eq!(retired.receipt.execution, Execution::Superseded);
    assert_eq!(
        retired.receipt.reason.as_deref(),
        Some("retired_authority_effect_unknown")
    );
    assert!(retired.effect_unknown);
    assert_eq!(
        retired.target_failed_before_effect,
        Some(target_fact.clone())
    );
    let recovered = f
        .repo
        .recover_connected_command(
            renewed,
            &f.corpus,
            request.operation_id,
            RecoverCommand {
                original_auth_session_id: f.receiver.auth_session_id,
            },
        )
        .await?;
    assert!(recovered.effect_unknown);
    assert_eq!(recovered.target_failed_before_effect, Some(target_fact));
    assert_eq!(
        f.repo
            .retire_connected_receiver_command(
                renewed,
                &f.corpus,
                request.operation_id,
                retirement
            )
            .await?,
        retired
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before_contradiction);
    Ok(())
}
