//! An actual personal turn across no-dispatch, fresh recovery, transfer and Now.
use super::*;
use ferrex_core::{
    api::types::channels::*,
    database::repositories::channels::PostgresChannelRepository,
};
pub(super) fn negotiation() -> ChannelNegotiation {
    ChannelNegotiation {
        collection_source_version: Some(1),
        personal_channels_version: Some(1),
    }
}
pub(super) async fn personal_fixture(
    pool: &PgPool,
) -> Result<(Fixture, PostgresChannelRepository, Uuid)> {
    let (mut f, _) = selected_start::idle_fixture(pool).await?;
    let library = Uuid::now_v7();
    let series = Uuid::now_v7();
    let season = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,$2,'tvshows',ARRAY['/fixture/connected-personal'],false,false)")
        .bind(library).bind(format!("Connected personal {library}")).execute(pool).await?;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,700064,'Connected personal series')")
        .bind(series).bind(library).execute(pool).await?;
    sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,700064,$3)")
        .bind(season).bind(series).bind(library).execute(pool).await?;
    for number in 1..=2_i16 {
        let episode = Uuid::now_v7();
        let file = Uuid::now_v7();
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,'personal.mkv',100)")
            .bind(file).bind(library).bind(episode).bind(format!("/fixture/connected-personal/{episode}.mkv")).execute(pool).await?;
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,$5,700064)")
            .bind(episode).bind(series).bind(season).bind(file).bind(number).execute(pool).await?;
        sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,runtime) VALUES($1,$2,$3,10)")
            .bind(episode).bind(700064000+i32::from(number)).bind(format!("Personal episode {number}")).execute(pool).await?;
    }
    f.corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(f.owner)
        .await?;
    f.repo = f
        .repo
        .clone()
        .with_connected_queue()
        .with_connected_channel_starts()
        .with_connected_channel_replacements();
    for action in [ActionKind::QueueMove, ActionKind::QueueRemove] {
        if !f.snapshot.capabilities.actions.contains(&action) {
            f.snapshot.capabilities.actions.push(action);
        }
    }
    f.snapshot
        .capabilities
        .contexts
        .push(ContextKind::PersonalChannel);
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let channels = PostgresChannelRepository::new(pool.clone());
    let preview = channels
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft: PersonalChannelDraft {
                    title: "Connected protected turn".into(),
                    source_order: SourceOrder::Ordered,
                    turn_length: TurnLength::EpisodeCount { episodes: 2 },
                    sources: vec![SourceEntryDraft {
                        source_id: Uuid::now_v7(),
                        source: PersonalChannelSource::Series {
                            media_id: MediaID::Series(ferrex_model::SeriesID(
                                series,
                            )),
                        },
                        collection_processing: CollectionProcessing::AfterTurn,
                        progress_policy: ChannelProgressPolicy::Independent,
                        independent_start: Some(IndependentStart::Beginning),
                        caught_up: CaughtUpBehavior::Wait,
                    }],
                },
            },
            negotiation(),
        )
        .await?;
    let definition = channels
        .save_personal(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            negotiation(),
        )
        .await?;
    Ok((f, channels, definition.id))
}
pub(super) async fn started(
    f: &mut Fixture,
    operation: Uuid,
    permit: &ExecutionPermit,
    mut runtime: ReceiverSnapshot,
) -> Result<()> {
    runtime.sequence += 1;
    runtime.context = Some(permit.prepared.as_ref().unwrap().context());
    runtime.position = None;
    runtime.state = RuntimeState::Playing;
    f.repo
        .observe_connected_command(
            f.receiver,
            &f.corpus,
            operation,
            ObservedCommand {
                execution_id: permit.execution_id,
                progress: None,
                effect: ObservedEffect::Started {
                    context: runtime.context.clone().unwrap(),
                    first_position: None,
                },
                snapshot: runtime.clone(),
            },
        )
        .await?;
    f.snapshot = runtime;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_personal_recovery_transfer_and_source_replacement_keep_same_viewing_turn_cursor_without_completion(
    pool: PgPool,
) -> Result<()> {
    let (mut f, channels, channel) = Box::pin(personal_fixture(&pool)).await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::PersonalChannel {
                channel_id: channel,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let packet = channel_start::packet(&f, &request).await?;
    let ChannelStartReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    let PreparedPlayback::PersonalChannel { ticket: first, .. } =
        permit.prepared.as_ref().unwrap()
    else {
        unreachable!()
    };
    let identity = first.viewing_binding.clone();
    assert_eq!(identity.progress_policy, ChannelProgressPolicy::Independent);
    let original_session = channels
        .personal_session(f.owner, channel, negotiation())
        .await?;
    let positive = f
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
    f.snapshot = packet.snapshot;
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let old = f
        .repo
        .connected_command_receipt(f.controller, request.operation_id)
        .await?;
    assert!(old.sequence >= positive.sequence);
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let recovery = SubmitChannelRecovery {
        command: command(
            &f,
            Action::PlaySelected {
                target: StartTarget::PersonalChannel {
                    channel_id: channel,
                },
                placement: Placement::Now,
            },
        ),
        origin_operation_id: request.operation_id,
        expected_origin_sequence: old.sequence,
        expected_queue_revision: queue.revision,
    };
    f.repo
        .submit_connected_channel_recovery(
            f.controller,
            &f.corpus,
            recovery.clone(),
        )
        .await?;
    let packet = channel_start::packet(&f, &recovery.command).await?;
    let ChannelStartReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            recovery.command.operation_id,
            packet.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    let PreparedPlayback::PersonalChannel { ticket, .. } =
        permit.prepared.as_ref().unwrap()
    else {
        unreachable!()
    };
    assert_eq!(ticket.viewing_binding, identity);
    assert_eq!(ticket.ticket.occurrence_id, first.ticket.occurrence_id);
    started(
        &mut f,
        recovery.command.operation_id,
        &permit,
        packet.snapshot,
    )
    .await?;
    f.snapshot.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 25_000,
        duration_ms: Some(200_000),
    });
    f.snapshot.sequence += 1;
    let pair = transfer::pair(&mut f).await?;
    let transfer = transfer::transfer_request(&f, &pair).await?;
    f.repo
        .submit_connected_transfer(f.controller, &f.corpus, transfer.clone())
        .await?;
    transfer::delivered(&f, &pair, &transfer).await?;
    let TransferReply::Quiesce {
        permit: source_permit,
        ..
    } = f
        .repo
        .authorize_connected_transfer_source(
            f.receiver,
            &f.corpus,
            transfer.operation_id,
            AuthorizeTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                snapshot: f.snapshot.clone(),
            },
        )
        .await?
    else {
        unreachable!()
    };
    let mut paused = f.snapshot.clone();
    paused.sequence += 1;
    paused.state = RuntimeState::Paused;
    paused.position.as_mut().unwrap().event_sequence += 1;
    let Some(PlaybackContext::PersonalChannel {
        ticket,
        mode_revision,
        session_revision,
    }) = paused.context.as_ref()
    else {
        unreachable!()
    };
    let device = f
        .repo
        .connected_receiver_enrollment(f.receiver, f.incarnation)
        .await?
        .receiver
        .client_device_id;
    let checkpoint = PersonalChannelCommandRequest {
        command_id: Uuid::now_v7(),
        device_id: device,
        expected_mode_revision: *mode_revision,
        expected_session_revision: Some(*session_revision),
        expected_definition_revision: None,
        command: PersonalChannelCommand::Checkpoint {
            observation: PersonalChannelPlaybackObservation {
                ticket: ticket.clone(),
                local_engine_generation: 5,
                event_sequence: 70,
                position_ms: 25_000,
                duration_ms: Some(200_000),
            },
        },
    };
    let normal = channels
        .personal_command(f.owner, checkpoint.clone(), negotiation())
        .await?;
    let source = QuiescedTransferSource {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        execution_id: source_permit.execution_id,
        source_queue_revision: transfer.source.expected_queue_revision,
        snapshot: paused,
        heartbeat: IdentifiedObservation::PersonalChannel {
            request: checkpoint.clone(),
        },
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 1,
            drained_through: 1,
        },
    };
    f.repo
        .observe_connected_transfer_source(
            f.receiver,
            &f.corpus,
            transfer.operation_id,
            source,
        )
        .await?;
    let mut destination = pair.snapshot.clone();
    destination.fence.local_generation += 1;
    destination.sequence += 1;
    let TransferReply::Prepare { permit, .. } = f
        .repo
        .prepare_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            transfer.operation_id,
            PrepareTransferDestination {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                runtime: destination.clone(),
            },
        )
        .await?
    else {
        unreachable!()
    };
    let PreparedPlayback::PersonalChannel {
        ticket,
        resume_position_ms,
        ..
    } = &permit.prepared
    else {
        unreachable!()
    };
    assert_eq!(ticket.viewing_binding, identity);
    assert_eq!(*resume_position_ms, 25_000);
    let mut on_phone = destination;
    on_phone.sequence += 1;
    on_phone.state = RuntimeState::Playing;
    on_phone.context = Some(permit.prepared.context());
    f.repo
        .observe_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            transfer.operation_id,
            ObservedCommand {
                execution_id: permit.execution_id,
                progress: None,
                effect: ObservedEffect::Started {
                    context: on_phone.context.clone().unwrap(),
                    first_position: None,
                },
                snapshot: on_phone.clone(),
            },
        )
        .await?;
    let ack: serde_json::Value = sqlx::query_scalar("SELECT response FROM channel_receipts WHERE owner_id=$1 AND command_id=$2").bind(f.owner).bind(checkpoint.command_id).fetch_one(&pool).await?;
    assert_eq!(ack, serde_json::to_value(normal)?);
    f.receiver = pair.actor;
    f.incarnation = pair.incarnation;
    f.grant = pair.grant;
    f.snapshot = on_phone;
    f.snapshot.sequence += 1;
    f.snapshot.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 35_000,
        duration_ms: Some(200_000),
    });
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let parked = Box::pin(replace_personal_with_ordinary(
        &pool, &mut f, &channels, channel,
    ))
    .await?;
    assert_eq!(parked.current_turn, original_session.current_turn);
    let (completed, count): (bool,i64) = sqlx::query_as("SELECT completion_recorded,(SELECT count(*) FROM watch_events WHERE owner_id=$1 AND kind='completion') FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(identity.viewing_id).fetch_one(&pool).await?;
    assert!(!completed);
    assert_eq!(count, 0);
    assert!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?
            .continuation
            .is_none()
    );
    Ok(())
}

