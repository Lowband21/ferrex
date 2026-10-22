//! Explicit fresh-start authority is independent of protected historical access.
use super::*;

async fn executor(f: &Fixture) -> Result<()> {
    f.repo
        .register_connected_executor(
            f.receiver,
            f.incarnation,
            RegisterReceiverExecutor {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                executor_instance_id: Uuid::now_v7(),
                reliable_transfer_version: 2,
                passive_quiescence_version: None,
            },
        )
        .await?;
    Ok(())
}

async fn uncertain_start(
    pool: &PgPool,
) -> Result<(Fixture, SubmitCommand, CommandReceipt)> {
    let (mut f, media_id) = selected_start::idle_fixture(pool).await?;
    executor(&f).await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::OrdinaryMedia {
                media_id,
                intent: OrdinaryViewingStartIntent::Resume,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    let permit = authorize(&f, &request).await?;
    let unknown = f
        .repo
        .fail_connected_command(
            f.receiver,
            request.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::Unknown,
            },
        )
        .await?;
    assert_eq!(unknown.execution, Execution::Unknown);
    Ok((f, request, unknown))
}

async fn enrollment(
    pool: &PgPool,
    f: &mut Fixture,
    client: Uuid,
) -> Result<()> {
    // A changed fingerprint/enrollment can retain the app's stable client ID.
    let receiver = actor(pool, f.owner).await?;
    sqlx::query("UPDATE auth_device_sessions SET metadata=jsonb_build_object('device_id',$2::text) WHERE id=(SELECT device_session_id FROM auth_sessions WHERE id=$1)")
        .bind(receiver.auth_session_id).bind(client.to_string()).execute(pool).await?;
    let current = f
        .repo
        .register(
            receiver,
            RegisterReceiver {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                expected_incarnation: None,
                platform: ReceiverPlatform::Iced,
                protocol_version: 1,
                supported_actions: vec![],
            },
        )
        .await?;
    f.receiver = receiver;
    f.incarnation = current.incarnation;
    f.snapshot.fence = ReceiverFence {
        incarnation: current.incarnation,
        control_epoch: 0,
        local_generation: 1,
    };
    f.snapshot.sequence = 1;
    f.snapshot.context = None;
    f.snapshot.state = RuntimeState::Idle;
    f.snapshot.position = None;
    f.repo
        .publish_connected_state(
            receiver,
            current.incarnation,
            f.snapshot.clone(),
        )
        .await?;
    executor(f).await?;
    // This controller is authorized now, but cannot read the old controller's
    // private operation history and has no refresh-family relation to it.
    f.controller = actor(pool, f.owner).await?;
    f.selection = f
        .repo
        .select(
            f.controller,
            SelectTarget {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                target_device_session_id: current.device_session_id,
                expected_incarnation: current.incarnation,
            },
        )
        .await?;
    f.grant = f
        .repo
        .connect_selection(
            f.controller,
            ConnectSelection {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                selection_grant_id: f.selection.grant_id,
                expected_revision: f.selection.revision as u64,
            },
        )
        .await?;
    Ok(())
}

fn separate(
    f: &Fixture,
    old: &SubmitCommand,
    sequence: u64,
) -> SubmitSeparatePlayback {
    SubmitSeparatePlayback {
        command: command(f, old.action.clone()),
        blocker_operation_id: old.operation_id,
        expected_blocker_sequence: sequence,
        acknowledge_previous_output_may_continue: true,
    }
}

