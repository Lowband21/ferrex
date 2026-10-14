use super::*;

fn retirement(f: &Fixture, permit: &ExecutionPermit) -> RetireReceiverCommand {
    RetireReceiverCommand {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        original_auth_session_id: f.receiver.auth_session_id,
        execution_id: permit.execution_id,
        expected: permit.expected.fence.clone(),
        quiescence: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 1,
            drained_through: 1,
        },
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_receiver_retirement_is_receiver_only_same_full_family_and_facts_only(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let c = crypto()?;
    let controller_token = refresh_token(&pool, &c, f.controller).await?;
    let receiver_token = refresh_token(&pool, &c, f.receiver).await?;
    let request = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let permit = authorize(&f, &request).await?;
    let mut retire = retirement(&f, &permit);
    // A positively closed executor may have accepted zero native dispatches.
    retire.quiescence.dispatch_barrier = 0;
    retire.quiescence.drained_through = 0;
    let renewed_controller =
        rotate(&pool, c.clone(), &controller_token).await?;
    let mut controller_claim = retire.clone();
    controller_claim.original_auth_session_id = f.controller.auth_session_id;
    assert!(
        f.repo
            .retire_connected_receiver_command(
                renewed_controller,
                &f.corpus,
                request.operation_id,
                controller_claim
            )
            .await
            .is_err()
    );
    assert!(
        f.repo
            .retire_connected_receiver_command(
                f.receiver,
                &f.corpus,
                request.operation_id,
                retire.clone()
            )
            .await
            .is_err(),
        "controller-only refresh uses local-events; this receiver authority is still live"
    );
    let renewed_receiver = rotate(&pool, c, &receiver_token).await?;
    let before_watch = watch_snapshot(&pool, f.owner).await?;
    let before_queue: serde_json::Value = sqlx::query_scalar("SELECT document FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    let facts = f
        .repo
        .retire_connected_receiver_command(
            renewed_receiver,
            &f.corpus,
            request.operation_id,
            retire.clone(),
        )
        .await?;
    assert!(
        facts.authority_retired
            && facts.requires_fresh_selection
            && facts.effect_unknown
    );
    assert_eq!(facts.receipt.execution, Execution::Superseded);
    assert_eq!(
        facts.receipt.reason.as_deref(),
        Some("retired_authority_effect_unknown")
    );
    assert_eq!(facts.receipt.execution_id, Some(permit.execution_id));
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before_watch);
    let after_queue: serde_json::Value = sqlx::query_scalar("SELECT document FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    assert_eq!(before_queue, after_queue);
    let sequence: i64 = sqlx::query_scalar(
        "SELECT sequence FROM companion_connected_sequences WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(
        f.repo
            .retire_connected_receiver_command(
                renewed_receiver,
                &f.corpus,
                request.operation_id,
                retire.clone()
            )
            .await?,
        facts
    );
    let replay_sequence: i64 = sqlx::query_scalar(
        "SELECT sequence FROM companion_connected_sequences WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(sequence, replay_sequence);
    let mut changed = retire.clone();
    changed.quiescence.executor_instance_id = Uuid::now_v7();
    assert!(
        f.repo
            .retire_connected_receiver_command(
                renewed_receiver,
                &f.corpus,
                request.operation_id,
                changed
            )
            .await
            .is_err()
    );
    assert!(
        f.repo
            .connected_command_receipt(renewed_receiver, request.operation_id)
            .await
            .is_err()
    );
    assert!(
        f.repo
            .observe_connected_command(
                renewed_receiver,
                &f.corpus,
                request.operation_id,
                observed(&f, &permit)
            )
            .await
            .is_err()
    );
    let recovered =
        recover(&f, renewed_receiver, request.operation_id, f.receiver).await?;
    assert_eq!(recovered.last_receipt, facts.receipt);
    assert!(recovered.effect_unknown);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_receiver_retirement_missing_authorization_cannot_create_no_effect_proof(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let c = crypto()?;
    let token = refresh_token(&pool, &c, f.receiver).await?;
    let request = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let renewed = rotate(&pool, c, &token).await?;
    let claim = RetireReceiverCommand {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        original_auth_session_id: f.receiver.auth_session_id,
        execution_id: Uuid::now_v7(),
        expected: f.snapshot.fence.clone(),
        quiescence: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 0,
            drained_through: 0,
        },
    };
    assert!(
        f.repo
            .retire_connected_receiver_command(
                renewed,
                &f.corpus,
                request.operation_id,
                claim
            )
            .await
            .is_err()
    );
    let facts = recover(&f, renewed, request.operation_id, f.receiver).await?;
    assert_eq!(facts.last_receipt.execution, Execution::Pending);
    assert!(facts.effect_unknown);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_receiver_retirement_refuses_wrong_execution_fence_and_incomplete_drain(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let c = crypto()?;
    let token = refresh_token(&pool, &c, f.receiver).await?;
    let request = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let permit = authorize(&f, &request).await?;
    let renewed = rotate(&pool, c, &token).await?;
    let valid = retirement(&f, &permit);
    let before = recover(&f, renewed, request.operation_id, f.receiver).await?;
    let mut cases = vec![];
    let mut bad = valid.clone();
    bad.execution_id = Uuid::now_v7();
    cases.push(bad);
    let mut bad = valid.clone();
    bad.expected.control_epoch += 1;
    cases.push(bad);
    let mut bad = valid.clone();
    bad.expected.local_generation += 1;
    cases.push(bad);
    let mut bad = valid.clone();
    bad.expected.incarnation = Uuid::now_v7();
    cases.push(bad);
    let mut bad = valid.clone();
    bad.quiescence.dispatch_barrier = 2;
    cases.push(bad);
    let mut bad = valid.clone();
    bad.quiescence.dispatch_barrier = u64::MAX;
    bad.quiescence.drained_through = u64::MAX;
    cases.push(bad);
    let mut bad = valid.clone();
    bad.quiescence.witness_id = Uuid::nil();
    cases.push(bad);
    let mut bad = valid.clone();
    bad.quiescence.executor_instance_id = Uuid::nil();
    cases.push(bad);
    for bad in cases {
        assert!(
            f.repo
                .retire_connected_receiver_command(
                    renewed,
                    &f.corpus,
                    request.operation_id,
                    bad
                )
                .await
                .is_err()
        );
    }
    assert_eq!(
        recover(&f, renewed, request.operation_id, f.receiver).await?,
        before
    );
    assert!(
        f.repo
            .retire_connected_receiver_command(
                renewed,
                &f.corpus,
                Uuid::now_v7(),
                valid.clone()
            )
            .await
            .is_err()
    );
    // A shared family on a different captured client still cannot retire.
    sqlx::query("UPDATE auth_device_sessions SET metadata=jsonb_set(metadata,'{device_id}',to_jsonb($2::text)) WHERE id=(SELECT device_session_id FROM auth_sessions WHERE id=$1)")
        .bind(renewed.auth_session_id).bind(Uuid::now_v7().to_string()).execute(&pool).await?;
    assert!(
        f.repo
            .retire_connected_receiver_command(
                renewed,
                &f.corpus,
                request.operation_id,
                valid
            )
            .await
            .is_err()
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_receiver_retirement_preserves_known_observed_and_before_effect_facts(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let c = crypto()?;
    let token = refresh_token(&pool, &c, f.receiver).await?;
    let first = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, first.clone())
        .await?;
    let first_permit = authorize(&f, &first).await?;
    let report = observed(&f, &first_permit);
    let observed_fact = f
        .repo
        .observe_connected_command(
            f.receiver,
            &f.corpus,
            first.operation_id,
            report.clone(),
        )
        .await?;
    f.snapshot = report.snapshot;
    let second = command(&f, Action::SetMuted { muted: true });
    f.repo
        .submit_connected_command(f.controller, &f.corpus, second.clone())
        .await?;
    let second_permit = authorize(&f, &second).await?;
    let before_effect = f
        .repo
        .fail_connected_command(
            f.receiver,
            second.operation_id,
            ReportFailure {
                execution_id: second_permit.execution_id,
                kind: FailureKind::BeforeEffect,
            },
        )
        .await?;
    assert_eq!(before_effect.execution, Execution::FailedBeforeEffect);
    let renewed = rotate(&pool, c, &token).await?;
    let first_close = retirement(&f, &first_permit);
    let mut second_close = retirement(&f, &second_permit);
    second_close.quiescence = first_close.quiescence.clone();
    let first_facts = f
        .repo
        .retire_connected_receiver_command(
            renewed,
            &f.corpus,
            first.operation_id,
            first_close,
        )
        .await?;
    let second_facts = f
        .repo
        .retire_connected_receiver_command(
            renewed,
            &f.corpus,
            second.operation_id,
            second_close,
        )
        .await?;
    assert_eq!(first_facts.receipt, observed_fact);
    assert_eq!(second_facts.receipt, before_effect);
    assert!(!first_facts.effect_unknown && !second_facts.effect_unknown);
    Ok(())
}