async fn replace_personal_with_ordinary(
    pool: &PgPool,
    f: &mut Fixture,
    channels: &PostgresChannelRepository,
    channel: Uuid,
) -> Result<PersonalChannelSessionV2> {
    // Now chooses an ordinary item; source suspension keeps the personal turn.
    let source_media = f.snapshot.context.as_ref().unwrap().media_id();
    let library: Uuid = sqlx::query_scalar(
        "SELECT library_id FROM media_files WHERE media_id=$1 LIMIT 1",
    )
    .bind(source_media.as_uuid())
    .fetch_one(pool)
    .await?;
    let target_id = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'personal-next.mkv',100)")
        .bind(file).bind(library).bind(target_id).bind(format!("/fixture/connected-personal/{target_id}.mkv")).execute(pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,564,'Personal Now ordinary',1)")
        .bind(target_id).bind(library).bind(file).execute(pool).await?;
    let target = MediaID::Movie(MovieID(target_id));
    let replacement = command(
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
        .submit_connected_command(f.controller, &f.corpus, replacement.clone())
        .await?;
    let packet = channel_source::source_packet(f, &replacement).await?;
    let IdentifiedObservation::PersonalChannel {
        request: checkpoint,
    } = &packet.checkpoint
    else {
        unreachable!()
    };
    channels
        .personal_command(f.owner, checkpoint.clone(), negotiation())
        .await?;
    let ChannelStartReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_channel_source_replacement(
            f.receiver,
            &f.corpus,
            replacement.operation_id,
            packet.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    assert_eq!(
        permit.prepared.as_ref().unwrap().context().media_id(),
        target
    );
    started(f, replacement.operation_id, &permit, packet.runtime).await?;
    let parked = channels
        .personal_session(f.owner, channel, negotiation())
        .await?;
    assert!(parked.ticket.is_none());
    assert_eq!(parked.position_ms, 35_000);
    Ok(parked)
}