async fn authority(
    pool: &PgPool,
    owner: Uuid,
    incarnation: Uuid,
) -> Result<(bool, bool, i64)> {
    Ok(sqlx::query_as("SELECT withdrawn,is_current,control_epoch FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2")
        .bind(owner).bind(incarnation).fetch_one(pool).await?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn separate_enrollment_explicit_start_is_atomic_without_historical_or_progress_rights(
    pool: PgPool,
) -> Result<()> {
    let (mut f, old, unknown) = uncertain_start(&pool).await?;
    let old_receiver = f.receiver;
    let old_incarnation = f.incarnation;
    let old_device: Uuid = sqlx::query_scalar(
        "SELECT device_session_id FROM auth_sessions WHERE id=$1",
    )
    .bind(old_receiver.auth_session_id)
    .fetch_one(&pool)
    .await?;
    let client: Uuid = sqlx::query_scalar(
        "SELECT client_device_id FROM companion_receivers WHERE incarnation=$1",
    )
    .bind(old_incarnation)
    .fetch_one(&pool)
    .await?;
    enrollment(&pool, &mut f, client).await?;
    assert_ne!(old_device, f.selection.target.device_session_id);
    let request = separate(&f, &old, unknown.sequence);
    let live = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert!(
        !live
            .blocker
            .unwrap()
            .recovery_actions
            .contains(&PlaybackRecoveryAction::ChooseFreshPlayback)
    );
    let initial_authority = authority(&pool, f.owner, old_incarnation).await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    let progress_before =
        selected_start::retained_watch_facts(&pool, f.owner).await?;
    assert!(
        f.repo
            .submit_separate_connected_playback(
                f.controller,
                &f.corpus,
                request.clone()
            )
            .await
            .is_err(),
        "another fresh enrollment is still a live receiver"
    );
    assert_eq!(
        authority(&pool, f.owner, old_incarnation).await?,
        initial_authority
    );

    sqlx::query("UPDATE companion_receivers SET expires_at=clock_timestamp()-interval '1 minute' WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(old_incarnation).execute(&pool).await?;
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE id=$1")
        .bind(old_receiver.auth_session_id)
        .execute(&pool)
        .await?;
    let current = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert_eq!(
        current.blocker.unwrap().recovery_actions,
        vec![PlaybackRecoveryAction::ChooseFreshPlayback]
    );
    assert!(matches!(
        f.repo
            .connected_command_receipt(f.controller, old.operation_id)
            .await,
        Err(CompanionError::NotFound)
    ));
    assert!(
        matches!(
            f.repo
                .recover_connected_command(
                    f.receiver,
                    &f.corpus,
                    old.operation_id,
                    RecoverCommand {
                        original_auth_session_id: old_receiver.auth_session_id
                    }
                )
                .await,
            Err(CompanionError::NotFound)
        ),
        "new enrollment gains no old auth-family access"
    );

    let old_document: serde_json::Value = sqlx::query_scalar("SELECT document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(old.operation_id).fetch_one(&pool).await?;
    let mut rejected = request.clone();
    rejected.command.action = Action::PlaySelected {
        target: StartTarget::OrdinaryMedia {
            media_id: MediaID::Movie(MovieID(Uuid::now_v7())),
            intent: OrdinaryViewingStartIntent::Resume,
        },
        placement: Placement::Now,
    };
    assert!(
        f.repo
            .submit_separate_connected_playback(
                f.controller,
                &f.corpus,
                rejected
            )
            .await
            .is_err()
    );
    assert_eq!(
        authority(&pool, f.owner, old_incarnation).await?,
        initial_authority
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let consent: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_separate_starts WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(
        consent, 0,
        "failed new admission rolls back consent and authority withdrawal"
    );
    let mut rejected = request.clone();
    rejected.acknowledge_previous_output_may_continue = false;
    assert!(
        f.repo
            .submit_separate_connected_playback(
                f.controller,
                &f.corpus,
                rejected
            )
            .await
            .is_err()
    );
    let foreign_owner = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Foreign separate-start fixture')")
        .bind(foreign_owner).bind(format!("foreign-separate-{foreign_owner}")).execute(&pool).await?;
    let foreign = actor(&pool, foreign_owner).await?;
    let foreign_corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(foreign_owner)
        .await?;
    assert!(matches!(
        f.repo
            .submit_separate_connected_playback(
                foreign,
                &foreign_corpus,
                request.clone()
            )
            .await,
        Err(CompanionError::NotFound)
    ));

    let accepted = f
        .repo
        .submit_separate_connected_playback(
            f.controller,
            &f.corpus,
            request.clone(),
        )
        .await?;
    assert_eq!(accepted.operation_id, request.command.operation_id);
    assert_eq!(accepted.execution, Execution::Pending);
    assert_eq!(
        f.repo
            .submit_separate_connected_playback(
                f.controller,
                &f.corpus,
                request
            )
            .await?,
        accepted
    );
    assert_eq!(
        authority(&pool, f.owner, old_incarnation).await?,
        (true, false, initial_authority.2 + 1)
    );
    let retained: serde_json::Value = sqlx::query_scalar("SELECT document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(old.operation_id).fetch_one(&pool).await?;
    assert_eq!(
        retained, old_document,
        "historical uncertainty is unchanged"
    );
    assert_eq!(
        selected_start::retained_watch_facts(&pool, f.owner).await?,
        progress_before
    );
    let delivered: i64 = sqlx::query_scalar("SELECT count(*) FROM watch_viewings WHERE owner_id=$1 AND device_id=$2 AND NOT playback_closed AND delivery_id IS NOT NULL")
        .bind(f.owner).bind(client).fetch_one(&pool).await?;
    assert_eq!(
        delivered, 0,
        "old delivery authority is fenced without fabricating progress or Stop"
    );
    assert!(matches!(
        f.repo
            .connected_command_receipt(f.controller, old.operation_id)
            .await,
        Err(CompanionError::NotFound)
    ));
    let closures: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_executor_closures WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(closures, 0, "consent is not physical executor closure");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn separate_enrollment_rejects_current_incarnation_and_different_stable_device(
    pool: PgPool,
) -> Result<()> {
    let (mut f, old, unknown) = uncertain_start(&pool).await?;
    let old_incarnation = f.incarnation;
    let before = watch_snapshot(&pool, f.owner).await?;
    let original = authority(&pool, f.owner, old_incarnation).await?;
    assert!(
        f.repo
            .submit_separate_connected_playback(
                f.controller,
                &f.corpus,
                separate(&f, &old, unknown.sequence)
            )
            .await
            .is_err()
    );
    enrollment(&pool, &mut f, Uuid::now_v7()).await?;
    assert!(
        f.repo
            .submit_separate_connected_playback(
                f.controller,
                &f.corpus,
                separate(&f, &old, unknown.sequence)
            )
            .await
            .is_err()
    );
    assert_eq!(authority(&pool, f.owner, old_incarnation).await?, original);
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let consent: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_separate_starts WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(consent, 0);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn separate_enrollment_transfer_withdrawal_keeps_uncertainty_and_never_resumes_old_output(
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
        panic!("source authorization")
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
    let previous = f.incarnation;
    let client: Uuid = sqlx::query_scalar(
        "SELECT client_device_id FROM companion_receivers WHERE incarnation=$1",
    )
    .bind(previous)
    .fetch_one(&pool)
    .await?;
    enrollment(&pool, &mut f, client).await?;
    sqlx::query("UPDATE companion_receivers SET expires_at=clock_timestamp()-interval '1 minute' WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(previous).execute(&pool).await?;
    let before = selected_start::retained_watch_facts(&pool, f.owner).await?;
    let fresh = command(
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
    let separate = SubmitSeparatePlayback {
        command: fresh,
        blocker_operation_id: request.operation_id,
        expected_blocker_sequence: unknown.sequence,
        acknowledge_previous_output_may_continue: true,
    };
    let accepted = f
        .repo
        .submit_separate_connected_playback(
            f.controller,
            &f.corpus,
            separate.clone(),
        )
        .await?;
    assert_eq!(accepted.execution, Execution::Pending);
    assert_eq!(
        f.repo
            .submit_separate_connected_playback(
                f.controller,
                &f.corpus,
                separate
            )
            .await?,
        accepted
    );
    assert_eq!(
        selected_start::retained_watch_facts(&pool, f.owner).await?,
        before
    );
    let document: serde_json::Value = sqlx::query_scalar("SELECT document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    let retained: TransferReceipt =
        serde_json::from_value(document["receipt"].clone())?;
    assert_eq!(retained.state, TransferState::Superseded);
    assert_eq!(retained.source_execution_id, Some(permit.execution_id));
    assert!(
        retained.source_failed_before_effect.is_none()
            && retained.observed.is_none()
    );
    assert_eq!(document["automatic_resume_revoked"], true);
    assert!(
        matches!(
            f.repo
                .connected_transfer_receipt(
                    f.controller,
                    &f.corpus,
                    request.operation_id
                )
                .await,
            Err(CompanionError::NotFound)
        ),
        "current controller gains no old transfer readback"
    );
    let closures: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_executor_closures WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(closures, 0);
    Ok(())
}
