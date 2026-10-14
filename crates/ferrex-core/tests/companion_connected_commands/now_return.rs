use super::*;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_permanent_now_supersedes_return_before_overlapping_stop_and_rolls_back_with_target(
    pool: PgPool,
) -> Result<()> {
    let (mut f, target, _, channel) =
        boundary::finite_oneoff_fixture_target(&pool, true).await?;
    f.repo = f.repo.clone().with_connected_ordinary_replacements();
    f.snapshot.sequence += 1;
    f.snapshot.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 35_000,
        duration_ms: Some(200_000),
    });
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let future = boundary::movie(&pool, &f, 558).await?;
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
    let queued = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let old_token: Uuid = sqlx::query_scalar("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2").bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    let channel_before: serde_json::Value = sqlx::query_scalar(
        "SELECT document FROM channels WHERE owner_id=$1 AND id=$2",
    )
    .bind(f.owner)
    .bind(channel)
    .fetch_one(&pool)
    .await?;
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
    let captured: serde_json::Value = sqlx::query_scalar("SELECT document#>'{now_return,request}' FROM companion_connected_operations WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    let source = authorize(&f, &request).await?;
    assert!(source.prepared.is_none());
    let mut paused = f.snapshot.clone();
    paused.sequence += 1;
    paused.state = RuntimeState::Paused;
    paused.position.as_mut().unwrap().event_sequence += 1;
    let Some(PlaybackContext::Ordinary { binding }) = &paused.context else {
        unreachable!()
    };
    let revision:i64=sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(binding.viewing_id).fetch_one(&pool).await?;
    let stopped = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        binding: binding.clone(),
        local_engine_generation: 13,
        event_sequence: 90,
        position_ms: 35_000,
        duration_ms: Some(200_000),
        terminal: OrdinaryViewingTerminal::Stop,
        expected_viewing_revision: revision as u64,
    };
    let mut runtime = paused.clone();
    runtime.sequence += 1;
    runtime.fence.local_generation += 1;
    runtime.context = None;
    runtime.position = None;
    runtime.state = RuntimeState::Idle;
    let packet = AuthorizeOrdinaryReplacement {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        source_execution_id: source.execution_id,
        source_snapshot: paused,
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 1,
            drained_through: 1,
        },
        stopped: IdentifiedObservation::Ordinary {
            request: stopped.clone(),
        },
        runtime,
    };
    let before = watch_snapshot(&pool, f.owner).await?;
    sqlx::raw_sql("CREATE FUNCTION permanent_now_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='authorized' AND NEW.document->'prepared_start' IS NOT NULL THEN RAISE EXCEPTION 'fixture permanent Now target save failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER permanent_now_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION permanent_now_test_abort();").execute(&pool).await?;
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
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        queued
    );
    assert!(!sqlx::query_scalar::<_,bool>("SELECT consumed_at IS NOT NULL FROM playback_continuations WHERE owner_id=$1 AND token_id=$2").bind(f.owner).bind(old_token).fetch_one(&pool).await?);
    sqlx::raw_sql("DROP TRIGGER permanent_now_test_abort ON companion_connected_operations; DROP FUNCTION permanent_now_test_abort();").execute(&pool).await?;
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
        panic!("target load")
    };
    let after = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(after.entries, queued.entries);
    assert!(after.continuation.is_none());
    let consumed:Uuid=sqlx::query_scalar("SELECT consumed_command_id FROM playback_continuations WHERE owner_id=$1 AND token_id=$2").bind(f.owner).bind(old_token).fetch_one(&pool).await?;
    assert_eq!(captured["command_id"], serde_json::to_value(consumed)?);
    let (phase,fact):(serde_json::Value,serde_json::Value)=sqlx::query_as("SELECT request#>'{request,request}',first_fact FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='suspend'").bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(phase, captured);
    assert_eq!(fact["outcome"], "ReturnSuperseded");
    let close:serde_json::Value=sqlx::query_scalar("SELECT request#>'{request,request}' FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='finish'").bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(close, serde_json::to_value(&stopped)?);
    assert_eq!(
        sqlx::query_scalar::<_, serde_json::Value>(
            "SELECT document FROM channels WHERE owner_id=$1 AND id=$2"
        )
        .bind(f.owner)
        .bind(channel)
        .fetch_one(&pool)
        .await?,
        channel_before
    );
    let committed = watch_snapshot(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .authorize_connected_ordinary_replacement(
                f.receiver,
                &f.corpus,
                request.operation_id,
                packet.clone()
            )
            .await?,
        OrdinaryReplacementReply::Facts { .. }
    ));
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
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
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?
            .entries,
        queued.entries
    );
    Ok(())
}
