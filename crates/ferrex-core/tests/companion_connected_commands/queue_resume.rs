use super::*;

async fn waiting_fixture(pool: &PgPool) -> Result<(Fixture, Uuid, Uuid)> {
    let (mut f, _, channel) =
        Box::pin(super::personal::personal_fixture(pool)).await?;
    let start = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::PersonalChannel {
                channel_id: channel,
            },
            placement: Placement::Now,
        },
    );
    Box::pin(f.repo.submit_connected_command(
        f.controller,
        &f.corpus,
        start.clone(),
    ))
    .await?;
    let packet = channel_start::packet(&f, &start).await?;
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
    super::personal::started(
        &mut f,
        start.operation_id,
        &permit,
        packet.snapshot,
    )
    .await?;
    let library: Uuid = sqlx::query_scalar(
        "SELECT library_id FROM media_files WHERE media_id=$1 LIMIT 1",
    )
    .bind(f.snapshot.context.as_ref().unwrap().media_id().as_uuid())
    .fetch_one(pool)
    .await?;
    let target = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'queue-resume.mkv',100)")
        .bind(file).bind(library).bind(target).bind(format!("/fixture/queue-resume/{target}.mkv")).execute(pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,565,'Queue resume one-off',1)")
        .bind(target).bind(library).bind(file).execute(pool).await?;
    let mut waiting_origin = Uuid::nil();
    for index in 0..2 {
        Box::pin(f.repo.submit_connected_command(
            f.controller,
            &f.corpus,
            command(
                &f,
                Action::PlaySelected {
                    target: StartTarget::OrdinaryMedia {
                        media_id: MediaID::Movie(MovieID(target)),
                        intent: OrdinaryViewingStartIntent::Resume,
                    },
                    placement: Placement::Next,
                },
            ),
        ))
        .await?;
        let eof = boundary::eof(pool, &f).await?;
        assert!(matches!(
            Box::pin(f.repo.submit_connected_queue_boundary(
                f.receiver,
                &f.corpus,
                f.incarnation,
                eof.clone()
            ))
            .await?,
            QueueBoundaryReply::AwaitRuntime { .. }
        ));
        let (runtime, reply) = Box::pin(boundary::prepare(&f, &eof)).await?;
        let QueueBoundaryReply::Prepare { permit, .. } = reply else {
            unreachable!()
        };
        boundary::started(&mut f, permit, runtime.runtime).await?;
        let eof = boundary::eof(pool, &f).await?;
        Box::pin(f.repo.submit_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            f.incarnation,
            eof.clone(),
        ))
        .await?;
        let (runtime, reply) = Box::pin(boundary::prepare(&f, &eof)).await?;
        match reply {
            QueueBoundaryReply::Prepare { permit, .. } if index == 0 => {
                assert_eq!(
                    permit.prepared.context().kind(),
                    ContextKind::PersonalChannel
                );
                boundary::started(&mut f, permit, runtime.runtime).await?;
            }
            QueueBoundaryReply::Facts { receipt } if index == 1 => {
                assert!(receipt.eof_accepted && receipt.execution_id.is_none());
                assert_eq!(receipt.state, QueueBoundaryState::Waiting);
                waiting_origin = receipt.operation_id;
                f.snapshot = runtime.runtime;
            }
            _ => panic!("real personal retained return sequence"),
        }
    }
    assert!(!waiting_origin.is_nil());
    Ok((f, channel, waiting_origin))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_return_explicit_waiting_resume_rotates_only_current_ref_and_preserves_original_eof_once(
    pool: PgPool,
) -> Result<()> {
    let (f, channel, origin) = Box::pin(waiting_fixture(&pool)).await?;
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert!(queue.entries.is_empty() && !queue.boundary_pending);
    assert_eq!(queue.continuation, Some(ContextKind::PersonalChannel));
    let old: Uuid = sqlx::query_scalar("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2").bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    let origin_phases: serde_json::Value = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(a) ORDER BY phase) FROM companion_connected_domain_attempts a WHERE owner_id=$1 AND operation_id=$2").bind(f.owner).bind(origin).fetch_one(&pool).await?;
    let intent = SubmitQueueReturnResume {
        command: command(
            &f,
            Action::PlaySelected {
                target: StartTarget::PersonalChannel {
                    channel_id: channel,
                },
                placement: Placement::Now,
            },
        ),
        expected_queue_revision: queue.revision,
        retired_queue: None,
    };
    Box::pin(f.repo.submit_connected_queue_return_resume(
        f.controller,
        &f.corpus,
        intent.clone(),
    ))
    .await?;
    let packet = channel_start::packet(&f, &intent.command).await?;
    let before = channel_start::domain_state(&pool, f.owner).await?;
    let watch = watch_snapshot(&pool, f.owner).await?;
    sqlx::raw_sql("CREATE FUNCTION queue_return_resume_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='observed' AND NEW.document->'queue_return_resume' IS NOT NULL THEN RAISE EXCEPTION 'fixture queue return final save'; END IF; RETURN NEW; END $$; CREATE TRIGGER queue_return_resume_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION queue_return_resume_test_abort();").execute(&pool).await?;
    assert!(
        Box::pin(f.repo.authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            intent.command.operation_id,
            packet.clone()
        ))
        .await
        .is_err()
    );
    assert_eq!(channel_start::domain_state(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        queue
    );
    assert!(!sqlx::query_scalar::<_,bool>("SELECT consumed_at IS NOT NULL FROM playback_continuations WHERE owner_id=$1 AND token_id=$2").bind(f.owner).bind(old).fetch_one(&pool).await?);
    sqlx::raw_sql("DROP TRIGGER queue_return_resume_test_abort ON companion_connected_operations; DROP FUNCTION queue_return_resume_test_abort();").execute(&pool).await?;
    let reply = Box::pin(f.repo.authorize_connected_channel_start(
        f.receiver,
        &f.corpus,
        intent.command.operation_id,
        packet.clone(),
    ))
    .await?;
    assert!(matches!(
        reply,
        ChannelStartReply::Facts {
            outcome: Some(ChannelStartOutcome::Waiting),
            receipt: CommandReceipt {
                execution: Execution::Observed,
                execution_id: None,
                observed: None,
                ..
            },
            ..
        }
    ));
    let after = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(after.continuation, queue.continuation);
    assert_eq!(after.revision, queue.revision + 1);
    let successor: Uuid = sqlx::query_scalar("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2").bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    assert_ne!(successor, old);
    let (input,output,pinned): (Uuid,Uuid,Uuid) = sqlx::query_as("SELECT input_token_id,output_token_id,origin_operation_id FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='resume'").bind(f.owner).bind(intent.command.operation_id).fetch_one(&pool).await?;
    assert_eq!((input, output, pinned), (old, successor, origin));
    let after_watch = watch_snapshot(&pool, f.owner).await?;
    for field in ["viewings", "events", "global"] {
        assert_eq!(
            after_watch[field], watch[field],
            "{field} changed during factual waiting Resume"
        );
    }
    let original_receipts = watch["receipts"].as_array().unwrap();
    let receipts = after_watch["receipts"].as_array().unwrap();
    assert_eq!(
        receipts.len(),
        original_receipts.len() + 1,
        "only the new immutable Resume receipt is added"
    );
    for receipt in original_receipts {
        assert!(receipts.contains(receipt));
    }
    assert_eq!(sqlx::query_scalar::<_,serde_json::Value>("SELECT jsonb_agg(to_jsonb(a) ORDER BY phase) FROM companion_connected_domain_attempts a WHERE owner_id=$1 AND operation_id=$2").bind(f.owner).bind(origin).fetch_one(&pool).await?, origin_phases);
    let committed = channel_start::domain_state(&pool, f.owner).await?;
    assert_eq!(
        Box::pin(f.repo.authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            intent.command.operation_id,
            packet
        ))
        .await?,
        reply
    );
    Box::pin(f.repo.submit_connected_queue_return_resume(
        f.controller,
        &f.corpus,
        intent.clone(),
    ))
    .await?;
    assert_eq!(
        channel_start::domain_state(&pool, f.owner).await?,
        committed
    );
    let mut stale = intent;
    stale.command.operation_id = Uuid::now_v7();
    stale.command.issued_at = Utc::now();
    stale.command.expires_at = stale.command.issued_at + Duration::seconds(30);
    assert!(matches!(
        Box::pin(f.repo.submit_connected_queue_return_resume(
            f.controller,
            &f.corpus,
            stale
        ))
        .await,
        Err(CompanionError::Conflict("queue_changed"))
    ));
    assert_eq!(
        channel_start::domain_state(&pool, f.owner).await?,
        committed
    );
    Ok(())
}

