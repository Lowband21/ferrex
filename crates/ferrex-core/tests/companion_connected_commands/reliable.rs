//! Actual account/domain transactions: identity, readiness, cold authority and
//! linked compensation. All accounts and media metadata are disposable fixtures.
use super::*;
use transfer::Pair;

async fn executor(
    f: &Fixture,
    actor: CompanionActor,
    incarnation: Uuid,
) -> Result<Uuid> {
    let id = Uuid::now_v7();
    f.repo
        .register_connected_executor(
            actor,
            incarnation,
            RegisterReceiverExecutor {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                executor_instance_id: id,
                reliable_transfer_version: 2,
                passive_quiescence_version: None,
            },
        )
        .await?;
    Ok(id)
}
async fn intent(f: &Fixture, pair: &Pair) -> Result<SubmitReliableTransfer> {
    executor(f, f.receiver, f.incarnation).await?;
    executor(f, pair.actor, pair.incarnation).await?;
    let source = f
        .repo
        .connected_playback_session(f.controller, &f.corpus, f.grant.grant_id)
        .await?
        .unwrap();
    let mut transfer = transfer::transfer_request(f, pair).await?;
    transfer.version = 2;
    Ok(SubmitReliableTransfer {
        transfer,
        source_session: PlaybackSessionFence {
            id: source.id,
            ownership_revision: source.ownership_revision,
        },
        desired_state: f.snapshot.state,
        track_preferences: SemanticTrackPreferences::from_snapshot(&f.snapshot),
        automatic_source_resume: true,
        replacement: None,
    })
}
fn empty_after(snapshot: &ReceiverSnapshot) -> ReceiverSnapshot {
    let mut empty = snapshot.clone();
    empty.fence.local_generation += 1;
    empty.sequence += 1;
    empty.context = None;
    empty.state = RuntimeState::Idle;
    empty.position = None;
    empty
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_move_requires_preflight_readiness_and_preserves_paused_session_semantics(
    pool: PgPool,
) -> Result<()> {
    move_journey(pool, false).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_stamped_destination_completion_uses_native_order_after_live_updates(
    pool: PgPool,
) -> Result<()> {
    move_journey(pool, true).await
}

async fn move_journey(pool: PgPool, stamped: bool) -> Result<()> {
    let mut f = fixture(&pool).await?;
    if stamped {
        f.snapshot.native_observation_revision = Some(10);
    }
    f.snapshot.sequence += 1;
    f.snapshot.state = RuntimeState::Paused;
    let pair = transfer::pair(&mut f).await?;
    let intent = intent(&f, &pair).await?;
    let initial = intent.source_session.clone();
    let receipt = f
        .repo
        .submit_reliable_transfer(f.controller, &f.corpus, intent.clone())
        .await?;
    assert_eq!(receipt.state, TransferState::Accepted);
    assert_eq!(
        receipt.reliable.as_ref().unwrap().desired_state,
        RuntimeState::Paused
    );
    assert_eq!(
        f.repo
            .submit_reliable_transfer(f.controller, &f.corpus, intent.clone())
            .await?,
        receipt
    );
    assert!(
        f.repo
            .submit_connected_transfer(
                f.controller,
                &f.corpus,
                intent.transfer.clone()
            )
            .await
            .is_err()
    );
    transfer::delivered(&f, &pair, &intent.transfer).await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .authorize_connected_transfer_source(
                f.receiver,
                &f.corpus,
                receipt.operation_id,
                AuthorizeTransferSource {
                    request_id: Uuid::now_v7(),
                    issued_at: Utc::now(),
                    snapshot: f.snapshot.clone()
                }
            )
            .await,
        Err(CompanionError::PlaybackBlocked {
            code: "destination_readiness_required",
            ..
        })
    ));
    assert!(
        f.repo
            .connected_transfer_preflight(
                f.receiver,
                &f.corpus,
                receipt.operation_id
            )
            .await
            .is_err()
    );
    let descriptor = f
        .repo
        .connected_transfer_preflight(
            pair.actor,
            &f.corpus,
            receipt.operation_id,
        )
        .await?;
    assert_eq!(
        descriptor.media_id,
        f.snapshot.context.as_ref().unwrap().media_id()
    );
    assert_eq!(
        descriptor.ticket_path,
        format!("/api/v1/stream/{}/ticket", descriptor.file_id)
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .connected_transfer_preflight(
                pair.actor,
                &f.corpus,
                receipt.operation_id
            )
            .await?,
        descriptor
    );
    let (_, _, preparation, permit) =
        transfer::authorize_submitted_pair(&pool, &f, &pair, intent.transfer)
            .await?;
    let facts = permit.reliable.as_ref().unwrap();
    assert_eq!(facts.session.id, initial.id);
    assert_eq!(
        facts.session.ownership_revision,
        initial.ownership_revision + 1
    );
    assert_eq!(facts.session.owner_client_device_id, pair.client);
    assert_eq!(
        facts.track_preferences.audio_language.as_deref(),
        Some("en")
    );
    let mut current_runtime = preparation.runtime.clone();
    let idle = if stamped {
        consolidation::publish_live_volume_changes(
            &f,
            pair.actor,
            pair.incarnation,
            &mut current_runtime,
            5,
        )
        .await?;
        consolidation::live_state(&current_runtime, 6)
    } else {
        ferrex_core::api::types::companion::live::PlaybackState::idle(
            1,
            preparation.runtime.fence.local_generation,
        )
    };
    let projected = f
        .repo
        .project_live_playback_state(pair.actor, pair.incarnation, idle)
        .await?;
    let fence = PlaybackSessionFence {
        id: facts.session.id,
        ownership_revision: facts.session.ownership_revision,
    };
    assert_eq!(projected.session, Some(fence.clone()));
    f.repo
        .admit_live_playback_control(
            f.controller,
            pair.client,
            pair.incarnation,
            Some(fence),
            0,
            &ferrex_core::api::types::companion::live::Control::Stop,
        )
        .await?;
    let mut observed = preparation.runtime;
    observed.sequence += 1;
    observed.context = Some(permit.prepared.context());
    observed.state = RuntimeState::Playing;
    if stamped {
        observed.native_observation_revision = current_runtime
            .native_observation_revision
            .map(|revision| revision + 1);
        observed.volume = current_runtime.volume;
        let current = f
            .repo
            .own_connected_session_projection(
                pair.actor,
                &f.corpus,
                pair.incarnation,
            )
            .await?;
        assert!(observed.sequence < current.observation.sequence);
    }
    let report = |snapshot: ReceiverSnapshot| ObservedCommand {
        execution_id: permit.execution_id,
        progress: None,
        effect: ObservedEffect::Started {
            context: permit.prepared.context(),
            first_position: snapshot.position.clone(),
        },
        snapshot,
    };
    assert!(
        f.repo
            .observe_connected_transfer_destination(
                pair.actor,
                &f.corpus,
                receipt.operation_id,
                report(observed.clone())
            )
            .await
            .is_err()
    );
    observed.state = RuntimeState::Paused;
    let started = f
        .repo
        .observe_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            receipt.operation_id,
            report(observed),
        )
        .await?;
    assert_eq!(started.state, TransferState::DestinationStarted);
    let selected = f
        .repo
        .connected_playback_session(
            f.controller,
            &f.corpus,
            pair.grant.grant_id,
        )
        .await?
        .unwrap();
    assert_eq!(selected.id, initial.id);
    assert_eq!(selected.ownership_revision, initial.ownership_revision + 1);
    let live = f
        .repo
        .connected_live_playback_states(
            f.controller,
            &f.corpus,
            &[Uuid::new_v4(), pair.incarnation],
        )
        .await?;
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].1.session.as_ref().unwrap().id, selected.id);
    assert_eq!(
        live[0].1.session.as_ref().unwrap().ownership_revision,
        selected.ownership_revision
    );
    assert_eq!(live[0].1.state, RuntimeState::Paused);
    assert_eq!(live[0].1.context, Some(selected.context));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_positive_no_load_compensates_with_new_execution_and_exact_idempotence(
    pool: PgPool,
) -> Result<()> {
    compensation_journey(pool, false).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_stamped_compensation_survives_live_canonical_cursor_advance(
    pool: PgPool,
) -> Result<()> {
    compensation_journey(pool, true).await
}

async fn compensation_journey(pool: PgPool, stamped: bool) -> Result<()> {
    let mut f = fixture(&pool).await?;
    if stamped {
        f.snapshot.native_observation_revision = Some(10);
    }
    let pair = transfer::pair(&mut f).await?;
    if stamped {
        let mut native = f.snapshot.clone();
        consolidation::publish_live_volume_changes(
            &f,
            f.receiver,
            f.incarnation,
            &mut native,
            5,
        )
        .await?;
        f.snapshot = native;
    }
    let intent = intent(&f, &pair).await?;
    f.repo
        .submit_reliable_transfer(f.controller, &f.corpus, intent.clone())
        .await?;
    let (_, source, _, destination) = transfer::authorize_submitted_pair(
        &pool,
        &f,
        &pair,
        intent.transfer.clone(),
    )
    .await?;
    let failed = f
        .repo
        .fail_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            intent.transfer.operation_id,
            ReportFailure {
                execution_id: destination.execution_id,
                kind: FailureKind::BeforeEffect,
            },
        )
        .await?;
    let request = RestoreTransferSource {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        expected_sequence: failed.sequence,
        runtime: empty_after(&source.snapshot),
    };
    let TransferSourceReturnReply::Prepare { receipt, permit } = f
        .repo
        .restore_connected_transfer_source(
            f.receiver,
            &f.corpus,
            intent.transfer.operation_id,
            request.clone(),
        )
        .await?
    else {
        panic!("new compensation")
    };
    assert_ne!(permit.execution_id, destination.execution_id);
    assert_ne!(permit.execution_id, source.execution_id);
    assert_eq!(permit.reliable.session.id, intent.source_session.id);
    assert_eq!(permit.reliable.session.ownership_revision, 3);
    assert_eq!(
        permit.reliable.session.owner_client_device_id,
        f.snapshot
            .context
            .as_ref()
            .and_then(|c| match c {
                PlaybackContext::Ordinary { binding } =>
                    Some(binding.device_id),
                _ => None,
            })
            .unwrap()
    );
    assert_eq!(
        f.repo
            .restore_connected_transfer_source(
                f.receiver,
                &f.corpus,
                intent.transfer.operation_id,
                request.clone()
            )
            .await?,
        TransferSourceReturnReply::Facts {
            receipt: receipt.clone()
        }
    );
    let mut stale = request.clone();
    stale.request_id = Uuid::now_v7();
    stale.issued_at = Utc::now();
    assert!(
        f.repo
            .restore_connected_transfer_source(
                f.receiver,
                &f.corpus,
                intent.transfer.operation_id,
                stale
            )
            .await
            .is_err()
    );
    let mut snapshot = request.runtime;
    snapshot.sequence += 1;
    snapshot.context = Some(permit.prepared.context());
    snapshot.state = RuntimeState::Playing;
    snapshot.native_observation_revision = snapshot
        .native_observation_revision
        .map(|revision| revision + 1);
    if stamped {
        let current = f
            .repo
            .own_connected_session_projection(
                f.receiver,
                &f.corpus,
                f.incarnation,
            )
            .await?;
        assert!(snapshot.sequence < current.observation.sequence);
    }
    let report = ObservedCommand {
        execution_id: permit.execution_id,
        progress: None,
        effect: ObservedEffect::Started {
            context: permit.prepared.context(),
            first_position: None,
        },
        snapshot,
    };
    if stamped {
        let mut stale_native = report.clone();
        stale_native.snapshot.native_observation_revision = Some(1);
        stale_native.snapshot.sequence = 100_000;
        assert!(
            f.repo
                .observe_connected_transfer_source_return(
                    f.receiver,
                    &f.corpus,
                    intent.transfer.operation_id,
                    stale_native
                )
                .await
                .is_err(),
            "an unrelated transport counter cannot make a pre-permit native observation current"
        );
    }
    let observed = f
        .repo
        .observe_connected_transfer_source_return(
            f.receiver,
            &f.corpus,
            intent.transfer.operation_id,
            report.clone(),
        )
        .await?;
    assert_eq!(
        observed
            .reliable
            .as_ref()
            .unwrap()
            .compensation
            .as_ref()
            .unwrap()
            .state,
        CompensationState::Observed
    );
    assert_eq!(
        f.repo
            .observe_connected_transfer_source_return(
                f.receiver,
                &f.corpus,
                intent.transfer.operation_id,
                report
            )
            .await?,
        observed
    );
    let active: i64 = sqlx::query_scalar("SELECT count(*) FROM companion_connected_operations WHERE owner_id=$1 AND execution IN ('pending','authorized','unknown')").bind(f.owner).fetch_one(&pool).await?;
    assert_eq!(active, 0);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_unknown_destination_refuses_automatic_duplicate_and_live_stale_owner(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = transfer::pair(&mut f).await?;
    let intent = intent(&f, &pair).await?;
    f.repo
        .admit_live_playback_control(
            f.controller,
            f.snapshot
                .context
                .as_ref()
                .and_then(|c| match c {
                    PlaybackContext::Ordinary { binding } => {
                        Some(binding.device_id)
                    }
                    _ => None,
                })
                .unwrap(),
            f.incarnation,
            Some(intent.source_session.clone()),
            0,
            &ferrex_core::api::types::companion::live::Control::Pause,
        )
        .await?;
    f.repo
        .submit_reliable_transfer(f.controller, &f.corpus, intent.clone())
        .await?;
    let (_, source, _, destination) = transfer::authorize_submitted_pair(
        &pool,
        &f,
        &pair,
        intent.transfer.clone(),
    )
    .await?;
    let unknown = f
        .repo
        .fail_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            intent.transfer.operation_id,
            ReportFailure {
                execution_id: destination.execution_id,
                kind: FailureKind::Unknown,
            },
        )
        .await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    let request = RestoreTransferSource {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        expected_sequence: unknown.sequence,
        runtime: empty_after(&source.snapshot),
    };
    assert!(matches!(
        f.repo
            .restore_connected_transfer_source(
                f.receiver,
                &f.corpus,
                intent.transfer.operation_id,
                request
            )
            .await,
        Err(CompanionError::PlaybackBlocked {
            code: "destination_closure_required",
            ..
        })
    ));
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let client = source
        .snapshot
        .context
        .as_ref()
        .and_then(|c| match c {
            PlaybackContext::Ordinary { binding } => Some(binding.device_id),
            _ => None,
        })
        .unwrap();
    assert!(
        f.repo
            .admit_live_playback_control(
                f.controller,
                client,
                f.incarnation,
                Some(intent.source_session),
                0,
                &ferrex_core::api::types::companion::live::Control::Play
            )
            .await
            .is_err()
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_cold_closure_retires_legacy_unknown_without_erasing_effect_history(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = transfer::pair(&mut f).await?;
    let request = transfer::transfer_request(&f, &pair).await?;
    f.repo
        .submit_connected_transfer(f.controller, &f.corpus, request.clone())
        .await?;
    transfer::delivered(&f, &pair, &request).await?;
    let TransferReply::Quiesce { permit, .. } = f
        .repo
        .authorize_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            AuthorizeTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                snapshot: f.snapshot.clone(),
            },
        )
        .await?
    else {
        panic!("source")
    };
    f.repo
        .fail_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::Unknown,
            },
        )
        .await?;
    let previous = f.snapshot.fence.clone();
    let old_incarnation = f.incarnation;
    selected_start::restart_idle_receiver(&mut f).await?;
    let instance = executor(&f, f.receiver, f.incarnation).await?;
    let media = request.source.expected.context.as_ref().unwrap().media_id();
    let play = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::OrdinaryMedia {
                media_id: media,
                intent: OrdinaryViewingStartIntent::Resume,
            },
            placement: Placement::Now,
        },
    );
    assert!(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, play.clone())
            .await
            .is_err()
    );
    let close = ClosePreviousExecutor {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        previous_incarnation: old_incarnation,
        expected: previous,
        executor_instance_id: instance,
        proof: ExecutorClosureProof::ExclusiveProcessLock {
            witness_id: Uuid::now_v7(),
            exclusive_lock_id: Uuid::now_v7(),
            terminated_executor_instance_id: None,
        },
    };
    let before = selected_start::retained_watch_facts(&pool, f.owner).await?;
    let facts = f
        .repo
        .close_previous_connected_executor(
            f.receiver,
            f.incarnation,
            close.clone(),
        )
        .await?;
    assert!(
        facts.authority_retired
            && facts.effect_unknown
            && facts.requires_fresh_selection
    );
    assert_eq!(
        f.repo
            .close_previous_connected_executor(f.receiver, f.incarnation, close)
            .await?,
        facts
    );
    assert_eq!(
        selected_start::retained_watch_facts(&pool, f.owner).await?,
        before
    );
    let historical = f
        .repo
        .connected_transfer_receipt(
            f.controller,
            &f.corpus,
            request.operation_id,
        )
        .await?;
    assert_eq!(historical.source_execution_id, Some(permit.execution_id));
    assert!(historical.source_failed_before_effect.is_none());
    assert!(historical.observed.is_none());
    // Reproduce a historical outcome index refresh independently of positive
    // closure. Current admission/status must still agree that authority retired.
    sqlx::query("UPDATE companion_connected_operations SET execution='unknown' WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).execute(&pool).await?;
    let retained: String = sqlx::query_scalar("SELECT execution FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(retained, "unknown");
    let active: i64 = sqlx::query_scalar("SELECT count(*) FROM companion_active_execution_claims WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(old_incarnation).fetch_one(&pool).await?;
    assert_eq!(
        active, 0,
        "retained effect uncertainty is not execution authority"
    );
    let current = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert!(current.blocker.is_none());
    f.repo
        .submit_connected_command(f.controller, &f.corpus, play)
        .await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_destination_closure_does_not_release_an_unknown_source(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let mut pair = transfer::pair(&mut f).await?;
    let request = transfer::transfer_request(&f, &pair).await?;
    f.repo
        .submit_connected_transfer(f.controller, &f.corpus, request.clone())
        .await?;
    transfer::delivered(&f, &pair, &request).await?;
    let TransferReply::Quiesce { permit, .. } = f
        .repo
        .authorize_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            AuthorizeTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                snapshot: f.snapshot.clone(),
            },
        )
        .await?
    else {
        panic!("source")
    };
    f.repo
        .fail_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::Unknown,
            },
        )
        .await?;
    let previous = pair.snapshot.fence.clone();
    let target = f
        .repo
        .register(
            pair.actor,
            RegisterReceiver {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                expected_incarnation: Some(pair.incarnation),
                platform: ReceiverPlatform::Iced,
                protocol_version: 1,
                supported_actions: vec![],
            },
        )
        .await?;
    let old_incarnation = pair.incarnation;
    pair.incarnation = target.incarnation;
    pair.snapshot.fence.incarnation = target.incarnation;
    f.repo
        .publish_connected_state(
            pair.actor,
            pair.incarnation,
            pair.snapshot.clone(),
        )
        .await?;
    let instance = executor(&f, pair.actor, pair.incarnation).await?;
    f.repo
        .close_previous_connected_executor(
            pair.actor,
            pair.incarnation,
            ClosePreviousExecutor {
                version: 1,
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                previous_incarnation: old_incarnation,
                expected: previous,
                executor_instance_id: instance,
                proof: ExecutorClosureProof::ExclusiveProcessLock {
                    witness_id: Uuid::now_v7(),
                    exclusive_lock_id: Uuid::now_v7(),
                    terminated_executor_instance_id: None,
                },
            },
        )
        .await?;
    let source_execution: String = sqlx::query_scalar("SELECT execution FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(source_execution, "unknown");
    selected_start::restart_idle_receiver(&mut f).await?;
    let play = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::OrdinaryMedia {
                media_id: request
                    .source
                    .expected
                    .context
                    .as_ref()
                    .unwrap()
                    .media_id(),
                intent: OrdinaryViewingStartIntent::Resume,
            },
            placement: Placement::Now,
        },
    );
    assert!(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, play)
            .await
            .is_err()
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_passive_incarnation_cannot_adopt_session_and_historical_session_cannot_control_replacement(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = transfer::pair(&mut f).await?;
    let intent = intent(&f, &pair).await?;
    let source = f.snapshot.clone();
    let client = match source.context.as_ref().unwrap() {
        PlaybackContext::Ordinary { binding } => binding.device_id,
        _ => unreachable!(),
    };
    // A dormant historical session on the same device/incarnation is never the
    // live target merely because its owner fields still match.
    let fake = Uuid::now_v7();
    sqlx::query("INSERT INTO companion_playback_sessions(owner_id,id,identity_key,owner_client_device_id,owner_incarnation,ownership_revision,context,queue_revision) VALUES($1,$2,$3,$4,$5,1,$6,1)")
        .bind(f.owner).bind(fake).bind(format!("historical:{fake}")).bind(client).bind(f.incarnation)
        .bind(serde_json::to_value(source.context.as_ref().unwrap())?).execute(&pool).await?;
    assert!(
        f.repo
            .admit_live_playback_control(
                f.controller,
                client,
                f.incarnation,
                Some(PlaybackSessionFence {
                    id: fake,
                    ownership_revision: 1
                }),
                0,
                &ferrex_core::api::types::companion::live::Control::Pause
            )
            .await
            .is_err()
    );
    selected_start::restart_idle_receiver(&mut f).await?;
    let mut publication =
        ferrex_core::api::types::companion::live::PlaybackState::idle(1, 1);
    publication.state = RuntimeState::Playing;
    publication.context = source.context;
    publication.capabilities = source.capabilities;
    // Even a domain-valid binding on the same stable device does not prove the
    // prior process is dead. No closure witness has been provided here.
    assert!(matches!(
        f.repo
            .project_live_playback_state(f.receiver, f.incarnation, publication)
            .await,
        Err(CompanionError::Conflict(
            "previous_executor_closure_required"
        ))
    ));
    let owner_incarnation: Uuid = sqlx::query_scalar("SELECT owner_incarnation FROM companion_playback_sessions WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(intent.source_session.id).fetch_one(&pool).await?;
    assert_eq!(owner_incarnation, source.fence.incarnation);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_busy_replacement_requires_exact_consent_and_parks_displaced_facts(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let mut pair = transfer::pair(&mut f).await?;
    let media = f.snapshot.context.as_ref().unwrap().media_id();
    let binding = PostgresWatchStatusRepository::new(pool.clone())
        .begin_ordinary_viewing_authorized(
            &f.corpus,
            pair.client,
            &BeginOrdinaryViewingRequest {
                command_id: Uuid::now_v7(),
                media_id: media,
                intent: OrdinaryViewingStartIntent::Resume,
                resume_viewing_id: None,
            },
        )
        .await?;
    pair.snapshot.sequence += 1;
    pair.snapshot.fence.local_generation += 1;
    pair.snapshot.context = Some(PlaybackContext::Ordinary {
        binding: binding.clone(),
    });
    pair.snapshot.state = RuntimeState::Playing;
    pair.snapshot.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 17_000,
        duration_ms: Some(100_000),
    });
    f.repo
        .publish_connected_state(
            pair.actor,
            pair.incarnation,
            pair.snapshot.clone(),
        )
        .await?;
    let mut intent = intent(&f, &pair).await?;
    assert!(
        f.repo
            .submit_reliable_transfer(f.controller, &f.corpus, intent.clone())
            .await
            .is_err()
    );
    let displaced = f
        .repo
        .connected_playback_session(
            f.controller,
            &f.corpus,
            pair.grant.grant_id,
        )
        .await?
        .unwrap();
    intent.replacement = Some(ReplacePlaybackConsent {
        session: PlaybackSessionFence {
            id: displaced.id,
            ownership_revision: displaced.ownership_revision + 1,
        },
        expected: pair.snapshot.expected(),
        expected_queue_revision: intent
            .transfer
            .destination
            .expected_queue_revision,
    });
    assert!(
        f.repo
            .submit_reliable_transfer(f.controller, &f.corpus, intent.clone())
            .await
            .is_err()
    );
    intent
        .replacement
        .as_mut()
        .unwrap()
        .session
        .ownership_revision = displaced.ownership_revision;
    let accepted = f
        .repo
        .submit_reliable_transfer(f.controller, &f.corpus, intent.clone())
        .await?;
    transfer::delivered(&f, &pair, &intent.transfer).await?;
    let preflight = f
        .repo
        .connected_transfer_preflight(
            pair.actor,
            &f.corpus,
            accepted.operation_id,
        )
        .await?;
    let mut paused = pair.snapshot.clone();
    paused.sequence += 1;
    paused.state = RuntimeState::Paused;
    paused.position.as_mut().unwrap().event_sequence += 1;
    let empty = empty_after(&paused);
    let ready = ReadyTransferDestination {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        preparation_id: preflight.preparation_id,
        runtime: empty,
        replaced: Some(ClosedTransferDestination {
            snapshot: paused.clone(),
            closed_executor: RetiredExecutorQuiescence {
                witness_id: Uuid::now_v7(),
                executor_instance_id: Uuid::now_v7(),
                dispatch_barrier: 1,
                drained_through: 1,
            },
            heartbeat: IdentifiedObservation::Ordinary {
                request: transfer::heartbeat(&pool, &f, &paused).await?,
            },
        }),
    };
    f.repo
        .ready_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            accepted.operation_id,
            ready.clone(),
        )
        .await?;
    let displaced_facts: (Option<Uuid>,bool,i64) = sqlx::query_as("SELECT delivery_id,playback_closed,position_ms FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(binding.viewing_id).fetch_one(&pool).await?;
    assert_eq!(displaced_facts, (None, false, 17_000));
    let parked: bool = sqlx::query_scalar("SELECT parked_queue IS NOT NULL AND parked_continuation IS NOT NULL FROM companion_playback_sessions WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(displaced.id).fetch_one(&pool).await?;
    assert!(parked);
    let TransferReply::Quiesce { permit, .. } = f
        .repo
        .authorize_connected_transfer_source(
            f.receiver,
            &f.corpus,
            accepted.operation_id,
            AuthorizeTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                snapshot: f.snapshot.clone(),
            },
        )
        .await?
    else {
        panic!("source")
    };
    let mut source = f.snapshot.clone();
    source.sequence += 1;
    source.state = RuntimeState::Paused;
    source.position.as_mut().unwrap().event_sequence += 1;
    f.repo
        .observe_connected_transfer_source(
            f.receiver,
            &f.corpus,
            accepted.operation_id,
            QuiescedTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                execution_id: permit.execution_id,
                source_queue_revision: intent
                    .transfer
                    .source
                    .expected_queue_revision,
                snapshot: source.clone(),
                closed_executor: RetiredExecutorQuiescence {
                    witness_id: Uuid::now_v7(),
                    executor_instance_id: Uuid::now_v7(),
                    dispatch_barrier: 1,
                    drained_through: 1,
                },
                heartbeat: IdentifiedObservation::Ordinary {
                    request: transfer::heartbeat(&pool, &f, &source).await?,
                },
            },
        )
        .await?;
    let preparation = PrepareTransferDestination {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        runtime: empty_after(&ready.runtime),
    };
    let TransferReply::Prepare { permit, .. } = f
        .repo
        .prepare_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            accepted.operation_id,
            preparation,
        )
        .await?
    else {
        panic!("destination")
    };
    assert_eq!(
        permit.reliable.unwrap().session.id,
        intent.source_session.id
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_native_stop_closes_old_generation_and_revokes_automatic_resume(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = transfer::pair(&mut f).await?;
    let intent = intent(&f, &pair).await?;
    f.repo
        .submit_reliable_transfer(f.controller, &f.corpus, intent.clone())
        .await?;
    transfer::delivered(&f, &pair, &intent.transfer).await?;
    let descriptor = f
        .repo
        .connected_transfer_preflight(
            pair.actor,
            &f.corpus,
            intent.transfer.operation_id,
        )
        .await?;
    f.repo
        .ready_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            intent.transfer.operation_id,
            ReadyTransferDestination {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                preparation_id: descriptor.preparation_id,
                runtime: pair.snapshot,
                replaced: None,
            },
        )
        .await?;
    f.repo
        .authorize_connected_transfer_source(
            f.receiver,
            &f.corpus,
            intent.transfer.operation_id,
            AuthorizeTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                snapshot: f.snapshot.clone(),
            },
        )
        .await?;
    let mut empty = empty_after(&f.snapshot);
    empty.fence.control_epoch += 1;
    let stopped = StoppedReceiverPlayback {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        expected: f.snapshot.fence.clone(),
        snapshot: empty,
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 1,
            drained_through: 1,
        },
    };
    let before = watch_snapshot(&pool, f.owner).await?;
    let authority = f
        .repo
        .stop_connected_receiver_playback(
            f.receiver,
            f.incarnation,
            stopped.clone(),
        )
        .await?;
    assert!(authority.session.is_none());
    assert_eq!(authority.control_epoch, 1);
    assert_eq!(
        f.repo
            .stop_connected_receiver_playback(
                f.receiver,
                f.incarnation,
                stopped
            )
            .await?,
        authority
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let receipt = f
        .repo
        .connected_transfer_receipt(
            f.controller,
            &f.corpus,
            intent.transfer.operation_id,
        )
        .await?;
    assert_eq!(receipt.state, TransferState::Superseded);
    let revoked: bool = sqlx::query_scalar("SELECT (document->>'automatic_resume_revoked')::boolean FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(intent.transfer.operation_id).fetch_one(&pool).await?;
    assert!(revoked);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_compensation_after_proven_source_restart_uses_retired_queue_revision(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = transfer::pair(&mut f).await?;
    let intent = intent(&f, &pair).await?;
    f.repo
        .submit_reliable_transfer(f.controller, &f.corpus, intent.clone())
        .await?;
    let (_, source, _, destination) = transfer::authorize_submitted_pair(
        &pool,
        &f,
        &pair,
        intent.transfer.clone(),
    )
    .await?;
    let failed = f
        .repo
        .fail_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            intent.transfer.operation_id,
            ReportFailure {
                execution_id: destination.execution_id,
                kind: FailureKind::BeforeEffect,
            },
        )
        .await?;
    let old = f.incarnation;
    let old_executor: Uuid = sqlx::query_scalar("SELECT executor_instance_id FROM companion_receiver_executors WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(old).fetch_one(&pool).await?;
    selected_start::restart_idle_receiver(&mut f).await?;
    let current_executor = executor(&f, f.receiver, f.incarnation).await?;
    f.repo
        .close_previous_connected_executor(
            f.receiver,
            f.incarnation,
            ClosePreviousExecutor {
                version: 1,
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                previous_incarnation: old,
                expected: source.snapshot.fence,
                executor_instance_id: current_executor,
                proof: ExecutorClosureProof::ExclusiveProcessLock {
                    witness_id: Uuid::now_v7(),
                    exclusive_lock_id: Uuid::now_v7(),
                    terminated_executor_instance_id: Some(old_executor),
                },
            },
        )
        .await?;
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?
            .revision,
        1
    );
    let reply = f
        .repo
        .restore_connected_transfer_source(
            f.receiver,
            &f.corpus,
            intent.transfer.operation_id,
            RestoreTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                expected_sequence: failed.sequence,
                runtime: empty_after(&f.snapshot),
            },
        )
        .await?;
    let TransferSourceReturnReply::Prepare { permit, .. } = reply else {
        panic!("fresh source return")
    };
    assert_eq!(permit.reliable.session.id, intent.source_session.id);
    assert_eq!(permit.reliable.session.owner_incarnation, f.incarnation);
    assert_eq!(permit.reliable.session.ownership_revision, 3);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_legacy_unknown_allows_only_explicit_separate_start_without_claiming_output_closed(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = transfer::pair(&mut f).await?;
    let original_session = f
        .repo
        .own_connected_playback_authority(f.receiver, f.incarnation)
        .await?
        .session
        .unwrap();
    let request = transfer::transfer_request(&f, &pair).await?;
    f.repo
        .submit_connected_transfer(f.controller, &f.corpus, request.clone())
        .await?;
    transfer::delivered(&f, &pair, &request).await?;
    let TransferReply::Quiesce { permit, .. } = f
        .repo
        .authorize_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            AuthorizeTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                snapshot: f.snapshot.clone(),
            },
        )
        .await?
    else {
        panic!("source")
    };
    let unknown = f
        .repo
        .fail_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::Unknown,
            },
        )
        .await?;
    // Match a pre-upgrade transfer: no logical session row or added fields.
    sqlx::query(
        "DELETE FROM companion_playback_sessions WHERE owner_id=$1 AND id=$2",
    )
    .bind(f.owner)
    .bind(original_session.id)
    .execute(&pool)
    .await?;
    sqlx::query("UPDATE companion_connected_operations SET document=document-ARRAY['automatic_resume_revoked','logical_session'] WHERE owner_id=$1 AND kind='transfer'")
        .bind(f.owner).execute(&pool).await?;
    let sessions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_playback_sessions WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(sessions, 0);
    let original_incarnation = f.incarnation;
    selected_start::restart_idle_receiver(&mut f).await?;
    let middle = f.incarnation;
    let middle_fence = f.snapshot.fence.clone();
    let middle_executor = executor(&f, f.receiver, middle).await?;
    selected_start::restart_idle_receiver(&mut f).await?;
    let current_executor = executor(&f, f.receiver, f.incarnation).await?;
    let closed = f
        .repo
        .close_previous_connected_executor(
            f.receiver,
            f.incarnation,
            ClosePreviousExecutor {
                version: 1,
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                previous_incarnation: middle,
                expected: middle_fence,
                executor_instance_id: current_executor,
                proof: ExecutorClosureProof::ExclusiveProcessLock {
                    witness_id: Uuid::now_v7(),
                    exclusive_lock_id: Uuid::now_v7(),
                    terminated_executor_instance_id: Some(middle_executor),
                },
            },
        )
        .await?;
    assert!(closed.authority_retired && !closed.effect_unknown);
    // Closing B cannot claim that original legacy A's unknown pause was closed.
    let original_execution: String = sqlx::query_scalar("SELECT execution FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(original_execution, "unknown");
    let controller = actor(&pool, f.owner).await?;
    let selected = f
        .repo
        .select(
            controller,
            SelectTarget {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                target_device_session_id: f.selection.target.device_session_id,
                expected_incarnation: f.incarnation,
            },
        )
        .await?;
    let grant = f
        .repo
        .connect_selection(
            controller,
            ConnectSelection {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                selection_grant_id: selected.grant_id,
                expected_revision: selected.revision as u64,
            },
        )
        .await?;
    assert!(matches!(
        f.repo
            .connected_transfer_receipt(
                controller,
                &f.corpus,
                request.operation_id
            )
            .await,
        Err(CompanionError::NotFound)
    ));
    let mut command = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::OrdinaryMedia {
                media_id: request
                    .source
                    .expected
                    .context
                    .as_ref()
                    .unwrap()
                    .media_id(),
                intent: OrdinaryViewingStartIntent::Resume,
            },
            placement: Placement::Now,
        },
    );
    command.grant_id = grant.grant_id;
    command.grant_revision = grant.revision;
    assert!(
        matches!(
            f.repo
                .submit_connected_command(
                    controller,
                    &f.corpus,
                    command.clone()
                )
                .await,
            Err(CompanionError::Conflict("receiver_busy"))
        ),
        "unnegotiated legacy error stays unchanged"
    );
    assert!(matches!(
        f.repo
            .submit_connected_command_negotiated(
                controller,
                &f.corpus,
                command.clone(),
                Some(1)
            )
            .await,
        Err(CompanionError::Conflict("unsupported_protocol"))
    ));
    // The controller has no receiver enrollment or native executor at all.
    let rejected = f
        .repo
        .submit_connected_command_negotiated(
            controller,
            &f.corpus,
            command.clone(),
            Some(2),
        )
        .await
        .unwrap_err();
    let CompanionError::PlaybackBlocked {
        code: "receiver_busy",
        blocker,
    } = rejected
    else {
        panic!("negotiated rejection facts")
    };
    assert_eq!(blocker.operation_id, Some(request.operation_id));
    assert_eq!(blocker.expected_sequence, Some(unknown.sequence));
    assert_eq!(
        serde_json::to_value(&blocker)?["expected_sequence"],
        unknown.sequence
    );
    assert_eq!(blocker.incarnation, Some(original_incarnation));
    assert_eq!(
        blocker.recovery_actions,
        vec![PlaybackRecoveryAction::ChooseFreshPlayback]
    );
    let mut separate = SubmitSeparatePlayback {
        command: command.clone(),
        blocker_operation_id: request.operation_id,
        expected_blocker_sequence: blocker.expected_sequence.unwrap(),
        acknowledge_previous_output_may_continue: false,
    };
    let before = watch_snapshot(&pool, f.owner).await?;
    assert!(
        f.repo
            .submit_separate_connected_playback(
                controller,
                &f.corpus,
                separate.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    separate.acknowledge_previous_output_may_continue = true;
    // A failed replacement admission must not leave consent/retirement committed
    // separately from the new operation. This target fails after withdrawal.
    let historical: serde_json::Value = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(o) ORDER BY id) FROM companion_connected_operations o WHERE owner_id=$1")
        .bind(f.owner).fetch_one(&pool).await?;
    let mut rejected = separate.clone();
    rejected.command.action = Action::PlaySelected {
        target: StartTarget::OrdinaryMedia {
            media_id: MediaID::Movie(MovieID(Uuid::now_v7())),
            intent: OrdinaryViewingStartIntent::Resume,
        },
        placement: Placement::Now,
    };
    assert!(
        f.repo
            .submit_separate_connected_playback(controller, &f.corpus, rejected)
            .await
            .is_err()
    );
    let after: serde_json::Value = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(o) ORDER BY id) FROM companion_connected_operations o WHERE owner_id=$1")
        .bind(f.owner).fetch_one(&pool).await?;
    assert_eq!(
        after, historical,
        "failed admission rolls back prior authority changes"
    );
    let consent: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_separate_starts WHERE owner_id=$1 AND operation_id=$2)")
        .bind(f.owner).bind(command.operation_id).fetch_one(&pool).await?;
    assert!(!consent);
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let admitted = f
        .repo
        .submit_separate_connected_playback(
            controller,
            &f.corpus,
            separate.clone(),
        )
        .await?;
    assert_eq!(admitted.operation_id, command.operation_id);
    assert_eq!(admitted.execution, Execution::Pending);
    assert_eq!(
        f.repo
            .submit_separate_connected_playback(controller, &f.corpus, separate)
            .await?,
        admitted
    );
    let old = f
        .repo
        .connected_transfer_receipt(
            f.controller,
            &f.corpus,
            request.operation_id,
        )
        .await?;
    assert_eq!(old.state, TransferState::Superseded);
    assert_eq!(old.source_execution_id, Some(permit.execution_id));
    assert!(
        old.source_failed_before_effect.is_none() && old.observed.is_none()
    );
    assert_eq!(
        old.reason.as_deref(),
        Some("separate_playback_selected_previous_output_may_continue")
    );
    let closures: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_executor_closures WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(closures, 1);
    let original_closed: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_executor_closures WHERE owner_id=$1 AND previous_incarnation=$2)")
        .bind(f.owner).bind(original_incarnation).fetch_one(&pool).await?;
    assert!(!original_closed);
    f.snapshot = empty_after(&f.snapshot);
    let permit = authorize(&f, &command).await?;
    let prepared = permit.prepared.unwrap();
    let mut started = f.snapshot.clone();
    started.sequence += 1;
    started.context = Some(prepared.context());
    started.state = RuntimeState::Playing;
    f.repo
        .observe_connected_command(
            f.receiver,
            &f.corpus,
            command.operation_id,
            ObservedCommand {
                execution_id: permit.execution_id,
                snapshot: started,
                progress: None,
                effect: ObservedEffect::Started {
                    context: prepared.context(),
                    first_position: None,
                },
            },
        )
        .await?;
    let current = f
        .repo
        .own_connected_playback_authority(f.receiver, f.incarnation)
        .await?
        .session
        .unwrap();
    assert_ne!(current.id, original_session.id);
    assert_eq!(current.ownership_revision, 1);
    let controller_enrolled: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_receivers WHERE owner_id=$1 AND auth_session_id=$2)")
        .bind(f.owner).bind(controller.auth_session_id).fetch_one(&pool).await?;
    assert!(
        !controller_enrolled,
        "recovering controller stayed unenrolled through observed playback"
    );

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_same_process_run_reconnect_preserves_owner_after_control_outage(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = transfer::pair(&mut f).await?;
    let intent = intent(&f, &pair).await?;
    let run = Uuid::now_v7();
    f.repo
        .bind_connected_executor_live_run(f.receiver, f.incarnation, run)
        .await?;
    sqlx::query("UPDATE companion_receivers SET expires_at=clock_timestamp()-interval '1 minute' WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(f.incarnation).execute(&pool).await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    assert!(
        f.repo
            .resume_connected_executor_live_run(
                f.receiver,
                f.incarnation,
                Uuid::now_v7()
            )
            .await?
            .is_none()
    );
    let resumed = f
        .repo
        .resume_connected_executor_live_run(f.receiver, f.incarnation, run)
        .await?
        .unwrap();
    assert_eq!(resumed.incarnation, f.incarnation);
    let authority = f
        .repo
        .own_connected_playback_authority(f.receiver, f.incarnation)
        .await?;
    assert_eq!(authority.session, Some(intent.source_session));
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_concurrent_moves_cannot_reserve_two_destinations_for_one_owner(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let first = transfer::pair(&mut f).await?;
    f.sibling = actor(&pool, f.owner).await?;
    let second = transfer::pair(&mut f).await?;
    let left = intent(&f, &first).await?;
    executor(&f, second.actor, second.incarnation).await?;
    let mut right = left.clone();
    right.transfer = transfer::transfer_request(&f, &second).await?;
    right.transfer.version = 2;
    let results = tokio::join!(
        f.repo
            .submit_reliable_transfer(f.controller, &f.corpus, left),
        f.repo
            .submit_reliable_transfer(f.controller, &f.corpus, right)
    );
    assert_eq!(
        usize::from(results.0.is_ok()) + usize::from(results.1.is_ok()),
        1
    );
    let active: i64 = sqlx::query_scalar("SELECT count(*) FROM companion_connected_operations WHERE owner_id=$1 AND execution IN ('pending','authorized','unknown')")
        .bind(f.owner).fetch_one(&pool).await?;
    assert_eq!(active, 2);
    let session = f
        .repo
        .own_connected_playback_authority(f.receiver, f.incarnation)
        .await?
        .session
        .unwrap();
    assert_eq!(session.ownership_revision, 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_lost_closure_ack_is_factual_from_later_same_device_incarnation(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = transfer::pair(&mut f).await?;
    let _intent = intent(&f, &pair).await?;
    let old = f.incarnation;
    let expected = f.snapshot.fence.clone();
    let old_executor: Uuid = sqlx::query_scalar("SELECT executor_instance_id FROM companion_receiver_executors WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(old).fetch_one(&pool).await?;
    selected_start::restart_idle_receiver(&mut f).await?;
    let middle = f.incarnation;
    let middle_executor = executor(&f, f.receiver, middle).await?;
    let close = ClosePreviousExecutor {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        previous_incarnation: old,
        expected,
        executor_instance_id: middle_executor,
        proof: ExecutorClosureProof::ExclusiveProcessLock {
            witness_id: Uuid::now_v7(),
            exclusive_lock_id: Uuid::now_v7(),
            terminated_executor_instance_id: Some(old_executor),
        },
    };
    let original = f
        .repo
        .close_previous_connected_executor(f.receiver, middle, close.clone())
        .await?;
    // Original success acknowledgement was lost; this successor also restarts.
    selected_start::restart_idle_receiver(&mut f).await?;
    executor(&f, f.receiver, f.incarnation).await?;
    let reconciled = f
        .repo
        .reconcile_connected_executor_closure(
            f.receiver,
            f.incarnation,
            ReconcileExecutorClosure {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                original_endpoint_incarnation: middle,
                original_request: close.clone(),
                replacement: None,
            },
        )
        .await?;
    assert_eq!(
        reconciled,
        ExecutorClosureReconciliation::Facts {
            facts: original.clone()
        }
    );
    let before = watch_snapshot(&pool, f.owner).await?;
    assert_eq!(
        f.repo
            .close_previous_connected_executor(
                f.receiver,
                f.incarnation,
                close.clone()
            )
            .await?,
        original
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    assert!(
        f.repo
            .own_connected_playback_authority(f.receiver, f.incarnation)
            .await?
            .session
            .is_none()
    );
    let mut changed = close;
    changed.request_id = Uuid::now_v7();
    changed.issued_at = Utc::now();
    assert!(
        f.repo
            .close_previous_connected_executor(
                f.receiver,
                f.incarnation,
                changed
            )
            .await
            .is_err()
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_uncommitted_retirement_is_explicitly_fenced_before_linked_replacement(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = transfer::pair(&mut f).await?;
    let _intent = intent(&f, &pair).await?;
    let old = f.incarnation;
    let expected = f.snapshot.fence.clone();
    let old_executor: Uuid = sqlx::query_scalar("SELECT executor_instance_id FROM companion_receiver_executors WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(old).fetch_one(&pool).await?;
    selected_start::restart_idle_receiver(&mut f).await?;
    let middle = f.incarnation;
    let middle_executor = executor(&f, f.receiver, middle).await?;
    let original = ClosePreviousExecutor {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        previous_incarnation: old,
        expected,
        executor_instance_id: middle_executor,
        proof: ExecutorClosureProof::ExclusiveProcessLock {
            witness_id: Uuid::now_v7(),
            exclusive_lock_id: Uuid::now_v7(),
            terminated_executor_instance_id: Some(old_executor),
        },
    };
    // The original middle process dies before its POST commits.
    selected_start::restart_idle_receiver(&mut f).await?;
    let current_executor = executor(&f, f.receiver, f.incarnation).await?;
    // The exact retained reconciliation body survives an outage beyond the
    // command freshness window; its identity and proof must remain unchanged.
    let issued_at = Utc::now() - Duration::seconds(120);
    let reconcile = ReconcileExecutorClosure {
        request_id: Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            issued_at.timestamp() as u64,
            issued_at.timestamp_subsec_nanos(),
        )),
        issued_at,
        original_endpoint_incarnation: middle,
        original_request: original.clone(),
        replacement: None,
    };
    let mut mismatched = reconcile.clone();
    mismatched.request_id = Uuid::now_v7();
    assert!(matches!(
        f.repo
            .reconcile_connected_executor_closure(
                f.receiver,
                f.incarnation,
                mismatched
            )
            .await,
        Err(CompanionError::Invalid("invalid_request"))
    ));
    let mut future = reconcile.clone();
    future.issued_at = Utc::now() + Duration::seconds(60);
    future.request_id = Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        future.issued_at.timestamp() as u64,
        future.issued_at.timestamp_subsec_nanos(),
    ));
    assert!(matches!(
        f.repo
            .reconcile_connected_executor_closure(
                f.receiver,
                f.incarnation,
                future
            )
            .await,
        Err(CompanionError::Invalid("invalid_request"))
    ));
    let fenced = f
        .repo
        .reconcile_connected_executor_closure(
            f.receiver,
            f.incarnation,
            reconcile.clone(),
        )
        .await?;
    assert!(matches!(
        fenced,
        ExecutorClosureReconciliation::Fenced {
            replacement_required: true,
            ..
        }
    ));
    assert!(
        f.repo
            .close_previous_connected_executor(
                f.receiver,
                middle,
                original.clone()
            )
            .await
            .is_err()
    );
    let closures: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_executor_closures WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(closures, 0);
    let mut replacement = original.clone();
    replacement.request_id = Uuid::now_v7();
    replacement.issued_at = Utc::now();
    replacement.executor_instance_id = current_executor;
    let ExecutorClosureProof::ExclusiveProcessLock {
        exclusive_lock_id, ..
    } = &mut replacement.proof;
    *exclusive_lock_id = Uuid::now_v7();
    let request = ReconcileExecutorClosure {
        replacement: Some(replacement),
        ..reconcile
    };
    let facts = f
        .repo
        .reconcile_connected_executor_closure(
            f.receiver,
            f.incarnation,
            request.clone(),
        )
        .await?;
    assert!(matches!(facts, ExecutorClosureReconciliation::Facts { .. }));
    assert_eq!(
        f.repo
            .reconcile_connected_executor_closure(
                f.receiver,
                f.incarnation,
                request
            )
            .await?,
        facts
    );
    let ExecutorClosureReconciliation::Facts { facts: expected } = facts else {
        unreachable!()
    };
    assert_eq!(
        f.repo
            .close_previous_connected_executor(
                f.receiver,
                f.incarnation,
                original.clone()
            )
            .await?,
        expected
    );
    let mut changed = original;
    changed.request_id = Uuid::now_v7();
    assert!(
        f.repo
            .close_previous_connected_executor(
                f.receiver,
                f.incarnation,
                changed
            )
            .await
            .is_err()
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_whole_process_closure_covers_committed_publication_with_lost_ack(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = transfer::pair(&mut f).await?;
    let _intent = intent(&f, &pair).await?;
    let old = f.incarnation;
    let known = f.snapshot.fence.clone();
    let old_executor: Uuid = sqlx::query_scalar("SELECT executor_instance_id FROM companion_receiver_executors WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(old).fetch_one(&pool).await?;
    // Publication commits, but the caller never receives the new fence ack.
    let newer = empty_after(&f.snapshot);
    f.repo
        .publish_connected_state(f.receiver, old, newer.clone())
        .await?;
    selected_start::restart_idle_receiver(&mut f).await?;
    let executor_id = executor(&f, f.receiver, f.incarnation).await?;
    let request = ClosePreviousExecutor {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        previous_incarnation: old,
        expected: known,
        executor_instance_id: executor_id,
        proof: ExecutorClosureProof::ExclusiveProcessLock {
            witness_id: Uuid::now_v7(),
            exclusive_lock_id: Uuid::now_v7(),
            terminated_executor_instance_id: Some(old_executor),
        },
    };
    let mut future = request.clone();
    // Registered whole-process death covers unpublished local generations,
    // but cannot claim a server-owned epoch that never existed.
    future.expected.control_epoch = newer.fence.control_epoch + 1;
    assert!(
        f.repo
            .close_previous_connected_executor(
                f.receiver,
                f.incarnation,
                future
            )
            .await
            .is_err()
    );
    assert!(
        f.repo
            .close_previous_connected_executor(
                f.receiver,
                f.incarnation,
                request
            )
            .await?
            .authority_retired
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_precommit_restart_restores_empty_queue_without_fabricated_carry(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = transfer::pair(&mut f).await?;
    let intent = intent(&f, &pair).await?;
    f.repo
        .submit_reliable_transfer(f.controller, &f.corpus, intent.clone())
        .await?;
    transfer::delivered(&f, &pair, &intent.transfer).await?;
    let descriptor = f
        .repo
        .connected_transfer_preflight(
            pair.actor,
            &f.corpus,
            intent.transfer.operation_id,
        )
        .await?;
    f.repo
        .ready_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            intent.transfer.operation_id,
            ReadyTransferDestination {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                preparation_id: descriptor.preparation_id,
                runtime: pair.snapshot,
                replaced: None,
            },
        )
        .await?;
    let TransferReply::Quiesce { permit, .. } = f
        .repo
        .authorize_connected_transfer_source(
            f.receiver,
            &f.corpus,
            intent.transfer.operation_id,
            AuthorizeTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                snapshot: f.snapshot.clone(),
            },
        )
        .await?
    else {
        panic!("source pause")
    };
    let mut paused = f.snapshot.clone();
    paused.sequence += 1;
    paused.state = RuntimeState::Paused;
    paused.position.as_mut().unwrap().event_sequence += 1;
    f.repo
        .observe_connected_transfer_source(
            f.receiver,
            &f.corpus,
            intent.transfer.operation_id,
            QuiescedTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                execution_id: permit.execution_id,
                source_queue_revision: intent
                    .transfer
                    .source
                    .expected_queue_revision,
                snapshot: paused.clone(),
                closed_executor: RetiredExecutorQuiescence {
                    witness_id: Uuid::now_v7(),
                    executor_instance_id: Uuid::now_v7(),
                    dispatch_barrier: 1,
                    drained_through: 1,
                },
                heartbeat: IdentifiedObservation::Ordinary {
                    request: transfer::heartbeat(&pool, &f, &paused).await?,
                },
            },
        )
        .await?;
    let old = f.incarnation;
    let old_executor: Uuid = sqlx::query_scalar("SELECT executor_instance_id FROM companion_receiver_executors WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(old).fetch_one(&pool).await?;
    let old_queue = f.repo.read_own_connected_queue(f.receiver, old).await?;
    selected_start::restart_idle_receiver(&mut f).await?;
    let executor_id = executor(&f, f.receiver, f.incarnation).await?;
    f.repo
        .close_previous_connected_executor(
            f.receiver,
            f.incarnation,
            ClosePreviousExecutor {
                version: 1,
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                previous_incarnation: old,
                expected: paused.fence,
                executor_instance_id: executor_id,
                proof: ExecutorClosureProof::ExclusiveProcessLock {
                    witness_id: Uuid::now_v7(),
                    exclusive_lock_id: Uuid::now_v7(),
                    terminated_executor_instance_id: Some(old_executor),
                },
            },
        )
        .await?;
    let receipt = f
        .repo
        .connected_transfer_receipt(
            f.controller,
            &f.corpus,
            intent.transfer.operation_id,
        )
        .await?;
    assert!(
        !receipt.ownership_committed
            && receipt.destination_execution_id.is_none()
    );
    let materialized: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2)")
        .bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    assert!(
        !materialized,
        "no preparatory queue read may mask storage admission"
    );
    let runtime = empty_after(&f.snapshot);
    let TransferSourceReturnReply::Prepare { permit, .. } = f
        .repo
        .restore_connected_transfer_source(
            f.receiver,
            &f.corpus,
            intent.transfer.operation_id,
            RestoreTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                expected_sequence: receipt.sequence,
                runtime: runtime.clone(),
            },
        )
        .await?
    else {
        panic!("fresh source return")
    };
    let current_queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(current_queue.revision, 1);
    assert!(
        current_queue.entries.is_empty()
            && current_queue.continuation.is_none()
            && !current_queue.boundary_pending
    );
    let retired_revision: i64 = sqlx::query_scalar("SELECT revision FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(old).fetch_one(&pool).await?;
    assert_eq!(retired_revision as u64, old_queue.revision);
    assert_eq!(permit.reliable.session.owner_incarnation, f.incarnation);
    assert_eq!(permit.reliable.session.id, intent.source_session.id);
    let PreparedPlayback::Ordinary {
        resume_position_ms, ..
    } = &permit.prepared
    else {
        unreachable!()
    };
    assert_eq!(
        *resume_position_ms,
        paused.position.as_ref().unwrap().position_ms
    );
    let mut started = runtime;
    started.sequence += 1;
    started.context = Some(permit.prepared.context());
    started.state = RuntimeState::Playing;
    started.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: *resume_position_ms,
        duration_ms: paused.position.as_ref().unwrap().duration_ms,
    });
    f.repo
        .observe_connected_transfer_source_return(
            f.receiver,
            &f.corpus,
            intent.transfer.operation_id,
            ObservedCommand {
                execution_id: permit.execution_id,
                effect: ObservedEffect::Started {
                    context: permit.prepared.context(),
                    first_position: started.position.clone(),
                },
                snapshot: started.clone(),
                progress: None,
            },
        )
        .await?;
    started.sequence += 1;
    assert_eq!(
        f.repo
            .publish_connected_state(f.receiver, f.incarnation, started.clone())
            .await?,
        started
    );
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        current_queue
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_stop_keeps_authoritative_fences_before_receiver_executor_opt_in(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let authority = f
        .repo
        .own_connected_playback_authority(f.receiver, f.incarnation)
        .await?;
    let session = authority.session.unwrap();
    let client = match f.snapshot.context.as_ref().unwrap() {
        PlaybackContext::Ordinary { binding } => binding.device_id,
        _ => unreachable!(),
    };
    let stop = ferrex_core::api::types::companion::live::Control::Stop;
    assert!(
        f.repo
            .admit_live_playback_control(
                f.controller,
                client,
                f.incarnation,
                None,
                authority.control_epoch,
                &stop
            )
            .await
            .is_err()
    );
    assert!(
        f.repo
            .admit_live_playback_control(
                f.controller,
                client,
                f.incarnation,
                Some(PlaybackSessionFence {
                    id: Uuid::now_v7(),
                    ownership_revision: session.ownership_revision
                }),
                authority.control_epoch,
                &stop
            )
            .await
            .is_err()
    );
    assert!(
        f.repo
            .admit_live_playback_control(
                f.controller,
                client,
                f.incarnation,
                Some(session.clone()),
                authority.control_epoch + 1,
                &stop
            )
            .await
            .is_err()
    );
    assert_eq!(
        f.repo
            .admit_live_playback_control(
                f.controller,
                client,
                f.incarnation,
                Some(session.clone()),
                authority.control_epoch,
                &stop
            )
            .await?,
        Some(session)
    );
    Ok(())
}

async fn startup_receiver(
    f: &Fixture,
    actor: CompanionActor,
    previous: Option<Uuid>,
) -> Result<(ReceiverPresence, Uuid)> {
    let presence = f
        .repo
        .register(
            actor,
            RegisterReceiver {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                expected_incarnation: previous,
                platform: ReceiverPlatform::Iced,
                protocol_version: 1,
                supported_actions: vec![],
            },
        )
        .await?;
    let executor_id = executor(f, actor, presence.incarnation).await?;
    Ok((presence, executor_id))
}
fn startup_idle(f: &Fixture, incarnation: Uuid) -> ReceiverSnapshot {
    let mut idle = empty_after(&f.snapshot);
    idle.fence = ReceiverFence {
        incarnation,
        control_epoch: 0,
        local_generation: 1,
    };
    idle.sequence = 1;
    idle
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_startup_closure_reads_retired_epoch_as_history(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let old = f.incarnation;
    let old_executor = executor(&f, f.receiver, old).await?;
    let old_snapshot = empty_after(&f.snapshot);
    f.repo
        .publish_connected_state(f.receiver, old, old_snapshot.clone())
        .await?;
    for epoch in 0..2 {
        f.repo
            .local_supersession(
                f.receiver,
                old,
                LocalSupersession {
                    expected_control_epoch: epoch,
                    local_sequence: epoch + 1,
                },
            )
            .await?;
    }
    let known = ReceiverFence {
        control_epoch: 2,
        ..old_snapshot.fence.clone()
    };
    selected_start::restart_idle_receiver(&mut f).await?;
    let current_executor = executor(&f, f.receiver, f.incarnation).await?;
    let request = ClosePreviousExecutor {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        previous_incarnation: old,
        expected: known,
        executor_instance_id: current_executor,
        proof: ExecutorClosureProof::ExclusiveProcessLock {
            witness_id: Uuid::now_v7(),
            exclusive_lock_id: Uuid::now_v7(),
            terminated_executor_instance_id: Some(old_executor),
        },
    };
    for generation in [0, u64::MAX] {
        let mut invalid = request.clone();
        invalid.expected.local_generation = generation;
        assert!(
            f.repo
                .close_previous_connected_executor(
                    f.receiver,
                    f.incarnation,
                    invalid
                )
                .await
                .is_err()
        );
    }
    let before = watch_snapshot(&pool, f.owner).await?;
    let facts = f
        .repo
        .close_previous_connected_executor(
            f.receiver,
            f.incarnation,
            request.clone(),
        )
        .await?;
    assert!(facts.authority_retired);
    assert_eq!(
        f.repo
            .close_previous_connected_executor(
                f.receiver,
                f.incarnation,
                request.clone()
            )
            .await?,
        facts
    );
    let saved: serde_json::Value = sqlx::query_scalar("SELECT request FROM companion_executor_closures WHERE owner_id=$1 AND previous_incarnation=$2")
        .bind(f.owner).bind(old).fetch_one(&pool).await?;
    assert_eq!(saved, serde_json::to_value(&request)?);
    let retained: ReceiverSnapshot = serde_json::from_value(sqlx::query_scalar::<_,serde_json::Value>("SELECT snapshot FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(old).fetch_one(&pool).await?)?;
    assert_eq!(retained, old_snapshot);
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_startup_closure_allows_registered_unpublished_predecessor_only_after_successor_idle(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let actor = f.sibling;
    let (old, old_executor) = startup_receiver(&f, actor, None).await?;
    let (current, current_executor) =
        startup_receiver(&f, actor, Some(old.incarnation)).await?;
    let request = ClosePreviousExecutor {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        previous_incarnation: old.incarnation,
        expected: ReceiverFence {
            incarnation: old.incarnation,
            control_epoch: 0,
            local_generation: 2,
        },
        executor_instance_id: current_executor,
        proof: ExecutorClosureProof::ExclusiveProcessLock {
            witness_id: Uuid::now_v7(),
            exclusive_lock_id: Uuid::now_v7(),
            terminated_executor_instance_id: Some(old_executor),
        },
    };
    assert!(matches!(
        f.repo
            .close_previous_connected_executor(
                actor,
                current.incarnation,
                request.clone()
            )
            .await,
        Err(CompanionError::Conflict("receiver_state_unavailable"))
    ));
    let mut idle = startup_idle(&f, current.incarnation);
    f.repo
        .publish_connected_state(actor, current.incarnation, idle.clone())
        .await?;
    let mut wrong = request.clone();
    let ExecutorClosureProof::ExclusiveProcessLock {
        terminated_executor_instance_id,
        ..
    } = &mut wrong.proof;
    *terminated_executor_instance_id = Some(Uuid::now_v7());
    assert!(
        f.repo
            .close_previous_connected_executor(
                actor,
                current.incarnation,
                wrong
            )
            .await
            .is_err()
    );
    let mut future = request.clone();
    future.expected.control_epoch = 1;
    assert!(
        f.repo
            .close_previous_connected_executor(
                actor,
                current.incarnation,
                future
            )
            .await
            .is_err()
    );
    assert!(
        f.repo
            .close_previous_connected_executor(
                f.receiver,
                current.incarnation,
                request.clone()
            )
            .await
            .is_err()
    );
    f.repo
        .local_supersession(
            actor,
            current.incarnation,
            LocalSupersession {
                expected_control_epoch: 0,
                local_sequence: 1,
            },
        )
        .await?;
    assert!(matches!(
        f.repo
            .close_previous_connected_executor(
                actor,
                current.incarnation,
                request.clone()
            )
            .await,
        Err(CompanionError::Conflict("context_changed"))
    ));
    idle.fence.control_epoch = 1;
    idle.sequence += 1;
    f.repo
        .publish_connected_state(actor, current.incarnation, idle)
        .await?;
    let facts = f
        .repo
        .close_previous_connected_executor(
            actor,
            current.incarnation,
            request.clone(),
        )
        .await?;
    assert!(
        facts.authority_retired
            && !facts.effect_unknown
            && facts.retired_operations == 0
    );
    assert_eq!(
        f.repo
            .close_previous_connected_executor(
                actor,
                current.incarnation,
                request
            )
            .await?,
        facts
    );
    let absent: bool = sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2)")
        .bind(f.owner).bind(old.incarnation).fetch_one(&pool).await?;
    assert!(absent, "retirement must not invent a predecessor snapshot");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_startup_closure_reconciles_unpublished_predecessor_without_waiving_successor_idle(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let actor = f.sibling;
    let (old, old_executor) = startup_receiver(&f, actor, None).await?;
    let (middle, middle_executor) =
        startup_receiver(&f, actor, Some(old.incarnation)).await?;
    let original = ClosePreviousExecutor {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        previous_incarnation: old.incarnation,
        expected: ReceiverFence {
            incarnation: old.incarnation,
            control_epoch: 0,
            local_generation: 2,
        },
        executor_instance_id: middle_executor,
        proof: ExecutorClosureProof::ExclusiveProcessLock {
            witness_id: Uuid::now_v7(),
            exclusive_lock_id: Uuid::now_v7(),
            terminated_executor_instance_id: Some(old_executor),
        },
    };
    let (current, current_executor) =
        startup_receiver(&f, actor, Some(middle.incarnation)).await?;
    let mut request = ReconcileExecutorClosure {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        original_endpoint_incarnation: middle.incarnation,
        original_request: original.clone(),
        replacement: None,
    };
    assert!(matches!(
        f.repo
            .reconcile_connected_executor_closure(
                actor,
                current.incarnation,
                request.clone()
            )
            .await?,
        ExecutorClosureReconciliation::Fenced { .. }
    ));
    let mut replacement = original.clone();
    replacement.request_id = Uuid::now_v7();
    replacement.issued_at = Utc::now();
    replacement.executor_instance_id = current_executor;
    let ExecutorClosureProof::ExclusiveProcessLock {
        exclusive_lock_id, ..
    } = &mut replacement.proof;
    *exclusive_lock_id = Uuid::now_v7();
    request.replacement = Some(replacement);
    assert!(matches!(
        f.repo
            .reconcile_connected_executor_closure(
                actor,
                current.incarnation,
                request.clone()
            )
            .await,
        Err(CompanionError::Conflict("receiver_state_unavailable"))
    ));
    f.repo
        .publish_connected_state(
            actor,
            current.incarnation,
            startup_idle(&f, current.incarnation),
        )
        .await?;
    let result = f
        .repo
        .reconcile_connected_executor_closure(
            actor,
            current.incarnation,
            request.clone(),
        )
        .await?;
    let ExecutorClosureReconciliation::Facts { facts } = &result else {
        panic!("registered predecessor closure")
    };
    assert!(facts.authority_retired);
    assert_eq!(
        f.repo
            .reconcile_connected_executor_closure(
                actor,
                current.incarnation,
                request
            )
            .await?,
        result
    );
    assert_eq!(
        f.repo
            .close_previous_connected_executor(
                actor,
                current.incarnation,
                original
            )
            .await?,
        *facts
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_startup_closure_preserves_legacy_transfer_document_shapes(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = transfer::pair(&mut f).await?;
    let request = transfer::transfer_request(&f, &pair).await?;
    f.repo
        .submit_connected_transfer(f.controller, &f.corpus, request.clone())
        .await?;
    transfer::delivered(&f, &pair, &request).await?;
    let TransferReply::Quiesce { permit, .. } = f
        .repo
        .authorize_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            AuthorizeTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                snapshot: f.snapshot.clone(),
            },
        )
        .await?
    else {
        panic!("legacy source authorization")
    };
    let unknown = f
        .repo
        .fail_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::Unknown,
            },
        )
        .await?;
    // Actual pre-upgrade documents have neither added field. Do not migrate or
    // normalize them merely because the domain supplies an in-memory default.
    sqlx::query("UPDATE companion_connected_operations SET document=document-ARRAY['automatic_resume_revoked','logical_session'] WHERE owner_id=$1 AND kind='transfer'")
        .bind(f.owner).execute(&pool).await?;
    let stored = || async {
        sqlx::query_scalar::<_,serde_json::Value>("SELECT jsonb_agg(jsonb_build_object('id',id,'request',request,'document',document,'digest',digest,'execution',execution) ORDER BY id) FROM companion_connected_operations WHERE owner_id=$1 AND kind='transfer'")
        .bind(f.owner).fetch_one(&pool).await
    };
    let original = stored().await?;
    assert_eq!(
        f.repo
            .connected_transfer_receipt(
                f.controller,
                &f.corpus,
                request.operation_id
            )
            .await?,
        unknown
    );
    assert_eq!(stored().await?, original);
    // Already-persisted upgraded documents contain explicit false and must
    // remain readable too; skip-serializing false would break this shape.
    sqlx::query("UPDATE companion_connected_operations SET document=jsonb_set(document,'{automatic_resume_revoked}','false') WHERE owner_id=$1 AND kind='transfer'")
        .bind(f.owner).execute(&pool).await?;
    let upgraded = stored().await?;
    assert_eq!(
        f.repo
            .connected_transfer_receipt(
                f.controller,
                &f.corpus,
                request.operation_id
            )
            .await?,
        unknown
    );
    assert_eq!(stored().await?, upgraded);
    // Even semantically equivalent default presence is divergent paired raw
    // evidence; neither changed history nor authority may be silently accepted.
    sqlx::query("UPDATE companion_connected_operations SET document=document-'automatic_resume_revoked' WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(unknown.destination_operation_id).execute(&pool).await?;
    let divergent = stored().await?;
    assert!(matches!(
        f.repo
            .connected_transfer_receipt(
                f.controller,
                &f.corpus,
                request.operation_id
            )
            .await,
        Err(CompanionError::Conflict("transfer_evidence_changed"))
    ));
    assert_eq!(stored().await?, divergent);
    sqlx::query("UPDATE companion_connected_operations SET document=jsonb_set(document,'{automatic_resume_revoked}','true') WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(unknown.destination_operation_id).execute(&pool).await?;
    assert!(matches!(
        f.repo
            .connected_transfer_receipt(
                f.controller,
                &f.corpus,
                request.operation_id
            )
            .await,
        Err(CompanionError::Conflict("transfer_evidence_changed"))
    ));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_startup_closure_retries_original_request_after_command_window(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let actor = f.sibling;
    let (old, old_executor) = startup_receiver(&f, actor, None).await?;
    let (current, current_executor) =
        startup_receiver(&f, actor, Some(old.incarnation)).await?;
    // A retained retry body, already two minutes old. Presence and the current
    // executor are fresh; only the factual retirement request is historical.
    let issued_at = Utc::now() - chrono::Duration::seconds(120);
    let request = ClosePreviousExecutor {
        version: 1,
        request_id: Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            issued_at.timestamp() as u64,
            issued_at.timestamp_subsec_nanos(),
        )),
        issued_at,
        previous_incarnation: old.incarnation,
        expected: ReceiverFence {
            incarnation: old.incarnation,
            control_epoch: 0,
            local_generation: 1,
        },
        executor_instance_id: current_executor,
        proof: ExecutorClosureProof::ExclusiveProcessLock {
            witness_id: Uuid::now_v7(),
            exclusive_lock_id: Uuid::now_v7(),
            terminated_executor_instance_id: Some(old_executor),
        },
    };
    assert!(matches!(
        f.repo
            .close_previous_connected_executor(
                actor,
                current.incarnation,
                request.clone()
            )
            .await,
        Err(CompanionError::Conflict("receiver_state_unavailable"))
    ));
    f.repo
        .publish_connected_state(
            actor,
            current.incarnation,
            startup_idle(&f, current.incarnation),
        )
        .await?;
    let mut invalid = request.clone();
    invalid.request_id = Uuid::now_v7();
    assert!(
        f.repo
            .close_previous_connected_executor(
                actor,
                current.incarnation,
                invalid
            )
            .await
            .is_err(),
        "request ID and retained issued-at must still agree"
    );
    let mut future = request.clone();
    future.issued_at = Utc::now() + chrono::Duration::seconds(60);
    future.request_id = Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        future.issued_at.timestamp() as u64,
        future.issued_at.timestamp_subsec_nanos(),
    ));
    assert!(
        f.repo
            .close_previous_connected_executor(
                actor,
                current.incarnation,
                future
            )
            .await
            .is_err()
    );
    let facts = f
        .repo
        .close_previous_connected_executor(
            actor,
            current.incarnation,
            request.clone(),
        )
        .await?;
    assert!(facts.authority_retired);
    assert_eq!(
        f.repo
            .close_previous_connected_executor(
                actor,
                current.incarnation,
                request.clone()
            )
            .await?,
        facts
    );
    let saved: serde_json::Value = sqlx::query_scalar("SELECT request FROM companion_executor_closures WHERE owner_id=$1 AND previous_incarnation=$2")
        .bind(f.owner).bind(old.incarnation).fetch_one(&pool).await?;
    assert_eq!(saved, serde_json::to_value(&request)?);
    let mut changed = request;
    changed.issued_at += chrono::Duration::milliseconds(1);
    assert!(matches!(
        f.repo
            .close_previous_connected_executor(
                actor,
                current.incarnation,
                changed
            )
            .await,
        Err(CompanionError::Conflict("executor_closure_changed"))
    ));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_startup_closure_covers_journal_generation_ahead_of_uncommitted_publication(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let actor = f.sibling;
    let (old, old_executor) = startup_receiver(&f, actor, None).await?;
    let old_snapshot = startup_idle(&f, old.incarnation);
    f.repo
        .publish_connected_state(actor, old.incarnation, old_snapshot.clone())
        .await?;
    let (current, current_executor) =
        startup_receiver(&f, actor, Some(old.incarnation)).await?;
    f.repo
        .publish_connected_state(
            actor,
            current.incarnation,
            startup_idle(&f, current.incarnation),
        )
        .await?;
    let request = ClosePreviousExecutor {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        previous_incarnation: old.incarnation,
        expected: ReceiverFence {
            local_generation: old_snapshot.fence.local_generation + 1,
            ..old_snapshot.fence.clone()
        },
        executor_instance_id: current_executor,
        proof: ExecutorClosureProof::ExclusiveProcessLock {
            witness_id: Uuid::now_v7(),
            exclusive_lock_id: Uuid::now_v7(),
            terminated_executor_instance_id: Some(old_executor),
        },
    };
    for terminated in [None, Some(Uuid::now_v7())] {
        let mut invalid = request.clone();
        let ExecutorClosureProof::ExclusiveProcessLock {
            terminated_executor_instance_id,
            ..
        } = &mut invalid.proof;
        *terminated_executor_instance_id = terminated;
        assert!(
            f.repo
                .close_previous_connected_executor(
                    actor,
                    current.incarnation,
                    invalid
                )
                .await
                .is_err()
        );
    }
    let mut future = request.clone();
    future.expected.control_epoch += 1;
    assert!(
        f.repo
            .close_previous_connected_executor(
                actor,
                current.incarnation,
                future
            )
            .await
            .is_err()
    );
    let mut foreign = request.clone();
    foreign.expected.incarnation = f.incarnation;
    assert!(
        f.repo
            .close_previous_connected_executor(
                actor,
                current.incarnation,
                foreign
            )
            .await
            .is_err()
    );
    let facts = f
        .repo
        .close_previous_connected_executor(
            actor,
            current.incarnation,
            request.clone(),
        )
        .await?;
    assert!(facts.authority_retired);
    assert_eq!(
        f.repo
            .close_previous_connected_executor(
                actor,
                current.incarnation,
                request.clone()
            )
            .await?,
        facts
    );
    let retained: ReceiverSnapshot = serde_json::from_value(sqlx::query_scalar::<_,serde_json::Value>("SELECT snapshot FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(old.incarnation).fetch_one(&pool).await?)?;
    assert_eq!(retained, old_snapshot);
    let saved: serde_json::Value = sqlx::query_scalar("SELECT request FROM companion_executor_closures WHERE owner_id=$1 AND previous_incarnation=$2")
        .bind(f.owner).bind(old.incarnation).fetch_one(&pool).await?;
    assert_eq!(saved, serde_json::to_value(&request)?);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_historical_reconciliation_keeps_cross_enrollment_unavailable_without_retirement(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let original_actor = f.sibling;
    let (old, old_executor) =
        startup_receiver(&f, original_actor, None).await?;
    let (middle, middle_executor) =
        startup_receiver(&f, original_actor, Some(old.incarnation)).await?;
    let reenrolled = actor(&pool, f.owner).await?;
    sqlx::query("UPDATE auth_device_sessions SET metadata=jsonb_set(metadata,'{device_id}',$2) WHERE id=(SELECT device_session_id FROM auth_sessions WHERE id=$1)")
        .bind(reenrolled.auth_session_id).bind(serde_json::json!(old.client_device_id)).execute(&pool).await?;
    let (current, _) = startup_receiver(&f, reenrolled, None).await?;
    let issued_at = Utc::now() - Duration::seconds(120);
    let original = ClosePreviousExecutor {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        previous_incarnation: old.incarnation,
        expected: ReceiverFence {
            incarnation: old.incarnation,
            control_epoch: 0,
            local_generation: 1,
        },
        executor_instance_id: middle_executor,
        proof: ExecutorClosureProof::ExclusiveProcessLock {
            witness_id: Uuid::now_v7(),
            exclusive_lock_id: Uuid::now_v7(),
            terminated_executor_instance_id: Some(old_executor),
        },
    };
    let request = ReconcileExecutorClosure {
        request_id: Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            issued_at.timestamp() as u64,
            issued_at.timestamp_subsec_nanos(),
        )),
        issued_at,
        original_endpoint_incarnation: middle.incarnation,
        original_request: original,
        replacement: None,
    };
    let watch_before = watch_snapshot(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .reconcile_connected_executor_closure(
                reenrolled,
                current.incarnation,
                request
            )
            .await,
        Err(CompanionError::NotFound)
    ));
    let counts: (i64,i64) = sqlx::query_as("SELECT (SELECT count(*) FROM companion_closure_attempts WHERE owner_id=$1),(SELECT count(*) FROM companion_executor_closures WHERE owner_id=$1)")
        .bind(f.owner).fetch_one(&pool).await?;
    assert_eq!(
        counts,
        (0, 0),
        "unavailable history is not a closure or retirement fact"
    );
    let still_current: bool = sqlx::query_scalar("SELECT is_current AND NOT withdrawn FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(middle.incarnation).fetch_one(&pool).await?;
    assert!(still_current);
    assert_eq!(watch_snapshot(&pool, f.owner).await?, watch_before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_native_stop_retained_retry_preserves_exact_receipt_and_newer_output(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    executor(&f, f.receiver, f.incarnation).await?;
    f.snapshot.sequence += 1;
    f.snapshot.native_observation_revision = Some(10);
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let mut stopped_snapshot = empty_after(&f.snapshot);
    stopped_snapshot.fence.control_epoch += 1;
    stopped_snapshot.native_observation_revision = Some(1);
    let issued_at = Utc::now() - Duration::seconds(120);
    let request = StoppedReceiverPlayback {
        version: 1,
        request_id: Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            issued_at.timestamp() as u64,
            issued_at.timestamp_subsec_nanos(),
        )),
        issued_at,
        expected: f.snapshot.fence.clone(),
        snapshot: stopped_snapshot.clone(),
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 7,
            drained_through: 7,
        },
    };
    // An already in-flight HTTP publication from the old native generation
    // lands after Stop capture. Its transport cursor overtakes the report, but
    // its native fence still describes exactly the generation that was stopped.
    let mut late = f.snapshot.clone();
    late.sequence = request.snapshot.sequence + 4;
    late.native_observation_revision = Some(11);
    late.position.as_mut().unwrap().event_sequence += 1;
    late.position.as_mut().unwrap().position_ms += 100;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, late.clone())
        .await?;
    assert!(request.snapshot.sequence < late.sequence);
    let late_projection = f
        .repo
        .own_connected_session_projection(f.receiver, &f.corpus, f.incarnation)
        .await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    let mut invalid = request.clone();
    invalid.request_id = Uuid::now_v7();
    assert!(matches!(
        f.repo
            .stop_connected_receiver_playback(
                f.receiver,
                f.incarnation,
                invalid
            )
            .await,
        Err(CompanionError::Invalid("invalid_request"))
    ));
    let mut undrained = request.clone();
    undrained.closed_executor.drained_through -= 1;
    assert!(matches!(
        f.repo
            .stop_connected_receiver_playback(
                f.receiver,
                f.incarnation,
                undrained
            )
            .await,
        Err(CompanionError::Conflict(
            "positive_native_stop_closure_required"
        ))
    ));
    // First factual submission was unavailable for two minutes. No command is
    // reissued: the original observed Stop body is committed exactly once.
    let authority = f
        .repo
        .stop_connected_receiver_playback(
            f.receiver,
            f.incarnation,
            request.clone(),
        )
        .await?;
    assert_eq!(
        authority.control_epoch,
        stopped_snapshot.fence.control_epoch
    );
    assert!(authority.session.is_none());
    let stopped = f
        .repo
        .own_connected_session_projection(f.receiver, &f.corpus, f.incarnation)
        .await?;
    assert!(
        stopped.observation.sequence > late_projection.observation.sequence
    );
    assert_eq!(
        f.repo
            .connected_receiver_enrollment(f.receiver, f.incarnation)
            .await?
            .snapshot_sequence,
        Some(late.sequence),
        "Stop does not consume the original HTTP publisher cursor"
    );
    assert_eq!(stopped.observation.fence, request.snapshot.fence);
    assert_eq!(stopped.observation.state, RuntimeState::Idle);
    assert_eq!(
        stopped.observation.native_observation_revision,
        request.snapshot.native_observation_revision
    );
    let mut newer = f.snapshot.clone();
    newer.sequence = late.sequence + 1;
    newer.fence.control_epoch = stopped_snapshot.fence.control_epoch;
    newer.fence.local_generation = stopped_snapshot.fence.local_generation + 1;
    newer.native_observation_revision = Some(1);
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, newer.clone())
        .await?;
    let current = f
        .repo
        .own_connected_session_projection(f.receiver, &f.corpus, f.incarnation)
        .await?;
    assert!(current.session.is_some());
    // The original success acknowledgement was lost. Its historical readback
    // cannot delete the new active session or rewind observed generation.
    assert_eq!(
        f.repo
            .stop_connected_receiver_playback(
                f.receiver,
                f.incarnation,
                request.clone()
            )
            .await?,
        authority
    );
    let after = f
        .repo
        .own_connected_session_projection(f.receiver, &f.corpus, f.incarnation)
        .await?;
    assert_eq!(after.observation, current.observation);
    assert_eq!(after.session, current.session);
    assert_eq!(after.timeline, current.timeline);
    let stored: serde_json::Value = sqlx::query_scalar("SELECT request FROM companion_native_closures WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    assert_eq!(stored, serde_json::to_value(&request)?);
    let mut changed = request;
    changed.closed_executor.dispatch_barrier += 1;
    changed.closed_executor.drained_through += 1;
    assert!(matches!(
        f.repo
            .stop_connected_receiver_playback(
                f.receiver,
                f.incarnation,
                changed
            )
            .await,
        Err(CompanionError::Conflict("native_closure_changed"))
    ));
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_native_stop_uncommitted_old_report_cannot_retire_newer_generation(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    executor(&f, f.receiver, f.incarnation).await?;
    let mut stopped_snapshot = empty_after(&f.snapshot);
    stopped_snapshot.fence.control_epoch += 1;
    let issued_at = Utc::now() - Duration::seconds(120);
    let request = StoppedReceiverPlayback {
        version: 1,
        request_id: Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            issued_at.timestamp() as u64,
            issued_at.timestamp_subsec_nanos(),
        )),
        issued_at,
        expected: f.snapshot.fence.clone(),
        snapshot: stopped_snapshot.clone(),
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 7,
            drained_through: 7,
        },
    };
    // No Stop report has committed; another output is already authoritative.
    f.snapshot.sequence = stopped_snapshot.sequence + 1;
    f.snapshot.fence.local_generation =
        stopped_snapshot.fence.local_generation + 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let before = f
        .repo
        .own_connected_session_projection(f.receiver, &f.corpus, f.incarnation)
        .await?;
    let watch_before = watch_snapshot(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .stop_connected_receiver_playback(
                f.receiver,
                f.incarnation,
                request
            )
            .await,
        Err(CompanionError::Conflict(
            "positive_native_stop_closure_required"
        ))
    ));
    let after = f
        .repo
        .own_connected_session_projection(f.receiver, &f.corpus, f.incarnation)
        .await?;
    assert_eq!(after.observation, before.observation);
    assert_eq!(after.session, before.session);
    assert_eq!(after.output, before.output);
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_native_closures WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(count, 0);
    assert_eq!(watch_snapshot(&pool, f.owner).await?, watch_before);
    Ok(())
}

async fn passive_quiescence_case(pool: &PgPool, variant: &str) -> Result<()> {
    let mut f = fixture(pool).await?;
    // This table-driven test creates several disposable accounts in one DB.
    // Keep the existing fixture's globally unique library display name scoped.
    sqlx::query("UPDATE libraries SET name='Passive quiescence fixture '||$2 WHERE id=(SELECT library_id FROM movie_references WHERE id=$1)")
        .bind(f.snapshot.context.as_ref().unwrap().media_id().as_uuid()).bind(f.owner.to_string()).execute(pool).await?;
    f.snapshot.native_observation_revision = Some(10);
    let pair = transfer::pair(&mut f).await?;
    // Register exactly this executor's declared local-input fence semantics.
    f.repo
        .register_connected_executor(
            f.receiver,
            f.incarnation,
            RegisterReceiverExecutor {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                executor_instance_id: Uuid::now_v7(),
                reliable_transfer_version: 2,
                passive_quiescence_version: if variant == "legacy" {
                    None
                } else {
                    Some(PASSIVE_QUIESCENCE_VERSION)
                },
            },
        )
        .await?;
    executor(&f, pair.actor, pair.incarnation).await?;
    let session = f
        .repo
        .connected_playback_session(f.controller, &f.corpus, f.grant.grant_id)
        .await?
        .unwrap();
    let mut transfer = transfer::transfer_request(&f, &pair).await?;
    transfer.version = RELIABLE_TRANSFER_VERSION;
    let intent = SubmitReliableTransfer {
        transfer,
        source_session: PlaybackSessionFence {
            id: session.id,
            ownership_revision: session.ownership_revision,
        },
        desired_state: f.snapshot.state,
        track_preferences: SemanticTrackPreferences::from_snapshot(&f.snapshot),
        automatic_source_resume: true,
        replacement: None,
    };
    f.repo
        .submit_reliable_transfer(f.controller, &f.corpus, intent.clone())
        .await?;
    transfer::delivered(&f, &pair, &intent.transfer).await?;
    let descriptor = f
        .repo
        .connected_transfer_preflight(
            pair.actor,
            &f.corpus,
            intent.transfer.operation_id,
        )
        .await?;
    f.repo
        .ready_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            intent.transfer.operation_id,
            ReadyTransferDestination {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                preparation_id: descriptor.preparation_id,
                runtime: pair.snapshot.clone(),
                replaced: None,
            },
        )
        .await?;
    let TransferReply::Quiesce { permit, .. } = f
        .repo
        .authorize_connected_transfer_source(
            f.receiver,
            &f.corpus,
            intent.transfer.operation_id,
            AuthorizeTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                snapshot: f.snapshot.clone(),
            },
        )
        .await?
    else {
        panic!("source permit")
    };
    let mut paused = f.snapshot.clone();
    paused.sequence += 1;
    paused.native_observation_revision = Some(11);
    paused.state = RuntimeState::Paused;
    paused.position.as_mut().unwrap().event_sequence += 1;
    let progress = transfer::heartbeat(pool, &f, &paused).await?;
    let mut packet = QuiescedTransferSource {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        execution_id: permit.execution_id,
        source_queue_revision: intent.transfer.source.expected_queue_revision,
        snapshot: paused.clone(),
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 1,
            drained_through: 1,
        },
        heartbeat: IdentifiedObservation::Ordinary { request: progress },
    };
    let mut newer = paused;
    newer.native_observation_revision =
        Some(if variant == "equal_conflict" { 11 } else { 12 });
    newer.position.as_mut().unwrap().event_sequence += 1;
    match variant {
        "playing" => newer.state = RuntimeState::Playing,
        "seeking" => newer.state = RuntimeState::Seeking,
        "position" => newer.position.as_mut().unwrap().position_ms += 1,
        "duration" => {
            newer.position.as_mut().unwrap().duration_ms = Some(200_000)
        }
        "undrained" => packet.closed_executor.drained_through = 0,
        "execution" => packet.execution_id = Uuid::now_v7(),
        "checkpoint" => {
            if let IdentifiedObservation::Ordinary { request } =
                &mut packet.heartbeat
            {
                request.position_ms += 1;
            }
        }
        "generation" => newer.fence.local_generation += 1,
        _ => {}
    }
    // Simulates the actual passive HTTP/WS position callback overtaking the
    // original immutable quiescence report, not another command or report ID.
    f.repo
        .project_live_playback_state(
            f.receiver,
            f.incarnation,
            consolidation::live_state(&newer, 1),
        )
        .await?;
    if variant == "epoch" {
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
        newer.fence.control_epoch += 1;
        newer.sequence += 1;
        f.repo
            .publish_connected_state(f.receiver, f.incarnation, newer)
            .await?;
    }
    if variant == "owner" {
        sqlx::query("UPDATE companion_playback_sessions SET ownership_revision=ownership_revision+1 WHERE owner_id=$1 AND id=$2")
            .bind(f.owner).bind(intent.source_session.id).execute(pool).await?;
    }
    let before = f
        .repo
        .own_connected_session_projection(f.receiver, &f.corpus, f.incarnation)
        .await?;
    let watch_before = watch_snapshot(pool, f.owner).await?;
    let result = f
        .repo
        .observe_connected_transfer_source(
            f.receiver,
            &f.corpus,
            intent.transfer.operation_id,
            packet.clone(),
        )
        .await;
    if variant == "accepted" {
        let receipt = result?;
        assert_eq!(receipt.state, TransferState::SourcePausedObserved);
        assert_eq!(receipt.source_execution_id, Some(permit.execution_id));
        assert!(!receipt.ownership_committed);
        assert_eq!(
            f.repo
                .observe_connected_transfer_source(
                    f.receiver,
                    &f.corpus,
                    intent.transfer.operation_id,
                    packet.clone()
                )
                .await?,
            receipt,
            "lost acknowledgement reconciles original report"
        );
        packet.closed_executor.dispatch_barrier += 1;
        packet.closed_executor.drained_through += 1;
        assert!(
            f.repo
                .observe_connected_transfer_source(
                    f.receiver,
                    &f.corpus,
                    intent.transfer.operation_id,
                    packet
                )
                .await
                .is_err(),
            "changed original proof never becomes another acknowledgement"
        );
    } else {
        assert!(result.is_err(), "{variant} must remain rejected");
        let receipt = f
            .repo
            .connected_transfer_receipt(
                f.controller,
                &f.corpus,
                intent.transfer.operation_id,
            )
            .await?;
        assert!(
            matches!(
                receipt.state,
                TransferState::SourcePauseAuthorized
                    | TransferState::Superseded
            ),
            "{variant} cannot settle quiescence: {:?}",
            receipt.state
        );
    }
    let after = f
        .repo
        .own_connected_session_projection(f.receiver, &f.corpus, f.incarnation)
        .await?;
    assert_eq!(
        after.observation, before.observation,
        "{variant} must not rewind current observation"
    );
    assert_eq!(
        after.timeline, before.timeline,
        "{variant} must not rewind timeline"
    );
    assert_eq!(after.session, before.session);
    assert_eq!(watch_snapshot(pool, f.owner).await?, watch_before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_opted_in_passive_quiescence_ack_retains_current_status_and_exact_receipt(
    pool: PgPool,
) -> Result<()> {
    passive_quiescence_case(&pool, "accepted").await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reliable_passive_quiescence_old_clients_and_changed_native_or_authority_facts_fail_closed(
    pool: PgPool,
) -> Result<()> {
    for variant in [
        "legacy",
        "playing",
        "seeking",
        "position",
        "duration",
        "equal_conflict",
        "undrained",
        "execution",
        "checkpoint",
        "generation",
        "epoch",
        "owner",
    ] {
        passive_quiescence_case(&pool, variant).await?;
    }
    Ok(())
}
