use super::*;

pub(super) async fn idle_fixture(pool: &PgPool) -> Result<(Fixture, MediaID)> {
    let mut f = fixture(pool).await?;
    let Some(PlaybackContext::Ordinary { binding }) =
        f.snapshot.context.clone()
    else {
        unreachable!()
    };
    let media = binding.media_id;
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(binding.viewing_id).fetch_one(pool).await?;
    PostgresWatchStatusRepository::new(pool.clone())
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            binding.device_id,
            binding.viewing_id,
            &OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                binding,
                local_engine_generation: f.snapshot.fence.local_generation,
                event_sequence: 1,
                position_ms: 42_000,
                duration_ms: Some(200_000),
                terminal: OrdinaryViewingTerminal::Stop,
                expected_viewing_revision: revision as u64,
            },
        )
        .await?;
    f.repo = f.repo.clone().with_connected_idle_starts();
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    f.snapshot.context = None;
    f.snapshot.position = None;
    f.snapshot.state = RuntimeState::Idle;
    f.snapshot
        .capabilities
        .actions
        .push(ActionKind::PlaySelected);
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    Ok((f, media))
}

fn selected(
    f: &Fixture,
    media_id: MediaID,
    intent: OrdinaryViewingStartIntent,
) -> SubmitCommand {
    command(
        f,
        Action::PlaySelected {
            target: StartTarget::OrdinaryMedia { media_id, intent },
            placement: Placement::Now,
        },
    )
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_selected_idle_positive_no_dispatch_cancels_only_issuance_and_allows_explicit_start(
    pool: PgPool,
) -> Result<()> {
    let (mut f, media) = idle_fixture(&pool).await?;
    let request = selected(&f, media, OrdinaryViewingStartIntent::Resume);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    // Treat the first authorization response as lost. The receiver reconciles
    // only its execution ID; cancellation needs no reminted public Prepared.
    drop(authorize(&f, &request).await?);
    let issued = f
        .repo
        .connected_command_receipt(f.receiver, request.operation_id)
        .await?;
    let execution_id = issued.execution_id.unwrap();
    let original_fact: serde_json::Value = sqlx::query_scalar("SELECT first_fact FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='start'")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    let original_viewing: Uuid =
        serde_json::from_value(original_fact["binding"]["viewing_id"].clone())?;
    let resume_before: serde_json::Value = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(w)) FROM user_watch_progress w WHERE user_id=$1")
        .bind(f.owner).fetch_one(&pool).await?;
    let count_before: i64 = sqlx::query_scalar("SELECT COALESCE(sum(count_contribution),0)::bigint FROM watch_events WHERE owner_id=$1")
        .bind(f.owner).fetch_one(&pool).await?;
    let uncertain = f
        .repo
        .fail_connected_command(
            f.receiver,
            request.operation_id,
            ReportFailure {
                execution_id,
                kind: FailureKind::Unknown,
            },
        )
        .await?;
    assert_eq!(uncertain.execution, Execution::Unknown);
    let still_open: bool = sqlx::query_scalar("SELECT NOT playback_closed FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(original_viewing).fetch_one(&pool).await?;
    assert!(still_open);
    let before = watch_snapshot(&pool, f.owner).await?;
    let positive = ReportFailure {
        execution_id,
        kind: FailureKind::BeforeEffect,
    };
    // The outer receipt failure follows actual domain cancellation and must
    // roll its close, receipt, private attempt and command fact back together.
    sqlx::raw_sql("CREATE FUNCTION connected_test_abort_cancelled_start() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.document#>'{start_cancellation,receipt}' IS NOT NULL AND NEW.document#>'{start_cancellation,receipt}' <> 'null'::jsonb THEN RAISE EXCEPTION 'fixture cancellation save failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER connected_test_abort_cancelled_start BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION connected_test_abort_cancelled_start();")
        .execute(&pool).await?;
    assert!(
        f.repo
            .fail_connected_command(
                f.receiver,
                request.operation_id,
                positive.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .connected_command_receipt(f.receiver, request.operation_id)
            .await?,
        uncertain
    );
    sqlx::query("DROP TRIGGER connected_test_abort_cancelled_start ON companion_connected_operations").execute(&pool).await?;
    let failed = f
        .repo
        .fail_connected_command(
            f.receiver,
            request.operation_id,
            positive.clone(),
        )
        .await?;
    assert_eq!(failed.execution, Execution::FailedBeforeEffect);
    let closed: (bool, Option<Uuid>) = sqlx::query_as("SELECT playback_closed,delivery_id FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(original_viewing).fetch_one(&pool).await?;
    assert_eq!(closed, (true, None));
    let cancel: serde_json::Value = sqlx::query_scalar("SELECT document->'start_cancellation' FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(
        cancel["request"]["start_command_id"],
        original_fact["command_id"]
    );
    assert_eq!(
        cancel["receipt"]["viewing_id"],
        serde_json::json!(original_viewing)
    );
    let after = watch_snapshot(&pool, f.owner).await?;
    assert_eq!(
        f.repo
            .fail_connected_command(f.receiver, request.operation_id, positive)
            .await?,
        failed
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, after);
    let next = selected(&f, media, OrdinaryViewingStartIntent::Resume);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, next.clone())
        .await?;
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    let permit = authorize(&f, &next).await?;
    let Some(PreparedPlayback::Ordinary {
        binding,
        resume_position_ms,
        ..
    }) = permit.prepared
    else {
        unreachable!()
    };
    assert_ne!(binding.viewing_id, original_viewing);
    assert_eq!(resume_position_ms, 42_000);
    let resume_after: serde_json::Value = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(w)) FROM user_watch_progress w WHERE user_id=$1")
        .bind(f.owner).fetch_one(&pool).await?;
    assert_eq!(resume_after, resume_before);
    let count_after: i64 = sqlx::query_scalar("SELECT COALESCE(sum(count_contribution),0)::bigint FROM watch_events WHERE owner_id=$1")
        .bind(f.owner).fetch_one(&pool).await?;
    assert_eq!(count_after, count_before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_selected_idle_resume_is_one_shot_and_started_uses_actual_progress(
    pool: PgPool,
) -> Result<()> {
    let (mut f, media) = idle_fixture(&pool).await?;
    let visible = f
        .repo
        .read_connected_state(f.controller, f.grant.grant_id)
        .await?
        .unwrap();
    assert_eq!(visible.capabilities.actions, vec![ActionKind::PlaySelected]);
    let request = selected(&f, media, OrdinaryViewingStartIntent::Resume);
    let accepted = f
        .repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    assert_eq!(accepted.execution, Execution::Pending);
    // This fixture supplies an actual new empty-runtime identity. It is not
    // evidence that either platform's native allocation port is implemented.
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    f.snapshot.capabilities.contexts.clear();
    let before_unsupported = watch_snapshot(&pool, f.owner).await?;
    assert!(
        authorize(&f, &request)
            .await
            .unwrap_err()
            .to_string()
            .contains("unsupported_context")
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before_unsupported);
    f.snapshot.capabilities.contexts.push(ContextKind::Ordinary);
    let permit = authorize(&f, &request).await?;
    assert_eq!(permit.expected, f.snapshot.expected());
    let Some(PreparedPlayback::Ordinary {
        binding,
        initial_viewing_revision,
        resume_position_ms,
    }) = &permit.prepared
    else {
        unreachable!()
    };
    assert_eq!(*resume_position_ms, 42_000);
    assert_eq!(binding.media_id, media);
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(binding.viewing_id).fetch_one(&pool).await?;
    assert_eq!(*initial_viewing_revision, revision as u64);
    let fact: (Uuid, serde_json::Value, serde_json::Value) = sqlx::query_as("SELECT receipt_command_id,request,first_fact FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='start'")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(
        fact.1["request"]["device_id"],
        serde_json::json!(binding.device_id)
    );
    assert_eq!(
        fact.2["initial_viewing_revision"],
        serde_json::json!(revision)
    );
    let facts = f
        .repo
        .connected_command_receipt(f.controller, request.operation_id)
        .await?;
    assert_eq!(facts.execution, Execution::Authorized);
    assert!(
        authorize(&f, &request)
            .await
            .unwrap_err()
            .to_string()
            .contains("execution_already_authorized")
    );
    let context = PlaybackContext::Ordinary {
        binding: binding.clone(),
    };
    let actual = ConfirmedPosition {
        event_sequence: 1,
        position_ms: 12_345,
        duration_ms: Some(100_000),
    };
    let mut snapshot = f.snapshot.clone();
    snapshot.sequence += 1;
    snapshot.context = Some(context.clone());
    snapshot.position = Some(actual.clone());
    snapshot.state = RuntimeState::Playing;
    let report = ObservedCommand {
        execution_id: permit.execution_id,
        snapshot: snapshot.clone(),
        effect: ObservedEffect::Started {
            context,
            first_position: Some(actual.clone()),
        },
        progress: Some(IdentifiedObservation::Ordinary {
            request: OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                binding: binding.clone(),
                local_engine_generation: snapshot.fence.local_generation,
                event_sequence: actual.event_sequence,
                position_ms: actual.position_ms,
                duration_ms: actual.duration_ms,
                terminal: OrdinaryViewingTerminal::Heartbeat,
                expected_viewing_revision: *initial_viewing_revision,
            },
        }),
    };
    // Passive status and requested hint cannot certify a prepared load.
    assert!(
        f.repo
            .publish_connected_state(
                f.receiver,
                f.incarnation,
                snapshot.clone()
            )
            .await
            .is_err()
    );
    let before = watch_snapshot(&pool, f.owner).await?;
    let mut invented = report.clone();
    if let ObservedEffect::Started {
        first_position: Some(p),
        ..
    } = &mut invented.effect
    {
        p.position_ms = *resume_position_ms;
    }
    assert!(
        f.repo
            .observe_connected_command(
                f.receiver,
                &f.corpus,
                request.operation_id,
                invented
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let receipt = f
        .repo
        .observe_connected_command(
            f.receiver,
            &f.corpus,
            request.operation_id,
            report.clone(),
        )
        .await?;
    assert_eq!(receipt.execution, Execution::Observed);
    assert_eq!(
        f.repo
            .read_connected_state(f.controller, f.grant.grant_id)
            .await?
            .unwrap()
            .position,
        Some(actual)
    );
    let committed = watch_snapshot(&pool, f.owner).await?;
    assert_eq!(
        f.repo
            .observe_connected_command(
                f.receiver,
                &f.corpus,
                request.operation_id,
                report
            )
            .await?,
        receipt
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    assert_eq!(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, request)
            .await?,
        receipt
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_selected_idle_start_rolls_back_domain_and_permit_together(
    pool: PgPool,
) -> Result<()> {
    let (mut f, media) = idle_fixture(&pool).await?;
    let request =
        selected(&f, media, OrdinaryViewingStartIntent::ReplayFromBeginning);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    // An old or guessed unchanged generation cannot be used for a new load.
    assert!(authorize(&f, &request).await.is_err());
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    sqlx::raw_sql("CREATE FUNCTION connected_test_abort_start() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='authorized' THEN RAISE EXCEPTION 'fixture start save failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER connected_test_abort_start BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION connected_test_abort_start();")
        .execute(&pool).await?;
    assert!(authorize(&f, &request).await.is_err());
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let phases: i64 = sqlx::query_scalar("SELECT count(*) FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(phases, 0);
    let facts = f
        .repo
        .connected_command_receipt(f.controller, request.operation_id)
        .await?;
    assert_eq!(facts.execution, Execution::Pending);
    assert!(facts.execution_id.is_none());
    sqlx::query("DROP TRIGGER connected_test_abort_start ON companion_connected_operations").execute(&pool).await?;
    let permit = authorize(&f, &request).await?;
    assert!(matches!(
        permit.prepared,
        Some(PreparedPlayback::Ordinary {
            resume_position_ms: 0,
            ..
        })
    ));
    assert_eq!(
        f.repo
            .connected_command_receipt(f.controller, request.operation_id)
            .await?
            .execution,
        Execution::Authorized
    );
    Ok(())
}
