use super::*;
use ferrex_core::api::types::channels::*;
use ferrex_core::database::repositories::channels::PostgresChannelRepository;

async fn movie(pool: &PgPool, f: &Fixture, tmdb: i32) -> Result<MediaID> {
    let original: Uuid = sqlx::query_scalar(
        "SELECT library_id FROM movie_references WHERE id=$1",
    )
    .bind(f.snapshot.context.as_ref().unwrap().media_id().as_uuid())
    .fetch_one(pool)
    .await?;
    let id = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'boundary.mkv',100)")
        .bind(file).bind(original).bind(id).bind(format!("/fixture/controls/{id}.mkv")).execute(pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,$4,'Boundary target',1)")
        .bind(id).bind(original).bind(file).bind(tmdb).execute(pool).await?;
    Ok(MediaID::Movie(MovieID(id)))
}
async fn enable(f: &mut Fixture) -> Result<()> {
    f.repo = f.repo.clone().with_connected_queue();
    f.snapshot.sequence += 1;
    for action in [
        ActionKind::PlaySelected,
        ActionKind::QueueRemove,
        ActionKind::QueueMove,
    ] {
        if !f.snapshot.capabilities.actions.contains(&action) {
            f.snapshot.capabilities.actions.push(action)
        }
    }
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    Ok(())
}
async fn enqueue(f: &Fixture, media_id: MediaID) -> Result<()> {
    f.repo
        .submit_connected_command(
            f.controller,
            &f.corpus,
            command(
                f,
                Action::PlaySelected {
                    target: StartTarget::OrdinaryMedia {
                        media_id,
                        intent: OrdinaryViewingStartIntent::ReplayFromBeginning,
                    },
                    placement: Placement::Next,
                },
            ),
        )
        .await?;
    Ok(())
}
async fn eof(pool: &PgPool, f: &Fixture) -> Result<SubmitQueueBoundary> {
    let mut snapshot = f.snapshot.clone();
    snapshot.sequence += 1;
    snapshot.state = RuntimeState::Ended;
    let sample = ConfirmedPosition {
        event_sequence: snapshot
            .position
            .as_ref()
            .map(|p| p.event_sequence + 1)
            .unwrap_or(1),
        position_ms: 200_000,
        duration_ms: Some(200_000),
    };
    snapshot.position = Some(sample.clone());
    let delivery = match snapshot.context.as_ref().unwrap() {
        PlaybackContext::Ordinary { binding } => binding.delivery_id,
        PlaybackContext::FiniteChannel { ticket, .. } => ticket.directive_id,
        _ => unreachable!(),
    };
    let (watch_generation, watch_event): (Option<i64>, Option<i64>) = sqlx::query_as("SELECT local_engine_generation,event_sequence FROM watch_viewings WHERE owner_id=$1 AND delivery_id=$2")
        .bind(f.owner).bind(delivery).fetch_one(pool).await?;
    // Controlled normal-reporter counters are independent of receiver samples.
    let watch_generation = watch_generation.unwrap_or(1) as u64;
    let watch_event = watch_event.unwrap_or(0) as u64 + 1;
    let eof = match snapshot.context.as_ref().unwrap() {
        PlaybackContext::Ordinary { binding } => {
            let revision: i64 = sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
                .bind(f.owner).bind(binding.viewing_id).fetch_one(pool).await?;
            IdentifiedObservation::Ordinary { request: OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(), binding: binding.clone(), local_engine_generation: watch_generation,
                event_sequence: watch_event, position_ms: sample.position_ms, duration_ms: sample.duration_ms,
                terminal: OrdinaryViewingTerminal::Eof, expected_viewing_revision: revision as u64,
            } }
        }
        PlaybackContext::FiniteChannel { ticket, mode_revision, session_revision } => IdentifiedObservation::FiniteChannel { request: ChannelCommandRequest {
            command_id: Uuid::now_v7(), device_id: sqlx::query_scalar("SELECT client_device_id FROM companion_receivers WHERE incarnation=$1").bind(f.incarnation).fetch_one(pool).await?,
            expected_mode_revision: *mode_revision, expected_session_revision: Some(*session_revision), expected_definition_revision: None,
            command: ChannelCommand::Advance { ticket: ticket.clone(), reason: ChannelAdvanceReason::Eof, observation: Some(ChannelPlaybackObservation {
                ticket: ticket.clone(), local_engine_generation: watch_generation,
                event_sequence: watch_event, position_ms: sample.position_ms, duration_ms: sample.duration_ms,
            }) },
        } },
        _ => unreachable!(),
    };
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let now = Utc::now();
    Ok(SubmitQueueBoundary {
        version: 1,
        operation_id: Uuid::now_v7(),
        issued_at: now,
        expires_at: now + Duration::seconds(30),
        expected_queue_revision: queue.revision,
        expected: f.snapshot.expected(),
        snapshot,
        eof,
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 0,
            drained_through: 0,
        },
    })
}
async fn prepare(
    f: &Fixture,
    source: &SubmitQueueBoundary,
) -> Result<(PrepareQueueBoundary, QueueBoundaryReply)> {
    let mut runtime = source.snapshot.clone();
    runtime.sequence += 1;
    runtime.fence.local_generation += 1;
    runtime.context = None;
    runtime.position = None;
    runtime.state = RuntimeState::Idle;
    let request = PrepareQueueBoundary {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        runtime,
    };
    let reply = f
        .repo
        .prepare_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            source.operation_id,
            request.clone(),
        )
        .await?;
    Ok((request, reply))
}
async fn started(
    f: &mut Fixture,
    permit: QueueBoundaryPermit,
    runtime: ReceiverSnapshot,
) -> Result<()> {
    let mut snapshot = runtime;
    snapshot.sequence += 1;
    snapshot.context = Some(permit.prepared.context());
    snapshot.state = RuntimeState::Playing;
    let receipt = f
        .repo
        .observe_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            permit.operation_id,
            ObservedCommand {
                execution_id: permit.execution_id,
                progress: None,
                effect: ObservedEffect::Started {
                    context: snapshot.context.clone().unwrap(),
                    first_position: None,
                },
                snapshot: snapshot.clone(),
            },
        )
        .await?;
    assert_eq!(receipt.state, QueueBoundaryState::Started);
    f.snapshot = snapshot;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_eof_ordinary_start_is_atomic_and_normal_delegate_is_not_reissued(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let target = movie(&pool, &f, 551).await?;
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
                duration_ms: Some(200_000),
                terminal: OrdinaryViewingTerminal::Heartbeat,
                expected_viewing_revision: revision as u64,
            },
        )
        .await?;
    f.snapshot.fence.local_generation = 9;
    f.snapshot.sequence += 1;
    f.snapshot.position.as_mut().unwrap().event_sequence = 101;
    f.snapshot.position.as_mut().unwrap().duration_ms = Some(200_000);
    f.repo = f.repo.clone().with_connected_queue();
    f.snapshot
        .capabilities
        .actions
        .push(ActionKind::PlaySelected);
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    assert!(
        enqueue(&f, target)
            .await
            .unwrap_err()
            .to_string()
            .contains("unsupported_action"),
        "Play now support alone is not a receiver EOF capability"
    );
    enable(&mut f).await?;
    assert!(
        f.repo
            .read_own_connected_queue(f.controller, f.incarnation)
            .await
            .is_err()
    );
    enqueue(&f, target).await?;
    let request = eof(&pool, &f).await?;
    let mut unallocated_epoch = request.clone();
    unallocated_epoch.expected.fence.control_epoch += 1;
    unallocated_epoch.snapshot.fence.control_epoch += 1;
    let before_bad_epoch = watch_snapshot(&pool, f.owner).await?;
    assert!(
        f.repo
            .submit_connected_queue_boundary(
                f.receiver,
                &f.corpus,
                f.incarnation,
                unallocated_epoch
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before_bad_epoch);
    let reply = f
        .repo
        .submit_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            f.incarnation,
            request.clone(),
        )
        .await?;
    assert!(
        matches!(reply, QueueBoundaryReply::AwaitRuntime { receipt } if receipt.eof_accepted)
    );
    assert_eq!(
        f.repo
            .connected_queue_boundary_receipt(f.receiver, request.operation_id)
            .await?
            .state,
        QueueBoundaryState::Selected
    );
    assert!(matches!(
        f.repo
            .submit_connected_queue_boundary(
                f.receiver,
                &f.corpus,
                f.incarnation,
                request.clone()
            )
            .await?,
        QueueBoundaryReply::Facts { .. }
    ));
    let before = watch_snapshot(&pool, f.owner).await?;
    let queue_before = f
        .repo
        .read_connected_queue(f.controller, f.grant.grant_id)
        .await?;
    sqlx::raw_sql("CREATE FUNCTION boundary_test_abort_load() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.kind='queue_boundary' AND NEW.execution='authorized' THEN RAISE EXCEPTION 'fixture boundary save failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER boundary_test_abort_load BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION boundary_test_abort_load();").execute(&pool).await?;
    assert!(prepare(&f, &request).await.is_err());
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .read_connected_queue(f.controller, f.grant.grant_id)
            .await?,
        queue_before
    );
    sqlx::query("DROP TRIGGER boundary_test_abort_load ON companion_connected_operations").execute(&pool).await?;
    let (preparation, reply) = prepare(&f, &request).await?;
    let QueueBoundaryReply::Prepare { permit, .. } = reply else {
        unreachable!()
    };
    assert_eq!(permit.prepared.context().media_id(), target);
    let origin: Uuid = sqlx::query_scalar("SELECT origin_operation_id FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='start'")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(origin, queue_before.entries[0].operation_id);
    assert!(sqlx::query("DELETE FROM companion_connected_operations WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(origin).execute(&pool).await.is_err());
    assert!(
        f.repo
            .read_connected_queue(f.controller, f.grant.grant_id)
            .await?
            .boundary_pending
    );
    assert!(matches!(
        f.repo
            .prepare_connected_queue_boundary(
                f.receiver,
                &f.corpus,
                request.operation_id,
                preparation.clone()
            )
            .await?,
        QueueBoundaryReply::Facts { .. }
    ));
    started(&mut f, permit, preparation.runtime).await?;
    let normal = eof(&pool, &f).await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    assert!(
        matches!(f.repo.submit_connected_queue_boundary(f.receiver, &f.corpus, f.incarnation, normal.clone()).await?, QueueBoundaryReply::AdvanceNormally { receipt } if !receipt.eof_accepted)
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    assert!(matches!(
        f.repo
            .submit_connected_queue_boundary(
                f.receiver,
                &f.corpus,
                f.incarnation,
                normal.clone()
            )
            .await?,
        QueueBoundaryReply::Facts { .. }
    ));
    let mut duplicate = normal.clone();
    duplicate.operation_id = Uuid::now_v7();
    assert!(
        f.repo
            .submit_connected_queue_boundary(
                f.receiver,
                &f.corpus,
                f.incarnation,
                duplicate
            )
            .await
            .is_err()
    );
    let mut later_watermark = normal.clone();
    later_watermark.operation_id = Uuid::now_v7();
    later_watermark.snapshot.sequence += 1;
    later_watermark
        .snapshot
        .position
        .as_mut()
        .unwrap()
        .event_sequence += 1;
    assert!(
        f.repo
            .submit_connected_queue_boundary(
                f.receiver,
                &f.corpus,
                f.incarnation,
                later_watermark
            )
            .await
            .is_err()
    );
    // The normal SDK still owns completion even after a newer real getter and
    // a newly queued item. A new reporter UUID must not capture that item.
    sqlx::query("UPDATE companion_connected_operations SET retained_until=clock_timestamp()-interval '1 day' WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(normal.operation_id).execute(&pool).await?;
    f.snapshot = normal.snapshot.clone();
    f.snapshot.sequence += 1;
    f.snapshot.position.as_mut().unwrap().event_sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    enqueue(&f, target).await?; // also exercises pruning of expired history
    let queued = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let mut another_owner = normal.clone();
    another_owner.operation_id = Uuid::now_v7();
    another_owner.expected = f.snapshot.expected();
    another_owner.expected_queue_revision = queued.revision;
    another_owner.snapshot = f.snapshot.clone();
    let IdentifiedObservation::Ordinary {
        request: another_eof,
    } = &mut another_owner.eof
    else {
        unreachable!()
    };
    another_eof.command_id = Uuid::now_v7();
    another_eof.event_sequence += 1;
    assert!(matches!(
        f.repo
            .submit_connected_queue_boundary(
                f.receiver,
                &f.corpus,
                f.incarnation,
                another_owner
            )
            .await,
        Err(CompanionError::Conflict("eof_boundary_already_selected"))
    ));
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        queued
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let IdentifiedObservation::Ordinary { request } = normal.eof else {
        unreachable!()
    };
    PostgresWatchStatusRepository::new(pool.clone())
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            request.binding.device_id,
            request.binding.viewing_id,
            &request,
        )
        .await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_eof_finite_oneoff_returns_to_retained_next_occurrence(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let second = movie(&pool, &f, 552).await?;
    let oneoff = movie(&pool, &f, 553).await?;
    let first = f.snapshot.context.as_ref().unwrap().media_id();
    let library: Uuid = sqlx::query_scalar(
        "SELECT library_id FROM movie_references WHERE id=$1",
    )
    .bind(first.as_uuid())
    .fetch_one(&pool)
    .await?;
    let Some(PlaybackContext::Ordinary { binding }) =
        f.snapshot.context.as_ref()
    else {
        unreachable!()
    };
    let device = binding.device_id;
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(binding.viewing_id).fetch_one(&pool).await?;
    PostgresWatchStatusRepository::new(pool.clone())
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            device,
            binding.viewing_id,
            &OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                binding: binding.clone(),
                local_engine_generation: f.snapshot.fence.local_generation,
                event_sequence: 1,
                position_ms: 42_000,
                duration_ms: Some(200_000),
                terminal: OrdinaryViewingTerminal::Stop,
                expected_viewing_revision: revision as u64,
            },
        )
        .await?;
    let repository = PostgresChannelRepository::new(pool.clone());
    let preview = repository
        .preview(
            f.owner,
            ChannelPreviewRequest {
                title: "Boundary return".into(),
                library_id: ferrex_model::LibraryId(library),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: vec![first, second],
                },
                policy: ChannelPolicy::default(),
            },
        )
        .await?;
    let definition = repository
        .save(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
        )
        .await?;
    let response = repository
        .command(
            f.owner,
            ChannelCommandRequest {
                command_id: Uuid::now_v7(),
                device_id: device,
                expected_mode_revision: 0,
                expected_session_revision: Some(0),
                expected_definition_revision: Some(definition.revision),
                command: ChannelCommand::Start {
                    channel_id: definition.id,
                },
            },
        )
        .await?;
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    f.snapshot.context = Some(PlaybackContext::FiniteChannel {
        ticket: response.directive.unwrap(),
        mode_revision: response.mode.revision,
        session_revision: response.session.unwrap().revision,
    });
    f.snapshot
        .capabilities
        .contexts
        .push(ContextKind::FiniteChannel);
    enable(&mut f).await?;
    enqueue(&f, oneoff).await?;
    let request = eof(&pool, &f).await?;
    assert!(matches!(
        f.repo
            .submit_connected_queue_boundary(
                f.receiver,
                &f.corpus,
                f.incarnation,
                request.clone()
            )
            .await?,
        QueueBoundaryReply::AwaitRuntime { .. }
    ));
    let queue = f
        .repo
        .read_connected_queue(f.controller, f.grant.grant_id)
        .await?;
    assert_eq!(queue.continuation, Some(ContextKind::FiniteChannel));
    let (preparation, reply) = prepare(&f, &request).await?;
    let QueueBoundaryReply::Prepare { permit, .. } = reply else {
        unreachable!()
    };
    assert_eq!(permit.prepared.context().media_id(), oneoff);
    started(&mut f, permit, preparation.runtime).await?;
    let outgoing = eof(&pool, &f).await?;
    f.repo
        .submit_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            f.incarnation,
            outgoing.clone(),
        )
        .await?;
    let (preparation, reply) = prepare(&f, &outgoing).await?;
    let QueueBoundaryReply::Prepare { permit, .. } = reply else {
        unreachable!()
    };
    assert_eq!(permit.prepared.context().kind(), ContextKind::FiniteChannel);
    assert_eq!(permit.prepared.context().media_id(), second);
    started(&mut f, permit, preparation.runtime).await?;
    let queue = f
        .repo
        .read_connected_queue(f.controller, f.grant.grant_id)
        .await?;
    assert!(queue.entries.is_empty());
    assert!(queue.continuation.is_none());
    assert!(!queue.boundary_pending);
    let session = repository.session(f.owner, definition.id).await?;
    assert_eq!(session.cursor, 1);
    Ok(())
}
