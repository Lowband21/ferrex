use super::*;
use ferrex_core::api::types::channels::*;
use ferrex_core::database::repositories::channels::PostgresChannelRepository;

pub(super) async fn finite(
    pool: &PgPool,
) -> Result<(
    Fixture,
    PostgresChannelRepository,
    ChannelDefinition,
    ChannelPreviewRequest,
)> {
    let (mut f, media) = selected_start::idle_fixture(pool).await?;
    f.repo = f.repo.clone().with_connected_channel_starts();
    f.snapshot
        .capabilities
        .contexts
        .push(ContextKind::FiniteChannel);
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let library: Uuid = sqlx::query_scalar(
        "SELECT library_id FROM movie_references WHERE id=$1",
    )
    .bind(media.as_uuid())
    .fetch_one(pool)
    .await?;
    sqlx::query("UPDATE libraries SET name=$2 WHERE id=$1")
        .bind(library)
        .bind(format!("Channel Start fixture {}", f.owner))
        .execute(pool)
        .await?;
    let draft = ChannelPreviewRequest {
        title: "Connected canonical Start".into(),
        library_id: ferrex_model::LibraryId(library),
        additional_library_ids: vec![],
        source: ChannelSource::Manual {
            media_ids: vec![media],
        },
        policy: ChannelPolicy::default(),
    };
    let channels = PostgresChannelRepository::new(pool.clone());
    let preview = channels.preview(f.owner, draft.clone()).await?;
    let definition = channels
        .save(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
        )
        .await?;
    Ok((f, channels, definition, draft))
}

pub(super) async fn packet(
    f: &Fixture,
    request: &SubmitCommand,
) -> Result<AuthorizeCommand> {
    let page = f
        .repo
        .connected_command_events(f.receiver, f.incarnation, 0)
        .await?;
    let digest = page
        .events
        .iter()
        .find(|e| e.receipt.operation_id == request.operation_id)
        .unwrap()
        .payload_digest
        .clone();
    f.repo
        .connected_command_delivered(
            f.receiver,
            request.operation_id,
            AcknowledgeDelivery {
                payload_digest: digest.clone(),
            },
        )
        .await?;
    let mut snapshot = f.snapshot.clone();
    snapshot.fence.local_generation += 1;
    snapshot.sequence += 1;
    Ok(AuthorizeCommand {
        payload_digest: digest,
        snapshot,
    })
}