pub(super) async fn renewed_waiting_receiver(
    pool: &PgPool,
    f: &mut Fixture,
) -> Result<()> {
    let crypto = recovery::crypto()?;
    let refresh = recovery::refresh_token(pool, &crypto, f.receiver).await?;
    let renewed = recovery::rotate(pool, crypto, &refresh).await?;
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
    f.snapshot.fence = ReceiverFence {
        incarnation: current.incarnation,
        control_epoch: 0,
        local_generation: 1,
    };
    f.snapshot.sequence = 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let selected = f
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
                selection_grant_id: selected.grant_id,
                expected_revision: selected.revision as u64,
            },
        )
        .await?;
    Ok(())
}
async fn queue_rows(pool: &PgPool, owner: Uuid) -> Result<serde_json::Value> {
    Ok(sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(q) ORDER BY incarnation) FROM companion_connected_queues q WHERE owner_id=$1")
        .bind(owner).fetch_one(pool).await?)
}
async fn idle_movie(pool: &PgPool, f: &Fixture, tmdb: i32) -> Result<MediaID> {
    let library = f.corpus.library_ids().first().unwrap().0;
    let id = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'waiting-future.mkv',100)")
        .bind(file).bind(library).bind(id).bind(format!("/fixture/waiting-future/{id}.mkv")).execute(pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,$4,'Waiting future',1)")
        .bind(id).bind(library).bind(file).bind(tmdb).execute(pool).await?;
    Ok(MediaID::Movie(MovieID(id)))
}
async fn retired_waiting_resume_case(
    pool: PgPool,
    with_head: bool,
) -> Result<()> {
    let (mut f, channel, origin) = Box::pin(waiting_fixture(&pool)).await?;
    f.repo = f.repo.clone().with_connected_idle_starts();
    let head = idle_movie(&pool, &f, 572).await?;
    let future = idle_movie(&pool, &f, 573).await?;
    if with_head {
        for media_id in [head, future] {
            Box::pin(f.repo.submit_connected_command(
                f.controller,
                &f.corpus,
                command(
                    &f,
                    Action::PlaySelected {
                        target: StartTarget::OrdinaryMedia {
                            media_id,
                            intent: OrdinaryViewingStartIntent::Resume,
                        },
                        placement: Placement::Next,
                    },
                ),
            ))
            .await?;
        }
    }
    let old_incarnation = f.incarnation;
    let old_queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let old_token: Uuid = sqlx::query_scalar("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(old_incarnation).fetch_one(&pool).await?;
    let origin_phases: serde_json::Value = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(a) ORDER BY phase) FROM companion_connected_domain_attempts a WHERE owner_id=$1 AND operation_id=$2")
        .bind(f.owner).bind(origin).fetch_one(&pool).await?;
    Box::pin(renewed_waiting_receiver(&pool, &mut f)).await?;
    let destination = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let read_before = Box::pin(return_mutation_facts(&pool, &f)).await?;
    assert!(
        Box::pin(f.repo.read_connected_queue_return_target(
            f.controller,
            &f.corpus,
            f.grant.grant_id,
            ReadQueueReturnTarget::default()
        ))
        .await?
        .is_none()
    );
    let returned = Box::pin(f.repo.read_connected_queue_return_target(
        f.controller,
        &f.corpus,
        f.grant.grant_id,
        ReadQueueReturnTarget {
            origin_operation_id: Some(origin),
        },
    ))
    .await?
    .unwrap();
    assert_eq!(returned.version, 1);
    assert_eq!(returned.queue_revision, destination.revision);
    assert_eq!(
        returned.target,
        StartTarget::PersonalChannel {
            channel_id: channel
        }
    );
    assert_eq!(
        returned.retired_queue,
        Some(RetiredWaitingQueue {
            origin_operation_id: origin,
            expected_queue_revision: old_queue.revision
        })
    );
    assert_eq!(
        Box::pin(return_mutation_facts(&pool, &f)).await?,
        read_before
    );
    let target = if with_head {
        StartTarget::OrdinaryMedia {
            media_id: head,
            intent: OrdinaryViewingStartIntent::Resume,
        }
    } else {
        StartTarget::PersonalChannel {
            channel_id: channel,
        }
    };
    let intent = SubmitQueuePlaybackResume {
        command: command(
            &f,
            Action::PlaySelected {
                target,
                placement: Placement::Now,
            },
        ),
        expected_queue_revision: returned.queue_revision,
        retired_queue: returned.retired_queue,
    };
    let before_queues = queue_rows(&pool, f.owner).await?;
    let before = channel_start::domain_state(&pool, f.owner).await?;
    let watch = watch_snapshot(&pool, f.owner).await?;
    let mut wrong = intent.clone();
    wrong.command.operation_id = Uuid::now_v7();
    wrong.retired_queue.as_mut().unwrap().origin_operation_id = Uuid::now_v7();
    assert!(matches!(
        Box::pin(f.repo.submit_connected_queue_return_resume(
            f.controller,
            &f.corpus,
            wrong
        ))
        .await,
        Err(CompanionError::NotFound)
    ));
    let nonwaiting: Uuid = sqlx::query_scalar("SELECT id FROM companion_connected_operations WHERE owner_id=$1 AND kind='command' AND document->'channel_selection' IS NOT NULL ORDER BY id LIMIT 1")
        .bind(f.owner).fetch_one(&pool).await?;
    let mut unrelated = intent.clone();
    unrelated.command.operation_id = Uuid::now_v7();
    unrelated
        .retired_queue
        .as_mut()
        .unwrap()
        .origin_operation_id = nonwaiting;
    assert!(matches!(
        Box::pin(f.repo.submit_connected_queue_return_resume(
            f.controller,
            &f.corpus,
            unrelated
        ))
        .await,
        Err(CompanionError::Conflict("known_waiting_return_required"))
    ));
    let mut stale = intent.clone();
    stale.command.operation_id = Uuid::now_v7();
    stale
        .retired_queue
        .as_mut()
        .unwrap()
        .expected_queue_revision -= 1;
    assert!(matches!(
        Box::pin(f.repo.submit_connected_queue_return_resume(
            f.controller,
            &f.corpus,
            stale
        ))
        .await,
        Err(CompanionError::Conflict("queue_changed"))
    ));
    let mut missing = intent.clone();
    missing.command.operation_id = Uuid::now_v7();
    missing.retired_queue = None;
    assert!(
        Box::pin(f.repo.submit_connected_queue_return_resume(
            f.controller,
            &f.corpus,
            missing
        ))
        .await
        .is_err()
    );
    assert_eq!(queue_rows(&pool, f.owner).await?, before_queues);
    assert_eq!(channel_start::domain_state(&pool, f.owner).await?, before);
    sqlx::raw_sql("CREATE FUNCTION waiting_carry_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='pending' AND (NEW.document->'queued_entry_resume' IS NOT NULL OR NEW.document->'queue_return_resume' IS NOT NULL) THEN RAISE EXCEPTION 'fixture waiting carry final admission save'; END IF; RETURN NEW; END $$; CREATE TRIGGER waiting_carry_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION waiting_carry_test_abort();").execute(&pool).await?;
    assert!(
        Box::pin(f.repo.submit_connected_queue_return_resume(
            f.controller,
            &f.corpus,
            intent.clone()
        ))
        .await
        .is_err()
    );
    assert_eq!(queue_rows(&pool, f.owner).await?, before_queues);
    assert_eq!(channel_start::domain_state(&pool, f.owner).await?, before);
    sqlx::raw_sql("DROP TRIGGER waiting_carry_test_abort ON companion_connected_operations; DROP FUNCTION waiting_carry_test_abort();").execute(&pool).await?;
    Box::pin(f.repo.submit_connected_queue_return_resume(
        f.controller,
        &f.corpus,
        intent.clone(),
    ))
    .await?;
    let retired: serde_json::Value = sqlx::query_scalar("SELECT document FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(old_incarnation).fetch_one(&pool).await?;
    assert!(retired["entries"].as_array().unwrap().is_empty());
    assert!(retired["continuation"].is_null());
    let carried = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(carried.entries, old_queue.entries);
    assert_eq!(carried.continuation, old_queue.continuation);
    assert_eq!(carried.revision, destination.revision + 1);
    assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2").bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?,old_token);
    assert_eq!(watch_snapshot(&pool, f.owner).await?, watch);
    let admitted = queue_rows(&pool, f.owner).await?;
    Box::pin(f.repo.submit_connected_queue_return_resume(
        f.controller,
        &f.corpus,
        intent.clone(),
    ))
    .await?;
    assert_eq!(queue_rows(&pool, f.owner).await?, admitted);
    let packet = channel_start::packet(&f, &intent.command).await?;
    if with_head {
        let permit = Box::pin(f.repo.authorize_connected_command(
            f.receiver,
            &f.corpus,
            intent.command.operation_id,
            packet.clone(),
        ))
        .await?;
        assert_eq!(
            permit.prepared.as_ref().unwrap().context().media_id(),
            head
        );
        let remaining = f
            .repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?;
        assert_eq!(remaining.entries, old_queue.entries[1..]);
        assert_eq!(remaining.continuation, old_queue.continuation);
        personal::started(
            &mut f,
            intent.command.operation_id,
            &permit,
            packet.snapshot,
        )
        .await?;
        let eof = boundary::eof(&pool, &f).await?;
        Box::pin(f.repo.submit_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            f.incarnation,
            eof.clone(),
        ))
        .await?;
        let (runtime, reply) = Box::pin(boundary::prepare(&f, &eof)).await?;
        let QueueBoundaryReply::Prepare { permit, .. } = reply else {
            panic!("actual future item")
        };
        assert_eq!(permit.prepared.context().media_id(), future);
        boundary::started(&mut f, permit, runtime.runtime).await?;
        let eof = boundary::eof(&pool, &f).await?;
        Box::pin(f.repo.submit_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            f.incarnation,
            eof.clone(),
        ))
        .await?;
        let (_, reply) = Box::pin(boundary::prepare(&f, &eof)).await?;
        assert!(matches!(
            reply,
            QueueBoundaryReply::Facts {
                receipt: QueueBoundaryReceipt {
                    state: QueueBoundaryState::Waiting,
                    execution_id: None,
                    eof_accepted: true,
                    ..
                }
            }
        ));
    } else {
        let reply = Box::pin(f.repo.authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            intent.command.operation_id,
            packet.clone(),
        ))
        .await?;
        assert!(matches!(
            reply,
            ChannelStartReply::Facts {
                outcome: Some(ChannelStartOutcome::Waiting),
                ..
            }
        ));
        assert_eq!(
            Box::pin(f.repo.authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                intent.command.operation_id,
                packet
            ))
            .await?,
            reply
        );
        let after_watch = watch_snapshot(&pool, f.owner).await?;
        for key in ["viewings", "events", "global"] {
            assert_eq!(after_watch[key], watch[key]);
        }
    }
    assert_eq!(sqlx::query_scalar::<_,serde_json::Value>("SELECT jsonb_agg(to_jsonb(a) ORDER BY phase) FROM companion_connected_domain_attempts a WHERE owner_id=$1 AND operation_id=$2").bind(f.owner).bind(origin).fetch_one(&pool).await?, origin_phases);
    let final_queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert!(final_queue.entries.is_empty() && !final_queue.boundary_pending);
    assert_eq!(final_queue.continuation, Some(ContextKind::PersonalChannel));
    assert_ne!(sqlx::query_scalar::<_,Uuid>("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2").bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?, old_token);
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_return_retired_waiting_full_family_carry_is_fresh_and_atomic(
    pool: PgPool,
) -> Result<()> {
    Box::pin(retired_waiting_resume_case(pool, false)).await
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_return_retired_waiting_full_family_keeps_accepted_head_future_and_return(
    pool: PgPool,
) -> Result<()> {
    Box::pin(retired_waiting_resume_case(pool, true)).await
}

/// Hash every affected factual row so refusal assertions stay readable and do
/// not print opaque fixture continuation payloads on failure.
pub(super) async fn return_mutation_facts(
    pool: &PgPool,
    f: &Fixture,
) -> Result<serde_json::Value> {
    use sha2::{Digest, Sha256};
    let domain = channel_start::domain_state(pool, f.owner).await?;
    let queues = queue_rows(pool, f.owner).await?;
    let (continuations, operations): (String, String) = sqlx::query_as("SELECT (SELECT md5(COALESCE(jsonb_agg(to_jsonb(c) ORDER BY token_id)::text,'')) FROM playback_continuations c WHERE owner_id=$1),(SELECT md5(COALESCE(jsonb_agg(to_jsonb(o) ORDER BY id)::text,'')) FROM companion_connected_operations o WHERE owner_id=$1)")
        .bind(f.owner).fetch_one(pool).await?;
    Ok(serde_json::json!({
        "domain": hex::encode(Sha256::digest(serde_json::to_vec(&domain)?)),
        "queues": hex::encode(Sha256::digest(serde_json::to_vec(&queues)?)),
        "continuations": continuations, "operations": operations,
    }))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_return_rejects_different_authorized_personal_target_before_admission_and_waiting_resume_without_mutation(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::channels::*,
        database::repositories::channels::PostgresChannelRepository,
    };
    use sha2::{Digest, Sha256};
    let (f, channel_a, _) = Box::pin(waiting_fixture(&pool)).await?;
    let channels = PostgresChannelRepository::new(pool.clone());
    let negotiation = ChannelNegotiation {
        collection_source_version: Some(1),
        personal_channels_version: Some(1),
    };
    let original = channels
        .personal_get(f.owner, channel_a, negotiation)
        .await?;
    let mut sources = original.sources;
    for source in &mut sources {
        source.source_id = Uuid::now_v7();
    }
    let preview = channels
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft: PersonalChannelDraft {
                    title: "Different permitted personal target".into(),
                    source_order: original.source_order,
                    turn_length: original.turn_length,
                    sources,
                },
            },
            negotiation,
        )
        .await?;
    let channel_b = channels
        .save_personal(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            negotiation,
        )
        .await?
        .id;
    assert_ne!(channel_a, channel_b);
    // Both IDs resolve through ordinary current owner/content authority. Kind-only
    // and union-of-source access checks cannot distinguish this requested B.
    channels
        .personal_get(f.owner, channel_b, negotiation)
        .await?;
    let queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(queue.continuation, Some(ContextKind::PersonalChannel));
    let read_before = Box::pin(return_mutation_facts(&pool, &f)).await?;
    let facts = Box::pin(f.repo.read_connected_queue_return_target(
        f.controller,
        &f.corpus,
        f.grant.grant_id,
        ReadQueueReturnTarget::default(),
    ))
    .await?
    .unwrap();
    assert_eq!(
        facts,
        QueueReturnTargetFacts {
            version: 1,
            queue_revision: queue.revision,
            target: StartTarget::PersonalChannel {
                channel_id: channel_a
            },
            retired_queue: None
        }
    );
    assert!(matches!(
        Box::pin(f.repo.read_connected_queue_return_target(
            f.controller,
            &f.corpus,
            Uuid::now_v7(),
            ReadQueueReturnTarget::default()
        ))
        .await,
        Err(CompanionError::NotFound)
    ));
    assert_eq!(
        Box::pin(return_mutation_facts(&pool, &f)).await?,
        read_before
    );
    let wrong = SubmitQueueReturnResume {
        command: command(
            &f,
            Action::PlaySelected {
                target: StartTarget::PersonalChannel {
                    channel_id: channel_b,
                },
                placement: Placement::Now,
            },
        ),
        expected_queue_revision: queue.revision,
        retired_queue: None,
    };
    let before = Box::pin(return_mutation_facts(&pool, &f)).await?;
    assert!(matches!(
        Box::pin(f.repo.submit_connected_queue_return_resume(
            f.controller,
            &f.corpus,
            wrong
        ))
        .await,
        Err(CompanionError::Conflict("retained_return_target_changed"))
    ));
    assert_eq!(Box::pin(return_mutation_facts(&pool, &f)).await?, before);

    let accepted = SubmitQueueReturnResume {
        command: command(
            &f,
            Action::PlaySelected {
                target: StartTarget::PersonalChannel {
                    channel_id: channel_a,
                },
                placement: Placement::Now,
            },
        ),
        expected_queue_revision: queue.revision,
        retired_queue: None,
    };
    Box::pin(f.repo.submit_connected_queue_return_resume(
        f.controller,
        &f.corpus,
        accepted.clone(),
    ))
    .await?;
    // Model a pending B request admitted by the previous kind-only service.
    // Canonical identity is immutable: cancel the valid A template, then INSERT
    // a complete historical B operation/phase/event with fresh IDs. No trigger
    // is disabled and no existing request/digest/endpoint identity is rewritten.
    let mut document: serde_json::Value = sqlx::query_scalar("SELECT document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(accepted.command.operation_id).fetch_one(&pool).await?;
    let mut phase: serde_json::Value = sqlx::query_scalar("SELECT request FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='resume'")
        .bind(f.owner).bind(accepted.command.operation_id).fetch_one(&pool).await?;
    Box::pin(f.repo.cancel_connected_command(
        f.controller,
        accepted.command.operation_id,
        CancelCommand {
            expected_sequence:
                document["receipt"]["sequence"].as_u64().unwrap(),
        },
    ))
    .await?;
    let legacy = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::PersonalChannel {
                channel_id: channel_b,
            },
            placement: Placement::Now,
        },
    );
    let domain_command = Uuid::now_v7();
    let payload = serde_json::to_value(&legacy)?;
    document["request"] = payload.clone();
    document["receipt"]["operation_id"] =
        serde_json::to_value(legacy.operation_id)?;
    document["receipt"]["action"] = serde_json::to_value(&legacy.action)?;
    document["receipt"]["accepted_at"] = serde_json::to_value(Utc::now())?;
    document["receipt"]["expires_at"] =
        serde_json::to_value(legacy.expires_at)?;
    document["queue_return_resume"]["intent"]["command"] = payload.clone();
    document["queue_return_resume"]["request"]["command_id"] =
        serde_json::to_value(domain_command)?;
    phase["request"]["request"]["command_id"] =
        serde_json::to_value(domain_command)?;
    let digest = hex::encode(Sha256::digest(serde_json::to_vec(&payload)?));
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO companion_connected_operations(owner_id,id,kind,controller_session_id,receiver_session_id,incarnation,grant_id,request,digest,document,execution,expires_at,retained_until,endpoint_identity_version,origin_server_id,controller_device_session_id,controller_client_device_id,receiver_device_session_id,receiver_client_device_id) SELECT owner_id,$3,kind,controller_session_id,receiver_session_id,incarnation,grant_id,$4,$5,$6,'pending',$7,retained_until,endpoint_identity_version,origin_server_id,controller_device_session_id,controller_client_device_id,receiver_device_session_id,receiver_client_device_id FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(accepted.command.operation_id).bind(legacy.operation_id).bind(payload).bind(digest).bind(document).bind(legacy.expires_at).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO companion_connected_domain_attempts(owner_id,operation_id,phase,domain_command_id,request,input_token_id,origin_operation_id) SELECT owner_id,$3,phase,$4,$5,input_token_id,origin_operation_id FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='resume'")
        .bind(f.owner).bind(accepted.command.operation_id).bind(legacy.operation_id).bind(domain_command).bind(phase).execute(&mut *tx).await?;
    let sequence: i64 = sqlx::query_scalar("UPDATE companion_connected_sequences SET sequence=sequence+1 WHERE owner_id=$1 RETURNING sequence")
        .bind(f.owner).fetch_one(&mut *tx).await?;
    sqlx::query("INSERT INTO companion_connected_events(owner_id,sequence,incarnation,operation_id) VALUES($1,$2,$3,$4)")
        .bind(f.owner).bind(sequence).bind(f.incarnation).bind(legacy.operation_id).execute(&mut *tx).await?;
    tx.commit().await?;
    let packet = channel_start::packet(&f, &legacy).await?;
    let before = Box::pin(return_mutation_facts(&pool, &f)).await?;
    assert!(matches!(
        Box::pin(f.repo.authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            legacy.operation_id,
            packet
        ))
        .await,
        Err(CompanionError::Conflict("retained_return_target_changed"))
    ));
    assert_eq!(Box::pin(return_mutation_facts(&pool, &f)).await?, before);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        queue
    );
    Ok(())
}
