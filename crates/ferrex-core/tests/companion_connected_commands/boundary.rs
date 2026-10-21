use super::*;
use ferrex_core::api::types::channels::*;
use ferrex_core::database::repositories::channels::PostgresChannelRepository;

pub(super) async fn movie(
    pool: &PgPool,
    f: &Fixture,
    tmdb: i32,
) -> Result<MediaID> {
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
pub(super) async fn eof(
    pool: &PgPool,
    f: &Fixture,
) -> Result<SubmitQueueBoundary> {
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
        PlaybackContext::PersonalChannel { ticket, .. } => {
            ticket.ticket.directive_id
        }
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
        PlaybackContext::PersonalChannel { ticket, mode_revision, session_revision } => IdentifiedObservation::PersonalChannel { request: PersonalChannelCommandRequest {
            command_id: Uuid::now_v7(), device_id: sqlx::query_scalar("SELECT client_device_id FROM companion_receivers WHERE incarnation=$1").bind(f.incarnation).fetch_one(pool).await?,
            expected_mode_revision: *mode_revision, expected_session_revision: Some(*session_revision), expected_definition_revision: None,
            command: PersonalChannelCommand::CompleteItem { ticket: ticket.clone(), reason: PersonalCompletionReason::Eof, observation: PersonalChannelPlaybackObservation {
                ticket: ticket.clone(), local_engine_generation: watch_generation, event_sequence: watch_event,
                position_ms: sample.position_ms, duration_ms: sample.duration_ms,
            } },
        } },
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
pub(super) async fn prepare(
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
pub(super) async fn started(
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

pub(super) async fn finite_oneoff_fixture(
    pool: &PgPool,
) -> Result<(Fixture, MediaID, MediaID, Uuid)> {
    finite_oneoff_fixture_target(pool, false).await
}
pub(super) async fn finite_oneoff_fixture_target(
    pool: &PgPool,
    overlap: bool,
) -> Result<(Fixture, MediaID, MediaID, Uuid)> {
    let mut f = fixture(pool).await?;
    let first = f.snapshot.context.as_ref().unwrap().media_id();
    let second = movie(pool, &f, 552).await?;
    let oneoff = if overlap {
        first
    } else {
        movie(pool, &f, 553).await?
    };
    let library: Uuid = sqlx::query_scalar(
        "SELECT library_id FROM movie_references WHERE id=$1",
    )
    .bind(first.as_uuid())
    .fetch_one(pool)
    .await?;
    let Some(PlaybackContext::Ordinary { binding }) =
        f.snapshot.context.as_ref()
    else {
        unreachable!()
    };
    let device = binding.device_id;
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(binding.viewing_id).fetch_one(pool).await?;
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
    Ok((f, second, oneoff, definition.id))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_eof_finite_oneoff_returns_to_retained_next_occurrence(
    pool: PgPool,
) -> Result<()> {
    let (mut f, second, _oneoff, channel) =
        finite_oneoff_fixture(&pool).await?;
    let session_before = f
        .repo
        .own_connected_playback_authority(f.receiver, f.incarnation)
        .await?
        .session
        .unwrap();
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
    let session = PostgresChannelRepository::new(pool.clone())
        .session(f.owner, channel)
        .await?;
    assert_eq!(session.cursor, 1);
    let session_after = f
        .repo
        .own_connected_playback_authority(f.receiver, f.incarnation)
        .await?
        .session
        .unwrap();
    assert_eq!(session_after, session_before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_boundary_no_dispatch_cancels_only_target_atomically_and_keeps_accepted_eof(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let target = movie(&pool, &f, 554).await?;
    enable(&mut f).await?;
    enqueue(&f, target).await?;
    let request = eof(&pool, &f).await?;
    f.repo
        .submit_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            f.incarnation,
            request.clone(),
        )
        .await?;
    let (preparation, reply) = prepare(&f, &request).await?;
    let QueueBoundaryReply::Prepare { permit, .. } = reply else {
        panic!("load authorization")
    };
    let PreparedPlayback::Ordinary { binding, .. } = &permit.prepared else {
        unreachable!()
    };
    let unknown = f
        .repo
        .fail_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            request.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::Unknown,
            },
        )
        .await?;
    assert_eq!(unknown.state, QueueBoundaryState::LoadUnknown);
    assert!(
        unknown.eof_accepted && unknown.target_failed_before_effect.is_none()
    );
    let before = watch_snapshot(&pool, f.owner).await?;
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let failure = ReportFailure {
        execution_id: permit.execution_id,
        kind: FailureKind::BeforeEffect,
    };
    sqlx::raw_sql("CREATE FUNCTION boundary_failure_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.kind='queue_boundary' AND NEW.document#>'{start_cancellation,receipt}' IS NOT NULL AND NEW.document#>'{start_cancellation,receipt}'<>'null'::jsonb THEN RAISE EXCEPTION 'fixture boundary cancellation final save failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER boundary_failure_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION boundary_failure_test_abort();").execute(&pool).await?;
    assert!(
        f.repo
            .fail_connected_queue_boundary(
                f.receiver,
                &f.corpus,
                request.operation_id,
                failure.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        queue
    );
    sqlx::raw_sql("DROP TRIGGER boundary_failure_test_abort ON companion_connected_operations; DROP FUNCTION boundary_failure_test_abort();").execute(&pool).await?;
    let receipt = f
        .repo
        .fail_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            request.operation_id,
            failure.clone(),
        )
        .await?;
    assert_eq!(receipt.state, QueueBoundaryState::LoadFailedBeforeEffect);
    assert!(receipt.eof_accepted);
    assert_eq!(
        receipt.target_failed_before_effect,
        Some(ReplacementTargetBeforeEffect {
            execution_id: permit.execution_id,
            expected: permit.expected.fence.clone()
        })
    );
    let (closed, delivery, generation): (bool, Option<Uuid>, i64) = sqlx::query_as("SELECT playback_closed,delivery_id,server_generation FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(binding.viewing_id).fetch_one(&pool).await?;
    assert!(
        closed
            && delivery.is_none()
            && generation > binding.server_generation as i64
    );
    let committed = watch_snapshot(&pool, f.owner).await?;
    assert_eq!(
        f.repo
            .fail_connected_queue_boundary(
                f.receiver,
                &f.corpus,
                request.operation_id,
                failure
            )
            .await?,
        receipt
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    let mut impossible = preparation.runtime.clone();
    impossible.sequence += 1;
    impossible.context = Some(permit.prepared.context());
    impossible.state = RuntimeState::Playing;
    assert!(
        f.repo
            .observe_connected_queue_boundary(
                f.receiver,
                &f.corpus,
                request.operation_id,
                ObservedCommand {
                    execution_id: permit.execution_id,
                    progress: None,
                    effect: ObservedEffect::Started {
                        context: permit.prepared.context(),
                        first_position: None
                    },
                    snapshot: impossible,
                }
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    assert!(
        !f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?
            .boundary_pending
    );
    f.snapshot = preparation.runtime;
    f.repo = f.repo.clone().with_connected_idle_starts();
    f.repo
        .submit_connected_command(
            f.controller,
            &f.corpus,
            command(
                &f,
                Action::PlaySelected {
                    target: StartTarget::OrdinaryMedia {
                        media_id: target,
                        intent: OrdinaryViewingStartIntent::Resume,
                    },
                    placement: Placement::Now,
                },
            ),
        )
        .await?;
    let crypto = recovery::crypto()?;
    let token = recovery::refresh_token(&pool, &crypto, f.receiver).await?;
    let renewed = recovery::rotate(&pool, crypto, &token).await?;
    let facts = f
        .repo
        .recover_connected_queue_boundary(
            renewed,
            &f.corpus,
            request.operation_id,
            RecoverCommand {
                original_auth_session_id: f.receiver.auth_session_id,
            },
        )
        .await?;
    assert!(!facts.load_effect_unknown);
    assert_eq!(
        facts.last_receipt.target_failed_before_effect,
        receipt.target_failed_before_effect
    );
    assert!(facts.last_receipt.eof_accepted);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_boundary_actual_refresh_and_executor_retirement_are_factual_only(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let target = movie(&pool, &f, 555).await?;
    enable(&mut f).await?;
    enqueue(&f, target).await?;
    let request = eof(&pool, &f).await?;
    f.repo
        .submit_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            f.incarnation,
            request.clone(),
        )
        .await?;
    let (preparation, reply) = prepare(&f, &request).await?;
    let QueueBoundaryReply::Prepare { permit, .. } = reply else {
        unreachable!()
    };
    let locator = RecoverCommand {
        original_auth_session_id: f.receiver.auth_session_id,
    };
    assert!(
        f.repo
            .recover_connected_queue_boundary(
                f.receiver,
                &f.corpus,
                request.operation_id,
                locator.clone()
            )
            .await
            .is_err()
    );
    assert!(
        f.repo
            .recover_connected_queue_boundary(
                f.sibling,
                &f.corpus,
                request.operation_id,
                locator.clone()
            )
            .await
            .is_err()
    );
    let crypto = recovery::crypto()?;
    let token = recovery::refresh_token(&pool, &crypto, f.receiver).await?;
    let renewed = recovery::rotate(&pool, crypto, &token).await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    let old_operation: serde_json::Value = sqlx::query_scalar("SELECT document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    let facts = f
        .repo
        .recover_connected_queue_boundary(
            renewed,
            &f.corpus,
            request.operation_id,
            locator.clone(),
        )
        .await?;
    assert!(
        facts.authority_retired
            && facts.requires_fresh_selection
            && facts.load_effect_unknown
    );
    assert_eq!(facts.last_receipt.state, QueueBoundaryState::LoadAuthorized);
    assert_eq!(sqlx::query_scalar::<_,serde_json::Value>("SELECT document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?, old_operation);
    assert!(
        f.repo
            .connected_queue_boundary_receipt(renewed, request.operation_id)
            .await
            .is_err()
    );
    assert!(
        f.repo
            .prepare_connected_queue_boundary(
                renewed,
                &f.corpus,
                request.operation_id,
                preparation
            )
            .await
            .is_err()
    );
    let retirement = RetireQueueBoundary {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        original_auth_session_id: f.receiver.auth_session_id,
        execution_id: Some(permit.execution_id),
        expected: permit.expected.fence,
        quiescence: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 3,
            drained_through: 3,
        },
    };
    let mut not_joined = retirement.clone();
    let mut source_witness = retirement.clone();
    source_witness.quiescence.witness_id = request.closed_executor.witness_id;
    let mut source_instance = retirement.clone();
    source_instance.quiescence.executor_instance_id =
        request.closed_executor.executor_instance_id;
    for source_only in [source_witness, source_instance] {
        assert!(
            f.repo
                .retire_connected_queue_boundary(
                    renewed,
                    &f.corpus,
                    request.operation_id,
                    source_only
                )
                .await
                .is_err(),
            "a target execution/fence cannot promote the source EOF closure into a target-stage join"
        );
    }
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    not_joined.quiescence.drained_through = 2;
    assert!(
        f.repo
            .retire_connected_queue_boundary(
                renewed,
                &f.corpus,
                request.operation_id,
                not_joined
            )
            .await
            .is_err()
    );
    let retired = f
        .repo
        .retire_connected_queue_boundary(
            renewed,
            &f.corpus,
            request.operation_id,
            retirement.clone(),
        )
        .await?;
    assert_eq!(retired.last_receipt.state, QueueBoundaryState::Superseded);
    assert!(
        retired.load_effect_unknown
            && retired.last_receipt.target_failed_before_effect.is_none()
    );
    assert!(retired.last_receipt.eof_accepted);
    assert_eq!(retired.witness_id, Some(retirement.quiescence.witness_id));
    assert_eq!(
        f.repo
            .retire_connected_queue_boundary(
                renewed,
                &f.corpus,
                request.operation_id,
                retirement
            )
            .await?,
        retired
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_boundary_retirement_before_target_authorization_preserves_accepted_queue(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let target = movie(&pool, &f, 556).await?;
    enable(&mut f).await?;
    enqueue(&f, target).await?;
    let request = eof(&pool, &f).await?;
    let QueueBoundaryReply::AwaitRuntime { receipt } = f
        .repo
        .submit_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            f.incarnation,
            request.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    assert!(receipt.execution_id.is_none() && receipt.eof_accepted);
    let watch_before = watch_snapshot(&pool, f.owner).await?;
    let queue_before = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let crypto = recovery::crypto()?;
    let token = recovery::refresh_token(&pool, &crypto, f.receiver).await?;
    let renewed = recovery::rotate(&pool, crypto, &token).await?;
    let locator = RecoverCommand {
        original_auth_session_id: f.receiver.auth_session_id,
    };
    let facts = f
        .repo
        .recover_connected_queue_boundary(
            renewed,
            &f.corpus,
            request.operation_id,
            locator,
        )
        .await?;
    assert!(!facts.load_effect_unknown);
    assert_eq!(facts.queue, queue_before);
    let retirement = RetireQueueBoundary {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        original_auth_session_id: f.receiver.auth_session_id,
        execution_id: None,
        expected: request.snapshot.fence,
        quiescence: request.closed_executor,
    };
    let mut fabricated_load = retirement.clone();
    fabricated_load.execution_id = Some(Uuid::now_v7());
    assert!(
        f.repo
            .retire_connected_queue_boundary(
                renewed,
                &f.corpus,
                request.operation_id,
                fabricated_load
            )
            .await
            .is_err()
    );
    let retired = f
        .repo
        .retire_connected_queue_boundary(
            renewed,
            &f.corpus,
            request.operation_id,
            retirement,
        )
        .await?;
    assert_eq!(retired.last_receipt.state, QueueBoundaryState::Superseded);
    assert!(retired.last_receipt.eof_accepted && !retired.load_effect_unknown);
    assert_eq!(retired.queue.entries, queue_before.entries);
    assert_eq!(retired.queue.continuation, queue_before.continuation);
    assert!(
        retired.queue.boundary_pending,
        "retired facts do not silently clear or migrate the accepted decision"
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, watch_before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_eof_canonical_issuance9_row9_ack10_keeps_original_sdk_binding_and_cas(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let Some(PlaybackContext::Ordinary { binding }) = &mut f.snapshot.context
    else {
        unreachable!()
    };
    // A controlled coherent redelivery state: delivery9/current row9, never the
    // malformed synthetic delivery9/row0 producer state. Normal ledger owns CAS.
    binding.revision = 9;
    let issued = binding.clone();
    sqlx::query("UPDATE watch_viewings SET delivery_revision=9,revision=9 WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(issued.viewing_id).execute(&pool).await?;
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    enable(&mut f).await?;
    let target = movie(&pool, &f, 576).await?;
    enqueue(&f, target).await?;
    let sdk = PostgresWatchStatusRepository::new(pool.clone());
    let heartbeat = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        binding: issued.clone(),
        local_engine_generation: 5,
        event_sequence: 40,
        position_ms: 42_000,
        duration_ms: Some(200_000),
        terminal: OrdinaryViewingTerminal::Heartbeat,
        expected_viewing_revision: 9,
    };
    let before = watch_snapshot(&pool, f.owner).await?;
    let mut malformed = heartbeat.clone();
    malformed.command_id = Uuid::now_v7();
    malformed.expected_viewing_revision = 0;
    assert!(
        sdk.observe_ordinary_viewing_authorized(
            &f.corpus,
            issued.device_id,
            issued.viewing_id,
            &malformed
        )
        .await
        .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let ack = sdk
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            issued.device_id,
            issued.viewing_id,
            &heartbeat,
        )
        .await?;
    assert_eq!(ack.viewing_revision, 10);
    assert_eq!(heartbeat.binding.revision, 9);
    let boundary = eof(&pool, &f).await?;
    let IdentifiedObservation::Ordinary {
        request: original_sdk,
    } = &boundary.eof
    else {
        unreachable!()
    };
    assert_eq!(original_sdk.binding, issued);
    assert_eq!(original_sdk.expected_viewing_revision, ack.viewing_revision);
    assert_eq!(original_sdk.event_sequence, 41);
    let queue_before = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let mut stale = boundary.clone();
    stale.operation_id = Uuid::now_v7();
    let IdentifiedObservation::Ordinary { request: stale_sdk } = &mut stale.eof
    else {
        unreachable!()
    };
    stale_sdk.command_id = Uuid::now_v7();
    stale_sdk.expected_viewing_revision = 9;
    let before = watch_snapshot(&pool, f.owner).await?;
    assert!(
        Box::pin(f.repo.submit_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            f.incarnation,
            stale
        ))
        .await
        .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        queue_before
    );
    assert!(matches!(
        Box::pin(f.repo.submit_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            f.incarnation,
            boundary.clone()
        ))
        .await?,
        QueueBoundaryReply::AwaitRuntime {
            receipt: QueueBoundaryReceipt {
                eof_accepted: true,
                ..
            }
        }
    ));
    let stored: serde_json::Value = sqlx::query_scalar("SELECT request FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='finish'")
        .bind(f.owner).bind(boundary.operation_id).fetch_one(&pool).await?;
    assert_eq!(
        stored["request"]["request"]["eof"]["request"],
        serde_json::to_value(original_sdk)?
    );
    assert_eq!(
        f.snapshot.context,
        Some(PlaybackContext::Ordinary { binding: issued })
    );
    let committed = watch_snapshot(&pool, f.owner).await?;
    assert!(matches!(
        Box::pin(f.repo.submit_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            f.incarnation,
            boundary.clone()
        ))
        .await?,
        QueueBoundaryReply::Facts { .. }
    ));
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    let (runtime, reply) = Box::pin(prepare(&f, &boundary)).await?;
    let QueueBoundaryReply::Prepare { permit, .. } = reply else {
        unreachable!()
    };
    assert_eq!(permit.prepared.context().media_id(), target);
    Box::pin(started(&mut f, permit, runtime.runtime)).await?;
    Ok(())
}

async fn channel_only_eof_case(
    pool: PgPool,
    personal_source: bool,
) -> Result<()> {
    let (mut f, target) = if personal_source {
        let (f, _, channel_id) =
            Box::pin(super::personal::personal_fixture(&pool)).await?;
        (f, StartTarget::PersonalChannel { channel_id })
    } else {
        let (f, _, definition, _) =
            Box::pin(super::channel_start::finite(&pool)).await?;
        (
            f,
            StartTarget::FiniteChannel {
                channel_id: definition.id,
            },
        )
    };
    f.repo = f.repo.clone().with_connected_queue();
    let start = command(
        &f,
        Action::PlaySelected {
            target,
            placement: Placement::Now,
        },
    );
    Box::pin(f.repo.submit_connected_command(
        f.controller,
        &f.corpus,
        start.clone(),
    ))
    .await?;
    let packet = super::channel_start::packet(&f, &start).await?;
    let ChannelStartReply::Prepare { permit, .. } =
        Box::pin(f.repo.authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            start.operation_id,
            packet.clone(),
        ))
        .await?
    else {
        unreachable!()
    };
    Box::pin(super::personal::started(
        &mut f,
        start.operation_id,
        &permit,
        packet.snapshot,
    ))
    .await?;
    let library = f.corpus.library_ids().first().unwrap().0;
    let media = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'channel-eof.mkv',100)")
        .bind(file).bind(library).bind(media).bind(format!("/fixture/channel-eof/{media}.mkv")).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,577,'Channel-only EOF one-off',1)")
        .bind(media).bind(library).bind(file).execute(&pool).await?;
    let media = MediaID::Movie(MovieID(media));
    enable(&mut f).await?;
    Box::pin(enqueue(&f, media)).await?;
    let kind = f.snapshot.context.as_ref().unwrap().kind();
    f.snapshot.capabilities.contexts = vec![kind];
    f.snapshot.capabilities.actions = vec![
        ActionKind::Play,
        ActionKind::Pause,
        ActionKind::Seek,
        ActionKind::QueueMove,
        ActionKind::QueueRemove,
    ];
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let boundary = eof(&pool, &f).await?;
    assert!(
        !boundary
            .snapshot
            .capabilities
            .contexts
            .contains(&ContextKind::Ordinary)
    );
    assert!(
        !boundary
            .snapshot
            .capabilities
            .actions
            .contains(&ActionKind::PlaySelected)
    );
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    let mut uninstalled = boundary.clone();
    uninstalled.operation_id = Uuid::now_v7();
    uninstalled
        .snapshot
        .capabilities
        .actions
        .retain(|action| *action != ActionKind::QueueRemove);
    assert!(matches!(
        Box::pin(f.repo.submit_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            f.incarnation,
            uninstalled
        ))
        .await,
        Err(CompanionError::Conflict("unsupported_action"))
    ));
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        queue
    );
    Box::pin(f.repo.submit_connected_queue_boundary(
        f.receiver,
        &f.corpus,
        f.incarnation,
        boundary.clone(),
    ))
    .await?;
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(queue.continuation, Some(kind));
    // Only the new, empty native allocation advertises ordinary start support.
    // The factual source never needed that unrelated capability.
    let mut runtime = boundary.snapshot.clone();
    runtime.fence.local_generation += 1;
    runtime.sequence += 1;
    runtime.context = None;
    runtime.position = None;
    runtime.state = RuntimeState::Idle;
    runtime.capabilities.contexts.push(ContextKind::Ordinary);
    runtime.capabilities.actions.push(ActionKind::PlaySelected);
    let prepare = PrepareQueueBoundary {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        runtime: runtime.clone(),
    };
    let QueueBoundaryReply::Prepare { permit, .. } =
        Box::pin(f.repo.prepare_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            boundary.operation_id,
            prepare,
        ))
        .await?
    else {
        unreachable!()
    };
    assert_eq!(permit.prepared.context().media_id(), media);
    Box::pin(started(&mut f, permit, runtime)).await?;
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_eof_finite_source_needs_only_finite_and_installed_boundary_capabilities(
    pool: PgPool,
) -> Result<()> {
    Box::pin(channel_only_eof_case(pool, false)).await
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_eof_personal_source_needs_only_personal_and_installed_boundary_capabilities(
    pool: PgPool,
) -> Result<()> {
    Box::pin(channel_only_eof_case(pool, true)).await
}