pub(super) async fn domain_state(
    pool: &PgPool,
    owner: Uuid,
) -> Result<serde_json::Value> {
    Ok(sqlx::query_scalar("SELECT jsonb_build_object('watch',$2::jsonb,'mode',(SELECT document FROM channel_modes WHERE owner_id=$1),'channels',(SELECT jsonb_agg(document ORDER BY id) FROM channels WHERE owner_id=$1),'receipts',(SELECT jsonb_agg(to_jsonb(r) ORDER BY command_id) FROM channel_receipts r WHERE owner_id=$1),'phases',(SELECT jsonb_agg(to_jsonb(p) ORDER BY operation_id,phase) FROM companion_connected_domain_attempts p WHERE owner_id=$1))")
        .bind(owner).bind(watch_snapshot(pool, owner).await?).fetch_one(pool).await?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_start_preserves_selection_cas_atomic_first_only_load_and_no_load_facts(
    pool: PgPool,
) -> Result<()> {
    let (f, _, definition, _) = finite(&pool).await?;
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
    let authorize = packet(&f, &request).await?;
    let before = domain_state(&pool, f.owner).await?;
    sqlx::raw_sql("CREATE FUNCTION channel_start_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='authorized' THEN RAISE EXCEPTION 'fixture channel Start save failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER channel_start_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION channel_start_test_abort();").execute(&pool).await?;
    assert!(
        f.repo
            .authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                request.operation_id,
                authorize.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(domain_state(&pool, f.owner).await?, before);
    sqlx::raw_sql("DROP TRIGGER channel_start_test_abort ON companion_connected_operations; DROP FUNCTION channel_start_test_abort();").execute(&pool).await?;
    let ChannelStartReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            request.operation_id,
            authorize.clone(),
        )
        .await?
    else {
        panic!("first load")
    };
    let prepared = permit.prepared.as_ref().unwrap();
    let PreparedPlayback::FiniteChannel {
        ticket,
        resume_position_ms,
        initial_viewing_revision,
        ..
    } = prepared
    else {
        panic!("finite preparation")
    };
    assert_eq!(ticket.channel_id, definition.id);
    assert_eq!(*resume_position_ms, ticket.resume_position_ms);
    assert!(*initial_viewing_revision > 0);
    let committed = domain_state(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                request.operation_id,
                authorize.clone()
            )
            .await?,
        ChannelStartReply::Facts {
            outcome: Some(ChannelStartOutcome::Prepared),
            ..
        }
    ));
    assert_eq!(domain_state(&pool, f.owner).await?, committed);
    let mut started = authorize.snapshot.clone();
    started.sequence += 1;
    started.context = Some(prepared.context());
    started.state = RuntimeState::Playing;
    let observed = f
        .repo
        .observe_connected_command(
            f.receiver,
            &f.corpus,
            request.operation_id,
            ObservedCommand {
                execution_id: permit.execution_id,
                progress: None,
                effect: ObservedEffect::Started {
                    context: prepared.context(),
                    first_position: None,
                },
                snapshot: started,
            },
        )
        .await?;
    assert_eq!(observed.execution, Execution::Observed);
    assert_eq!(
        domain_state(&pool, f.owner).await?,
        committed,
        "Started without a normal SDK observation creates no progress"
    );

    // Availability changes produce a canonical factual result, never an empty
    // PlaySelected execution permit or a manufactured playback observation.
    let (f, _, definition, _) = finite(&pool).await?;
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
    let authorize = packet(&f, &request).await?;
    sqlx::query("UPDATE media_files SET is_available=false WHERE library_id=ANY($1::uuid[])").bind(f.corpus.library_ids().iter().map(|i| i.0).collect::<Vec<_>>()).execute(&pool).await?;
    let before = domain_state(&pool, f.owner).await?;
    let mut unsupported = authorize.clone();
    unsupported
        .snapshot
        .capabilities
        .actions
        .retain(|a| *a != ActionKind::PlaySelected);
    assert!(matches!(
        f.repo
            .authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                request.operation_id,
                unsupported
            )
            .await,
        Err(CompanionError::Conflict("unsupported_action"))
    ));
    assert_eq!(domain_state(&pool, f.owner).await?, before);
    let reply = f
        .repo
        .authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            request.operation_id,
            authorize.clone(),
        )
        .await?;
    assert!(matches!(
        reply,
        ChannelStartReply::Facts {
            outcome: Some(ChannelStartOutcome::NeedsAttention),
            receipt: CommandReceipt {
                execution_id: None,
                observed: None,
                ..
            },
            ..
        }
    ));
    let committed = domain_state(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                request.operation_id,
                authorize
            )
            .await?,
        ChannelStartReply::Facts {
            outcome: Some(ChannelStartOutcome::NeedsAttention),
            ..
        }
    ));
    assert_eq!(domain_state(&pool, f.owner).await?, committed);

    // Definition CAS is the original accepted selection, not the latest GET.
    let (f, channels, definition, mut draft) = finite(&pool).await?;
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
    let authorize = packet(&f, &request).await?;
    draft.title = "Changed after selection".into();
    let preview = channels.preview(f.owner, draft).await?;
    channels
        .update(
            f.owner,
            definition.id,
            UpdateChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
                expected_revision: definition.revision,
            },
        )
        .await?;
    let before = domain_state(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                request.operation_id,
                authorize
            )
            .await,
        Err(CompanionError::Conflict("domain_phase_superseded"))
    ));
    assert_eq!(domain_state(&pool, f.owner).await?, before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_no_dispatch_retains_exact_start_atomically_without_progress_or_reissued_load(
    pool: PgPool,
) -> Result<()> {
    let (f, channels, definition, _) = finite(&pool).await?;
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
    let authorization = packet(&f, &request).await?;
    let ChannelStartReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            request.operation_id,
            authorization.clone(),
        )
        .await?
    else {
        panic!("first channel issue")
    };
    let PreparedPlayback::FiniteChannel { ticket, .. } =
        permit.prepared.as_ref().unwrap()
    else {
        unreachable!()
    };
    let viewing: Uuid = sqlx::query_scalar("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND delivery_id=$2")
        .bind(f.owner).bind(ticket.directive_id).fetch_one(&pool).await?;
    let session = channels.session(f.owner, definition.id).await?;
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
    let before = domain_state(&pool, f.owner).await?;
    let report = ReportFailure {
        execution_id: permit.execution_id,
        kind: FailureKind::BeforeEffect,
    };
    sqlx::raw_sql("CREATE FUNCTION channel_hold_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.document#>'{channel_no_dispatch,retained}' IS NOT NULL THEN RAISE EXCEPTION 'fixture channel retention final save'; END IF; RETURN NEW; END $$; CREATE TRIGGER channel_hold_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION channel_hold_test_abort();").execute(&pool).await?;
    assert!(
        f.repo
            .fail_connected_command(
                f.receiver,
                request.operation_id,
                report.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(domain_state(&pool, f.owner).await?, before);
    let failed: Option<serde_json::Value> = sqlx::query_scalar("SELECT document->'replacement_target_before_effect' FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert!(failed.is_none());
    sqlx::raw_sql("DROP TRIGGER channel_hold_test_abort ON companion_connected_operations; DROP FUNCTION channel_hold_test_abort();").execute(&pool).await?;
    let positive = f
        .repo
        .fail_connected_command(
            f.receiver,
            request.operation_id,
            report.clone(),
        )
        .await?;
    assert_eq!(positive.execution, Execution::Unknown);
    let hold: serde_json::Value = sqlx::query_scalar("SELECT document->'channel_no_dispatch' FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(hold["request"]["origin"]["kind"], "start");
    assert_eq!(
        hold["request"]["dispatch_evidence"]["proof"]["operation_id"],
        serde_json::to_value(request.operation_id)?
    );
    assert_eq!(
        hold["request"]["dispatch_evidence"]["proof"]["execution_id"],
        serde_json::to_value(permit.execution_id)?
    );
    assert_eq!(
        hold["request"]["dispatch_evidence"]["proof"]["local_generation"],
        authorization.snapshot.fence.local_generation
    );
    assert_eq!(hold["retained"]["outcome"], "Retained");
    assert!(hold["retained"]["continuation"]["token_id"].is_string());
    let (open, events): (bool,i64) = sqlx::query_as("SELECT NOT playback_closed AND delivery_id IS NULL,(SELECT count(*) FROM watch_events WHERE owner_id=$1) FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(viewing).fetch_one(&pool).await?;
    assert!(open);
    let before_events = before["watch"]["events"]
        .as_array()
        .map(|a| a.len())
        .unwrap_or(0);
    assert_eq!(events as usize, before_events);
    let retained = channels.session(f.owner, definition.id).await?;
    assert_eq!(retained.id, session.id);
    assert_eq!(retained.cursor, session.cursor);
    assert!(retained.ticket.is_none());
    let committed = domain_state(&pool, f.owner).await?;
    assert_eq!(
        f.repo
            .fail_connected_command(f.receiver, request.operation_id, report)
            .await?,
        positive
    );
    assert!(matches!(
        f.repo
            .authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                request.operation_id,
                authorization
            )
            .await?,
        ChannelStartReply::Facts {
            target_failed_before_effect: Some(_),
            ..
        }
    ));
    assert_eq!(domain_state(&pool, f.owner).await?, committed);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_no_dispatch_after_eof_resume_keeps_accepted_eof_and_retains_a_new_open_item(
    pool: PgPool,
) -> Result<()> {
    let (f, next, _, channel) = boundary::finite_oneoff_fixture(&pool).await?;
    let old: Uuid = sqlx::query_scalar("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    let eof = boundary::eof(&pool, &f).await?;
    f.repo
        .submit_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            f.incarnation,
            eof.clone(),
        )
        .await?;
    let (_, reply) = boundary::prepare(&f, &eof).await?;
    let QueueBoundaryReply::Prepare { permit, .. } = reply else {
        unreachable!()
    };
    assert_eq!(permit.prepared.context().media_id(), next);
    let report = ReportFailure {
        execution_id: permit.execution_id,
        kind: FailureKind::BeforeEffect,
    };
    let before_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM watch_events WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    let positive = f
        .repo
        .fail_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            eof.operation_id,
            report.clone(),
        )
        .await?;
    assert!(
        positive.eof_accepted && positive.target_failed_before_effect.is_some()
    );
    assert_eq!(positive.state, QueueBoundaryState::LoadFailedBeforeEffect);
    let hold: serde_json::Value = sqlx::query_scalar("SELECT document->'channel_no_dispatch' FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(eof.operation_id).fetch_one(&pool).await?;
    assert_eq!(hold["request"]["origin"]["kind"], "resume");
    assert_eq!(
        hold["request"]["origin"]["request"]["continuation"]["token_id"],
        serde_json::to_value(old)?
    );
    let new = hold["retained"]["continuation"]["token_id"]
        .as_str()
        .unwrap()
        .parse::<Uuid>()?;
    assert_ne!(new, old);
    assert!(sqlx::query_scalar::<_,bool>("SELECT consumed_at IS NOT NULL FROM playback_continuations WHERE owner_id=$1 AND token_id=$2")
        .bind(f.owner).bind(old).fetch_one(&pool).await?);
    let phase: serde_json::Value = sqlx::query_scalar("SELECT request#>'{request,request}' FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='finish'")
        .bind(f.owner).bind(eof.operation_id).fetch_one(&pool).await?;
    assert_eq!(
        phase["eof"]["request"],
        serde_json::to_value(match &eof.eof {
            IdentifiedObservation::Ordinary { request } => request,
            _ => unreachable!(),
        })?
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM watch_events WHERE owner_id=$1"
        )
        .bind(f.owner)
        .fetch_one(&pool)
        .await?,
        before_events
    );
    let session = PostgresChannelRepository::new(pool.clone())
        .session(f.owner, channel)
        .await?;
    assert_eq!(session.cursor, 1);
    assert!(session.ticket.is_none());
    let committed = domain_state(&pool, f.owner).await?;
    assert_eq!(
        f.repo
            .fail_connected_queue_boundary(
                f.receiver,
                &f.corpus,
                eof.operation_id,
                report
            )
            .await?,
        positive
    );
    assert_eq!(domain_state(&pool, f.owner).await?, committed);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_recovery_after_now_occupied_suspend_retains_and_resumes_in_new_atomic_operation(
    pool: PgPool,
) -> Result<()> {
    let (mut f, next, _, channel) =
        boundary::finite_oneoff_fixture(&pool).await?;
    f.repo = f.repo.clone().with_connected_channel_starts();
    let future = boundary::movie(&pool, &f, 559).await?;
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
    // An actual normal Stop and a newly empty native runtime end the one-off.
    // Its different media does not alter the old channel return's ordinary fence.
    let Some(PlaybackContext::Ordinary { binding }) =
        f.snapshot.context.as_ref()
    else {
        unreachable!()
    };
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(binding.viewing_id).fetch_one(&pool).await?;
    PostgresWatchStatusRepository::new(pool.clone())
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            binding.device_id,
            binding.viewing_id,
            &OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                binding: binding.clone(),
                local_engine_generation: 11,
                event_sequence: 80,
                position_ms: 35_000,
                duration_ms: Some(200_000),
                terminal: OrdinaryViewingTerminal::Stop,
                expected_viewing_revision: revision as u64,
            },
        )
        .await?;
    f.snapshot.context = None;
    f.snapshot.position = None;
    f.snapshot.state = RuntimeState::Idle;
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let original = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::FiniteChannel {
                channel_id: channel,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, original.clone())
        .await?;
    let first_packet = packet(&f, &original).await?;
    let ChannelStartReply::Prepare { permit: first, .. } = f
        .repo
        .authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            original.operation_id,
            first_packet.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    let PreparedPlayback::FiniteChannel {
        ticket: first_ticket,
        ..
    } = first.prepared.as_ref().unwrap()
    else {
        unreachable!()
    };
    assert_eq!(first_ticket.media_id, next);
    let viewing: Uuid = sqlx::query_scalar("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND delivery_id=$2").bind(f.owner).bind(first_ticket.directive_id).fetch_one(&pool).await?;
    let issued = domain_state(&pool, f.owner).await?;
    f.repo
        .fail_connected_command(
            f.receiver,
            original.operation_id,
            ReportFailure {
                execution_id: first.execution_id,
                kind: FailureKind::BeforeEffect,
            },
        )
        .await?;
    assert_eq!(
        domain_state(&pool, f.owner).await?,
        issued,
        "occupied suspend preserves the original first facts and performs no retention write"
    );
    let pending: serde_json::Value = sqlx::query_scalar("SELECT document->'channel_no_dispatch' FROM companion_connected_operations WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(original.operation_id).fetch_one(&pool).await?;
    assert!(pending["retained"].is_null());
    assert_eq!(
        pending["request"]["dispatch_evidence"]["proof"]["execution_id"],
        serde_json::to_value(first.execution_id)?
    );
    let original_phases: serde_json::Value = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(a) ORDER BY phase) FROM companion_connected_domain_attempts a WHERE owner_id=$1 AND operation_id=$2").bind(f.owner).bind(original.operation_id).fetch_one(&pool).await?;
    // A new empty scope is published; the original unused execution stays closed.
    f.snapshot = first_packet.snapshot;
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let old_receipt = f
        .repo
        .connected_command_receipt(f.controller, original.operation_id)
        .await?;
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(queue.entries, queued.entries);
    assert!(queue.continuation.is_none());
    let recovery = SubmitChannelRecovery {
        command: command(
            &f,
            Action::PlaySelected {
                target: StartTarget::FiniteChannel {
                    channel_id: channel,
                },
                placement: Placement::Now,
            },
        ),
        origin_operation_id: original.operation_id,
        expected_origin_sequence: old_receipt.sequence,
        expected_queue_revision: queue.revision,
    };
    // Recovery must pin its exact original before generic retention pruning.
    // This original has only completed Start/supersession facts and no live token.
    sqlx::query("UPDATE companion_connected_operations SET retained_until=clock_timestamp()-interval '1 second' WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(original.operation_id).execute(&pool).await?;
    f.repo
        .submit_connected_channel_recovery(
            f.controller,
            &f.corpus,
            recovery.clone(),
        )
        .await?;
    assert_eq!(sqlx::query_scalar::<_,serde_json::Value>("SELECT jsonb_agg(to_jsonb(a) ORDER BY phase) FROM companion_connected_domain_attempts a WHERE owner_id=$1 AND operation_id=$2")
        .bind(f.owner).bind(original.operation_id).fetch_one(&pool).await?, original_phases);
    assert!(sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND id=$2)")
        .bind(f.owner).bind(original.operation_id).fetch_one(&pool).await?);
    let recovery_packet = packet(&f, &recovery.command).await?;
    let before = domain_state(&pool, f.owner).await?;
    let trigger = format!(
        "CREATE FUNCTION channel_recovery_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.id='{}'::uuid AND NEW.execution='authorized' THEN RAISE EXCEPTION 'fixture recovery final save'; END IF; RETURN NEW; END $$; CREATE TRIGGER channel_recovery_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION channel_recovery_test_abort();",
        recovery.command.operation_id
    );
    sqlx::raw_sql(&trigger).execute(&pool).await?;
    assert!(
        f.repo
            .authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                recovery.command.operation_id,
                recovery_packet.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(domain_state(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        queue
    );
    sqlx::raw_sql("DROP TRIGGER channel_recovery_test_abort ON companion_connected_operations; DROP FUNCTION channel_recovery_test_abort();").execute(&pool).await?;
    let ChannelStartReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            recovery.command.operation_id,
            recovery_packet.clone(),
        )
        .await?
    else {
        panic!("new recovery load")
    };
    let PreparedPlayback::FiniteChannel { ticket, .. } =
        permit.prepared.as_ref().unwrap()
    else {
        unreachable!()
    };
    assert_eq!(ticket.media_id, next);
    assert_eq!(ticket.session_id, first_ticket.session_id);
    assert_eq!(ticket.occurrence_id, first_ticket.occurrence_id);
    assert_ne!(ticket.directive_id, first_ticket.directive_id);
    assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND delivery_id=$2").bind(f.owner).bind(ticket.directive_id).fetch_one(&pool).await?, viewing);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        queue
    );
    assert_eq!(sqlx::query_scalar::<_,serde_json::Value>("SELECT jsonb_agg(to_jsonb(a) ORDER BY phase) FROM companion_connected_domain_attempts a WHERE owner_id=$1 AND operation_id=$2").bind(f.owner).bind(original.operation_id).fetch_one(&pool).await?, original_phases);
    let linked: i64 = sqlx::query_scalar("SELECT count(*) FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase IN ('suspend','resume') AND origin_operation_id=$3 AND first_fact IS NOT NULL").bind(f.owner).bind(recovery.command.operation_id).bind(original.operation_id).fetch_one(&pool).await?;
    assert_eq!(linked, 2);
    let committed = domain_state(&pool, f.owner).await?;
    f.repo
        .submit_connected_channel_recovery(
            f.controller,
            &f.corpus,
            recovery.clone(),
        )
        .await?;
    assert!(matches!(
        f.repo
            .authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                recovery.command.operation_id,
                recovery_packet.clone()
            )
            .await?,
        ChannelStartReply::Facts { .. }
    ));
    assert_eq!(domain_state(&pool, f.owner).await?, committed);
    let mut started = recovery_packet.snapshot;
    started.sequence += 1;
    started.context = Some(permit.prepared.as_ref().unwrap().context());
    started.state = RuntimeState::Playing;
    f.repo
        .observe_connected_command(
            f.receiver,
            &f.corpus,
            recovery.command.operation_id,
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
    assert_eq!(domain_state(&pool, f.owner).await?, committed);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_recovery_saved_inline_hold_uses_new_full_family_and_resume_only(
    pool: PgPool,
) -> Result<()> {
    let (mut f, _, definition, _) = finite(&pool).await?;
    let original = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::FiniteChannel {
                channel_id: definition.id,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, original.clone())
        .await?;
    let first_packet = packet(&f, &original).await?;
    let ChannelStartReply::Prepare { permit: first, .. } = f
        .repo
        .authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            original.operation_id,
            first_packet.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    let PreparedPlayback::FiniteChannel {
        ticket: first_ticket,
        ..
    } = first.prepared.as_ref().unwrap()
    else {
        unreachable!()
    };
    let viewing: Uuid = sqlx::query_scalar("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND delivery_id=$2").bind(f.owner).bind(first_ticket.directive_id).fetch_one(&pool).await?;
    f.repo
        .fail_connected_command(
            f.receiver,
            original.operation_id,
            ReportFailure {
                execution_id: first.execution_id,
                kind: FailureKind::BeforeEffect,
            },
        )
        .await?;
    let original_phases: serde_json::Value = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(a) ORDER BY phase) FROM companion_connected_domain_attempts a WHERE owner_id=$1 AND operation_id=$2").bind(f.owner).bind(original.operation_id).fetch_one(&pool).await?;
    let original_receiver = f.receiver;
    let crypto = recovery::crypto()?;
    let token = recovery::refresh_token(&pool, &crypto, f.receiver).await?;
    let renewed = recovery::rotate(&pool, crypto, &token).await?;
    let known = f
        .repo
        .recover_connected_command(
            renewed,
            &f.corpus,
            original.operation_id,
            RecoverCommand {
                original_auth_session_id: original_receiver.auth_session_id,
            },
        )
        .await?;
    assert!(
        known.target_failed_before_effect.is_some() && known.effect_unknown
    );
    assert!(
        f.repo
            .fail_connected_command(
                renewed,
                original.operation_id,
                ReportFailure {
                    execution_id: first.execution_id,
                    kind: FailureKind::BeforeEffect
                }
            )
            .await
            .is_err()
    );
    let current = f
        .repo
        .register(
            renewed,
            RegisterReceiver {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                expected_incarnation: Some(f.incarnation),
                platform: ReceiverPlatform::AndroidTv,
                protocol_version: 1,
                supported_actions: vec![],
            },
        )
        .await?;
    f.receiver = renewed;
    f.incarnation = current.incarnation;
    f.snapshot = first_packet.snapshot;
    f.snapshot.fence = ReceiverFence {
        incarnation: current.incarnation,
        control_epoch: 0,
        local_generation: 1,
    };
    f.snapshot.sequence = 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let selection = f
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
                selection_grant_id: selection.grant_id,
                expected_revision: selection.revision as u64,
            },
        )
        .await?;
    let old_receipt = f
        .repo
        .connected_command_receipt(f.controller, original.operation_id)
        .await?;
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let recovery = SubmitChannelRecovery {
        command: command(
            &f,
            Action::PlaySelected {
                target: StartTarget::FiniteChannel {
                    channel_id: definition.id,
                },
                placement: Placement::Now,
            },
        ),
        origin_operation_id: original.operation_id,
        expected_origin_sequence: old_receipt.sequence,
        expected_queue_revision: queue.revision,
    };
    f.repo
        .submit_connected_channel_recovery(
            f.controller,
            &f.corpus,
            recovery.clone(),
        )
        .await?;
    let authorization = packet(&f, &recovery.command).await?;
    let ChannelStartReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            recovery.command.operation_id,
            authorization.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    let PreparedPlayback::FiniteChannel { ticket, .. } =
        permit.prepared.as_ref().unwrap()
    else {
        unreachable!()
    };
    assert_eq!(ticket.media_id, first_ticket.media_id);
    assert_eq!(ticket.occurrence_id, first_ticket.occurrence_id);
    assert_eq!(ticket.session_id, first_ticket.session_id);
    assert_ne!(ticket.directive_id, first_ticket.directive_id);
    assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND delivery_id=$2").bind(f.owner).bind(ticket.directive_id).fetch_one(&pool).await?, viewing);
    let phases: Vec<String> = sqlx::query_scalar("SELECT phase FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND origin_operation_id=$3 ORDER BY phase")
        .bind(f.owner).bind(recovery.command.operation_id).bind(original.operation_id).fetch_all(&pool).await?;
    assert_eq!(phases, vec!["resume"]);
    assert_eq!(sqlx::query_scalar::<_,serde_json::Value>("SELECT jsonb_agg(to_jsonb(a) ORDER BY phase) FROM companion_connected_domain_attempts a WHERE owner_id=$1 AND operation_id=$2").bind(f.owner).bind(original.operation_id).fetch_one(&pool).await?, original_phases);
    let committed = domain_state(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                recovery.command.operation_id,
                authorization
            )
            .await?,
        ChannelStartReply::Facts { .. }
    ));
    assert_eq!(domain_state(&pool, f.owner).await?, committed);
    Ok(())
}

async fn busy_channel_fixture(
    pool: &PgPool,
) -> Result<(Fixture, Uuid, MediaID)> {
    let (mut f, next, _, channel) =
        boundary::finite_oneoff_fixture(pool).await?;
    f.repo = f
        .repo
        .clone()
        .with_connected_channel_starts()
        .with_connected_ordinary_replacements();
    f.snapshot.sequence += 1;
    f.snapshot.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 35_000,
        duration_ms: Some(200_000),
    });
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    Ok((f, channel, next))
}
pub(super) async fn busy_channel_packet(
    pool: &PgPool,
    f: &Fixture,
    request: &SubmitCommand,
) -> Result<AuthorizeOrdinaryReplacement> {
    let source = authorize(f, request).await?;
    assert!(source.prepared.is_none());
    let mut paused = f.snapshot.clone();
    paused.sequence += 1;
    paused.state = RuntimeState::Paused;
    paused.position.as_mut().unwrap().event_sequence += 1;
    let Some(PlaybackContext::Ordinary { binding }) = &paused.context else {
        unreachable!()
    };
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(binding.viewing_id).fetch_one(pool).await?;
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
    Ok(AuthorizeOrdinaryReplacement {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        source_execution_id: source.execution_id,
        source_snapshot: paused,
        stopped: IdentifiedObservation::Ordinary { request: stopped },
        runtime,
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 1,
            drained_through: 1,
        },
    })
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_busy_ordinary_channel_now_commits_stop_supersession_and_canonical_start_with_first_only_load(
    pool: PgPool,
) -> Result<()> {
    let (f, channel, next) = busy_channel_fixture(&pool).await?;
    let future = boundary::movie(&pool, &f, 560).await?;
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
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::FiniteChannel {
                channel_id: channel,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let packet = busy_channel_packet(&pool, &f, &request).await?;
    let before = domain_state(&pool, f.owner).await?;
    sqlx::raw_sql("CREATE FUNCTION busy_channel_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='authorized' AND NEW.document->'prepared_start' IS NOT NULL THEN RAISE EXCEPTION 'fixture busy channel final save'; END IF; RETURN NEW; END $$; CREATE TRIGGER busy_channel_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION busy_channel_test_abort();").execute(&pool).await?;
    assert!(
        f.repo
            .authorize_connected_channel_replacement(
                f.receiver,
                &f.corpus,
                request.operation_id,
                packet.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(domain_state(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        queue
    );
    sqlx::raw_sql("DROP TRIGGER busy_channel_test_abort ON companion_connected_operations; DROP FUNCTION busy_channel_test_abort();").execute(&pool).await?;
    let ChannelStartReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_channel_replacement(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        )
        .await?
    else {
        panic!("canonical channel load")
    };
    let prepared = permit.prepared.as_ref().unwrap();
    let PreparedPlayback::FiniteChannel { ticket, .. } = prepared else {
        unreachable!()
    };
    assert_eq!(ticket.media_id, next);
    assert_ne!(permit.execution_id, packet.source_execution_id);
    let after = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(after.entries, queue.entries);
    assert!(after.continuation.is_none());
    let close: serde_json::Value = sqlx::query_scalar("SELECT request#>'{request,request}' FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='finish'").bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    let IdentifiedObservation::Ordinary { request: stopped } = &packet.stopped
    else {
        unreachable!()
    };
    assert_eq!(close, serde_json::to_value(stopped)?);
    let committed = domain_state(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .authorize_connected_channel_replacement(
                f.receiver,
                &f.corpus,
                request.operation_id,
                packet.clone()
            )
            .await?,
        ChannelStartReply::Facts {
            outcome: Some(ChannelStartOutcome::Prepared),
            ..
        }
    ));
    assert_eq!(domain_state(&pool, f.owner).await?, committed);
    let mut started = packet.runtime;
    started.sequence += 1;
    started.context = Some(prepared.context());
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
                    context: prepared.context(),
                    first_position: None,
                },
                snapshot: started,
            },
        )
        .await?;
    assert_eq!(domain_state(&pool, f.owner).await?, committed);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_busy_ordinary_channel_now_no_load_keeps_source_stop_and_canonical_attention_facts(
    pool: PgPool,
) -> Result<()> {
    let (f, channel, next) = busy_channel_fixture(&pool).await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::FiniteChannel {
                channel_id: channel,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let packet = busy_channel_packet(&pool, &f, &request).await?;
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(next.as_uuid())
        .execute(&pool)
        .await?;
    let reply = f
        .repo
        .authorize_connected_channel_replacement(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        )
        .await?;
    assert!(matches!(
        reply,
        ChannelStartReply::Facts {
            outcome: Some(ChannelStartOutcome::NeedsAttention),
            receipt: CommandReceipt {
                execution: Execution::Observed,
                observed: None,
                ..
            },
            ..
        }
    ));
    let IdentifiedObservation::Ordinary { request: stopped } = &packet.stopped
    else {
        unreachable!()
    };
    assert!(sqlx::query_scalar::<_,bool>("SELECT playback_closed FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(stopped.binding.viewing_id).fetch_one(&pool).await?);
    let committed = domain_state(&pool, f.owner).await?;
    assert_eq!(
        f.repo
            .authorize_connected_channel_replacement(
                f.receiver,
                &f.corpus,
                request.operation_id,
                packet
            )
            .await?,
        reply
    );
    assert_eq!(domain_state(&pool, f.owner).await?, committed);
    Ok(())
}
