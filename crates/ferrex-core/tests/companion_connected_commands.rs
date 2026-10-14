//! Real PostgreSQL connected service controls; no native adapter or real account.
#[path = "companion_connected_commands/boundary.rs"]
mod boundary;
#[path = "companion_connected_commands/channel_controls.rs"]
mod channel_controls;
#[path = "companion_connected_commands/channel_next.rs"]
mod channel_next;
#[path = "companion_connected_commands/channel_source.rs"]
mod channel_source;
#[path = "companion_connected_commands/channel_start.rs"]
mod channel_start;
#[path = "companion_connected_commands/idle_controls.rs"]
mod idle_controls;
#[path = "companion_connected_commands/next_episode.rs"]
mod next_episode;
#[path = "companion_connected_commands/now_return.rs"]
mod now_return;
#[path = "companion_connected_commands/ordinary_replacement.rs"]
mod ordinary_replacement;
#[path = "companion_connected_commands/personal.rs"]
mod personal;
#[path = "companion_connected_commands/playback_recovery.rs"]
mod playback_recovery;
#[path = "companion_connected_commands/queue_resume.rs"]
mod queue_resume;
#[path = "companion_connected_commands/queue_storage.rs"]
mod queue_storage;
#[path = "companion_connected_commands/queued_recovery.rs"]
mod queued_recovery;
#[path = "companion_connected_commands/recovery.rs"]
mod recovery;
#[path = "companion_connected_commands/selected_start.rs"]
mod selected_start;
#[path = "companion_connected_commands/transfer.rs"]
mod transfer;
#[path = "companion_connected_commands/transfer_recovery.rs"]
mod transfer_recovery;
use anyhow::Result;
use chrono::{Duration, Utc};
use ferrex_core::{
    api::types::companion::{connected::*, operations::LocalSupersession, *},
    database::{
        repositories::{
            companion::{CompanionError, PostgresCompanionRepository},
            content_access::PostgresContentAccessRepository,
            watch_status::PostgresWatchStatusRepository,
        },
        repository_ports::{
            content_access::ContentAccessRepository,
            watch_status::IdentifiedWatchStatusRepository,
        },
    },
    domain::{
        companion::CompanionActor, content_access::AuthorizedCorpus, watch::*,
    },
};
use ferrex_model::{MediaID, MovieID};
use sqlx::PgPool;
use uuid::Uuid;
const CONTROLS: &[ActionKind] = &[
    ActionKind::Play,
    ActionKind::Pause,
    ActionKind::Seek,
    ActionKind::SetVolume,
    ActionKind::SetMuted,
    ActionKind::SelectAudio,
    ActionKind::SelectSubtitle,
];
struct Fixture {
    owner: Uuid,
    controller: CompanionActor,
    receiver: CompanionActor,
    sibling: CompanionActor,
    corpus: AuthorizedCorpus,
    incarnation: Uuid,
    selection: SelectionGrant,
    grant: ConnectedGrant,
    snapshot: ReceiverSnapshot,
    repo: PostgresCompanionRepository,
}
async fn actor(pool: &PgPool, owner: Uuid) -> Result<CompanionActor> {
    let device = Uuid::now_v7();
    let session = Uuid::now_v7();
    sqlx::query("INSERT INTO auth_device_sessions(id,user_id,device_fingerprint,device_name,status,first_authenticated_by,trusted_until,metadata) VALUES($1,$2,$3,'Connected control fixture','trusted',$2,now()+interval '1 day',$4)")
        .bind(device).bind(owner).bind(device.simple().to_string().repeat(2)).bind(serde_json::json!({"device_id":Uuid::now_v7()})).execute(pool).await?;
    sqlx::query("INSERT INTO auth_sessions(id,user_id,device_session_id,session_token_hash,expires_at) VALUES($1,$2,$3,$4,now()+interval '1 hour')")
        .bind(session).bind(owner).bind(device).bind(session.simple().to_string().repeat(2)).execute(pool).await?;
    Ok(CompanionActor {
        owner_id: owner,
        auth_session_id: session,
    })
}
async fn fixture(pool: &PgPool) -> Result<Fixture> {
    let owner = Uuid::now_v7();
    let library = Uuid::now_v7();
    let media = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Connected control fixture')")
        .bind(owner).bind(format!("connected-control-{owner}")).execute(pool).await?;
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,'Connected controls','movies',ARRAY['/fixture/controls'],false,false)")
        .bind(library).execute(pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'controls.mkv',100)")
        .bind(file).bind(library).bind(media).bind(format!("/fixture/controls/{media}.mkv")).execute(pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,550,'Connected control movie',1)")
        .bind(media).bind(library).bind(file).execute(pool).await?;
    let receiver = actor(pool, owner).await?;
    let controller = actor(pool, owner).await?;
    let sibling = actor(pool, owner).await?;
    let repo = PostgresCompanionRepository::new(pool.clone())
        .with_connected_controls(CONTROLS)?;
    let target = repo
        .register(
            receiver,
            RegisterReceiver {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                expected_incarnation: None,
                platform: ReceiverPlatform::AndroidTv,
                protocol_version: 1,
                supported_actions: vec![],
            },
        )
        .await?;
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(owner)
        .await?;
    let binding = PostgresWatchStatusRepository::new(pool.clone())
        .begin_ordinary_viewing_authorized(
            &corpus,
            target.client_device_id,
            &BeginOrdinaryViewingRequest {
                command_id: Uuid::now_v7(),
                media_id: MediaID::Movie(MovieID(media)),
                intent: OrdinaryViewingStartIntent::Resume,
                resume_viewing_id: None,
            },
        )
        .await?;
    let snapshot = ReceiverSnapshot {
        version: 1,
        fence: ReceiverFence {
            incarnation: target.incarnation,
            control_epoch: 0,
            local_generation: 1,
        },
        sequence: 1,
        context: Some(PlaybackContext::Ordinary { binding }),
        state: RuntimeState::Playing,
        position: Some(ConfirmedPosition {
            event_sequence: 1,
            position_ms: 42_000,
            duration_ms: Some(100_000),
        }),
        volume: Some(PlayerVolume {
            level: 500,
            muted: false,
        }),
        audio_tracks: vec![
            Track {
                id: "audio:1".into(),
                label: "English".into(),
                language: Some("en".into()),
            },
            Track {
                id: "audio:2".into(),
                label: "French".into(),
                language: Some("fr".into()),
            },
        ],
        subtitle_tracks: vec![Track {
            id: "sub:1".into(),
            label: "English".into(),
            language: Some("en".into()),
        }],
        selected_audio: Some("audio:1".into()),
        selected_subtitle: None,
        capabilities: ReceiverCapabilities {
            contexts: vec![ContextKind::Ordinary],
            actions: CONTROLS.to_vec(),
        },
    };
    repo.publish_connected_state(
        receiver,
        target.incarnation,
        snapshot.clone(),
    )
    .await?;
    let selection = repo
        .select(
            controller,
            SelectTarget {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                target_device_session_id: target.device_session_id,
                expected_incarnation: target.incarnation,
            },
        )
        .await?;
    let grant = repo
        .connect_selection(
            controller,
            ConnectSelection {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                selection_grant_id: selection.grant_id,
                expected_revision: selection.revision as u64,
            },
        )
        .await?;
    Ok(Fixture {
        owner,
        controller,
        receiver,
        sibling,
        corpus,
        incarnation: target.incarnation,
        selection,
        grant,
        snapshot,
        repo,
    })
}
fn command(f: &Fixture, action: Action) -> SubmitCommand {
    let now = Utc::now();
    SubmitCommand {
        version: 1,
        operation_id: Uuid::now_v7(),
        issued_at: now,
        expires_at: now + Duration::seconds(30),
        grant_id: f.grant.grant_id,
        grant_revision: f.grant.revision,
        expected: f.snapshot.expected(),
        action,
    }
}
async fn authorize(
    f: &Fixture,
    request: &SubmitCommand,
) -> Result<ExecutionPermit> {
    let page = f
        .repo
        .connected_command_events(f.receiver, f.incarnation, 0)
        .await?;
    let delivery = page
        .events
        .iter()
        .find(|e| e.receipt.operation_id == request.operation_id)
        .unwrap();
    assert_eq!(delivery.payload_digest.len(), 64);
    f.repo
        .connected_command_delivered(
            f.receiver,
            request.operation_id,
            AcknowledgeDelivery {
                payload_digest: delivery.payload_digest.clone(),
            },
        )
        .await?;
    Ok(f.repo
        .authorize_connected_command(
            f.receiver,
            &f.corpus,
            request.operation_id,
            AuthorizeCommand {
                payload_digest: delivery.payload_digest.clone(),
                snapshot: f.snapshot.clone(),
            },
        )
        .await?)
}
fn observed(f: &Fixture, permit: &ExecutionPermit) -> ObservedCommand {
    let mut s = f.snapshot.clone();
    s.sequence += 1;
    let effect = match &permit.action {
        Action::Play => {
            s.state = RuntimeState::Playing;
            ObservedEffect::PlaybackState { playing: true }
        }
        Action::Pause => {
            s.state = RuntimeState::Paused;
            ObservedEffect::PlaybackState { playing: false }
        }
        Action::Seek { position_ms } => {
            let p = s.position.as_mut().unwrap();
            p.position_ms = *position_ms;
            p.event_sequence += 1;
            ObservedEffect::Seek {
                position: p.clone(),
            }
        }
        Action::SetVolume { level } => {
            s.volume.as_mut().unwrap().level = *level;
            ObservedEffect::Volume {
                volume: s.volume.clone().unwrap(),
            }
        }
        Action::SetMuted { muted } => {
            s.volume.as_mut().unwrap().muted = *muted;
            ObservedEffect::Volume {
                volume: s.volume.clone().unwrap(),
            }
        }
        Action::SelectAudio { track_id } => {
            s.selected_audio = Some(track_id.clone());
            ObservedEffect::Audio {
                track_id: track_id.clone(),
            }
        }
        Action::SelectSubtitle { track_id } => {
            s.selected_subtitle = track_id.clone();
            ObservedEffect::Subtitle {
                track_id: track_id.clone(),
            }
        }
        _ => panic!("unsupported fixture action"),
    };
    ObservedCommand {
        execution_id: permit.execution_id,
        progress: None,
        effect,
        snapshot: s,
    }
}
async fn watch_snapshot(
    pool: &PgPool,
    owner: Uuid,
) -> Result<serde_json::Value> {
    Ok(sqlx::query_scalar("SELECT jsonb_build_object('viewings',(SELECT jsonb_agg(to_jsonb(v)) FROM watch_viewings v WHERE owner_id=$1),'events',(SELECT jsonb_agg(to_jsonb(e)) FROM watch_events e WHERE owner_id=$1),'receipts',(SELECT jsonb_agg(to_jsonb(r)) FROM watch_command_receipts r WHERE owner_id=$1),'global',(SELECT jsonb_agg(to_jsonb(g)) FROM user_global_watch_state g WHERE owner_id=$1))")
        .bind(owner).fetch_one(pool).await?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_commands_actual_controls_are_durable_one_shot_and_default_off(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let disabled = PostgresCompanionRepository::new(pool.clone());
    let r = command(&f, Action::Pause);
    assert!(matches!(
        disabled
            .submit_connected_command(f.controller, &f.corpus, r)
            .await,
        Err(CompanionError::Conflict("unsupported_action"))
    ));
    assert!(
        disabled
            .connected_capabilities(f.controller)
            .await?
            .actions
            .is_empty()
    );
    let before = watch_snapshot(&pool, f.owner).await?;
    for action in [
        Action::Pause,
        Action::Play,
        Action::Seek {
            position_ms: 60_000,
        },
        Action::SetVolume { level: 700 },
        Action::SetMuted { muted: true },
        Action::SelectAudio {
            track_id: "audio:2".into(),
        },
        Action::SelectSubtitle {
            track_id: Some("sub:1".into()),
        },
        Action::SelectSubtitle { track_id: None },
    ] {
        let request = command(&f, action);
        let accepted = f
            .repo
            .submit_connected_command(f.controller, &f.corpus, request.clone())
            .await?;
        assert_eq!(accepted.execution, Execution::Pending);
        assert!(accepted.execution_id.is_none());
        assert_eq!(
            f.repo
                .submit_connected_command(
                    f.controller,
                    &f.corpus,
                    request.clone()
                )
                .await?,
            accepted
        );
        let permit = authorize(&f, &request).await?;
        let fact = f
            .repo
            .connected_command_receipt(f.controller, request.operation_id)
            .await?;
        assert_eq!(fact.execution, Execution::Authorized);
        assert_eq!(fact.execution_id, Some(permit.execution_id));
        assert!(
            matches!(authorize(&f,&request).await,Err(error) if error.to_string().contains("execution_already_authorized"))
        );
        let report = observed(&f, &permit);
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
                .observe_connected_command(
                    f.receiver,
                    &f.corpus,
                    request.operation_id,
                    report.clone()
                )
                .await?,
            receipt
        );
        f.snapshot = report.snapshot;
    }
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before); // Pure controls are not a second progress writer.
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_commands_scope_immutability_busy_cancel_unknown_and_local_fences(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let request = command(&f, Action::Pause);
    let accepted = f
        .repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    assert!(matches!(
        f.repo
            .connected_command_receipt(f.sibling, request.operation_id)
            .await,
        Err(CompanionError::NotFound)
    ));
    assert!(matches!(
        f.repo
            .authorize_connected_command(
                f.sibling,
                &f.corpus,
                request.operation_id,
                AuthorizeCommand {
                    payload_digest: "0".repeat(64),
                    snapshot: f.snapshot.clone()
                }
            )
            .await,
        Err(CompanionError::NotFound)
    ));
    let mut changed = request.clone();
    changed.action = Action::Play;
    assert!(matches!(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, changed)
            .await,
        Err(CompanionError::Conflict("command_id_reused"))
    ));
    assert!(matches!(
        f.repo
            .submit_connected_command(
                f.controller,
                &f.corpus,
                command(&f, Action::Play)
            )
            .await,
        Err(CompanionError::Conflict("receiver_busy"))
    ));
    assert!(matches!(
        f.repo
            .connected_command_delivered(
                f.receiver,
                request.operation_id,
                AcknowledgeDelivery {
                    payload_digest: "0".repeat(64)
                }
            )
            .await,
        Err(CompanionError::Conflict("delivery_digest_changed"))
    ));
    assert_eq!(
        f.repo
            .cancel_connected_command(
                f.controller,
                request.operation_id,
                CancelCommand {
                    expected_sequence: accepted.sequence
                }
            )
            .await?
            .execution,
        Execution::Cancelled
    );
    assert!(authorize(&f, &request).await.is_err());
    let active = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, active.clone())
        .await?;
    let permit = authorize(&f, &active).await?;
    assert!(
        f.repo
            .cancel_connected_command(
                f.controller,
                active.operation_id,
                CancelCommand {
                    expected_sequence: 2
                }
            )
            .await
            .is_err()
    );
    assert_eq!(
        f.repo
            .fail_connected_command(
                f.receiver,
                active.operation_id,
                ReportFailure {
                    execution_id: permit.execution_id,
                    kind: FailureKind::Unknown
                }
            )
            .await?
            .execution,
        Execution::Unknown
    );
    assert!(matches!(
        f.repo
            .submit_connected_command(
                f.controller,
                &f.corpus,
                command(&f, Action::Play)
            )
            .await,
        Err(CompanionError::Conflict("receiver_busy"))
    ));
    // Positive no-effect witness, unlike an uncertain transport failure, closes execution.
    assert_eq!(
        f.repo
            .fail_connected_command(
                f.receiver,
                active.operation_id,
                ReportFailure {
                    execution_id: permit.execution_id,
                    kind: FailureKind::BeforeEffect
                }
            )
            .await?
            .execution,
        Execution::FailedBeforeEffect
    );
    let local = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, local.clone())
        .await?;
    let old = authorize(&f, &local).await?;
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
    assert_eq!(
        f.repo
            .connected_command_receipt(f.controller, local.operation_id)
            .await?
            .execution,
        Execution::Superseded
    );
    assert!(
        f.repo
            .observe_connected_command(
                f.receiver,
                &f.corpus,
                local.operation_id,
                observed(&f, &old)
            )
            .await
            .is_err()
    );
    f.repo.revoke(f.controller, f.selection.grant_id).await?;
    assert!(
        f.repo
            .submit_connected_command(
                f.controller,
                &f.corpus,
                command(&f, Action::Play)
            )
            .await
            .is_err()
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_commands_observation_hook_and_receipt_commit_or_rollback_together(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let request = command(
        &f,
        Action::Seek {
            position_ms: 95_000,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let permit = authorize(&f, &request).await?;
    let mut report = observed(&f, &permit);
    let Some(PlaybackContext::Ordinary { binding }) = &report.snapshot.context
    else {
        unreachable!()
    };
    let binding = binding.clone();
    let revision:i64=sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(binding.viewing_id).fetch_one(&pool).await?;
    let position = report.snapshot.position.clone().unwrap();
    let progress = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        binding: binding.clone(),
        local_engine_generation: report.snapshot.fence.local_generation,
        event_sequence: position.event_sequence,
        position_ms: position.position_ms,
        duration_ms: position.duration_ms,
        terminal: OrdinaryViewingTerminal::Heartbeat,
        expected_viewing_revision: revision as u64,
    };
    report.progress = Some(IdentifiedObservation::Ordinary {
        request: progress.clone(),
    });
    let before = watch_snapshot(&pool, f.owner).await?;
    sqlx::raw_sql("CREATE FUNCTION connected_test_abort_observed() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='observed' THEN RAISE EXCEPTION 'fixture observed save failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER connected_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION connected_test_abort_observed();").execute(&pool).await?;
    assert!(
        f.repo
            .observe_connected_command(
                f.receiver,
                &f.corpus,
                request.operation_id,
                report.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let phases: i64 = sqlx::query_scalar("SELECT count(*) FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(
        phases, 0,
        "late caller failure must roll back phase capture and first fact"
    );
    assert_eq!(
        f.repo
            .connected_command_receipt(f.controller, request.operation_id)
            .await?
            .execution,
        Execution::Authorized
    );
    sqlx::raw_sql("DROP TRIGGER connected_test_abort ON companion_connected_operations; DROP FUNCTION connected_test_abort_observed();").execute(&pool).await?;
    assert_eq!(
        f.repo
            .observe_connected_command(
                f.receiver,
                &f.corpus,
                request.operation_id,
                report.clone()
            )
            .await?
            .execution,
        Execution::Observed
    );
    let committed = watch_snapshot(&pool, f.owner).await?;
    let phase: (Uuid, serde_json::Value, serde_json::Value) = sqlx::query_as("SELECT domain_command_id,request,first_fact FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='observe'")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(phase.0, progress.command_id);
    assert_eq!(
        phase.1,
        serde_json::json!({"kind":"observe","request": progress})
    );
    let fact: OrdinaryViewingReceipt = serde_json::from_value(phase.2.clone())?;
    assert_eq!(fact.command_id, progress.command_id);
    assert!(sqlx::query("UPDATE companion_connected_domain_attempts SET request=jsonb_set(request,'{request,event_sequence}','999') WHERE owner_id=$1 AND operation_id=$2")
        .bind(f.owner).bind(request.operation_id).execute(&pool).await.is_err());
    assert!(sqlx::query("UPDATE companion_connected_domain_attempts SET first_fact='{}'::jsonb WHERE owner_id=$1 AND operation_id=$2")
        .bind(f.owner).bind(request.operation_id).execute(&pool).await.is_err());
    assert!(sqlx::query("DELETE FROM watch_command_receipts WHERE owner_id=$1 AND command_id=$2")
        .bind(f.owner).bind(progress.command_id).execute(&pool).await.is_err());
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    watch
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            binding.device_id,
            binding.viewing_id,
            &progress,
        )
        .await?;
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    let count:i64=sqlx::query_scalar("SELECT count(*) FROM watch_events WHERE owner_id=$1 AND kind='completion'").bind(f.owner).fetch_one(&pool).await?;
    assert_eq!(count, 1);
    // Conversely, a normal reporter's admitted request satisfies a later
    // companion observation without an equal-sequence/new-ID ledger write.
    f.snapshot = report.snapshot;
    let next = command(
        &f,
        Action::Seek {
            position_ms: 60_000,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, next.clone())
        .await?;
    let permit = authorize(&f, &next).await?;
    let mut report = observed(&f, &permit);
    let revision:i64=sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(binding.viewing_id).fetch_one(&pool).await?;
    let p = report.snapshot.position.clone().unwrap();
    let normal = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        binding: binding.clone(),
        local_engine_generation: report.snapshot.fence.local_generation,
        event_sequence: p.event_sequence,
        position_ms: p.position_ms,
        duration_ms: p.duration_ms,
        terminal: OrdinaryViewingTerminal::Heartbeat,
        expected_viewing_revision: revision as u64,
    };
    watch
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            binding.device_id,
            binding.viewing_id,
            &normal,
        )
        .await?;
    let normal_committed = watch_snapshot(&pool, f.owner).await?;
    report.progress = Some(IdentifiedObservation::Ordinary { request: normal });
    f.repo
        .observe_connected_command(
            f.receiver,
            &f.corpus,
            next.operation_id,
            report,
        )
        .await?;
    assert_eq!(watch_snapshot(&pool, f.owner).await?, normal_committed);
    let phase_count: i64 = sqlx::query_scalar("SELECT count(*) FROM companion_connected_domain_attempts WHERE owner_id=$1 AND phase='observe' AND first_fact IS NOT NULL")
        .bind(f.owner).fetch_one(&pool).await?;
    assert_eq!(phase_count, 2);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_commands_changed_grant_revision_and_readiness_refuse_fresh_effects(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pending = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, pending.clone())
        .await?;
    sqlx::query("UPDATE companion_connected_grants SET revision=2 WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(f.grant.grant_id).execute(&pool).await?;
    assert_eq!(
        f.repo
            .connected_command_receipt(f.controller, pending.operation_id)
            .await?
            .execution,
        Execution::Superseded
    );
    f.grant.revision = 2;
    let active = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, active.clone())
        .await?;
    let permit = authorize(&f, &active).await?;
    sqlx::query("UPDATE companion_connected_grants SET revision=3 WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(f.grant.grant_id).execute(&pool).await?;
    assert!(matches!(
        f.repo
            .observe_connected_command(
                f.receiver,
                &f.corpus,
                active.operation_id,
                observed(&f, &permit)
            )
            .await,
        Err(CompanionError::Conflict("selection_changed"))
    ));
    assert_eq!(
        f.repo
            .connected_command_receipt(f.controller, active.operation_id)
            .await?
            .execution,
        Execution::Unknown
    );
    // Preserve the existing initialization boundary while keeping factual
    // reconciliation available. A fresh request must not create any effects.
    f.grant.revision = 3;
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=false WHERE account_id=$1").bind(f.owner).execute(&pool).await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    let request = command(&f, Action::Play);
    let rejected = f
        .repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await;
    // Unknown execution still serializes this receiver; after a positive local
    // fence rotation, readiness remains the reason a fresh command is refused.
    assert!(matches!(
        rejected,
        Err(CompanionError::Conflict("receiver_busy"))
    ));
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
    f.snapshot.fence.control_epoch = 1;
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let fresh = command(&f, Action::Play);
    assert!(matches!(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, fresh)
            .await,
        Err(CompanionError::Conflict(
            "watch_state_initialization_required"
        ))
    ));
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, active)
            .await?
            .execution,
        Execution::Superseded
    );
    // Even an integration-enabled service must not expose ordinary controls
    // for an idle receiver merely because its native adapter declares them.
    f.snapshot.fence.local_generation += 1;
    f.snapshot.sequence += 1;
    f.snapshot.context = None;
    f.snapshot.position = None;
    f.snapshot.state = RuntimeState::Idle;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    assert!(
        f.repo
            .read_connected_state(f.controller, f.grant.grant_id)
            .await?
            .unwrap()
            .capabilities
            .actions
            .is_empty()
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_commands_retired_pending_receiver_does_not_pin_active_quota(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let previous = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, previous.clone())
        .await?;
    let target = f
        .repo
        .register(
            f.receiver,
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
    f.incarnation = target.incarnation;
    f.snapshot.fence.incarnation = target.incarnation;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    f.selection = f
        .repo
        .select(
            f.controller,
            SelectTarget {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                target_device_session_id: target.device_session_id,
                expected_incarnation: target.incarnation,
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
    let current = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, current)
        .await?;
    // Observe durable housekeeping before GET readback itself can refresh the
    // old row. Retired, never-authorized work must stop occupying active quota.
    let state:String=sqlx::query_scalar("SELECT execution FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(previous.operation_id).fetch_one(&pool).await?;
    assert_eq!(state, "superseded");
    let old = f
        .repo
        .connected_command_receipt(f.controller, previous.operation_id)
        .await?;
    assert_eq!(old.execution, Execution::Superseded);
    assert!(old.execution_id.is_none());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_review_permit_and_durable_deadline_follow_current_authority(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    sqlx::query("UPDATE companion_connected_grants SET expires_at=clock_timestamp()+interval '5 seconds' WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(f.grant.grant_id).execute(&pool).await?;
    let grant_deadline: chrono::DateTime<Utc> = sqlx::query_scalar("SELECT expires_at FROM companion_connected_grants WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(f.grant.grant_id).fetch_one(&pool).await?;
    let request = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let permit = authorize(&f, &request).await?;
    assert_eq!(permit.expires_at, grant_deadline);
    let durable: chrono::DateTime<Utc> = sqlx::query_scalar("SELECT (document->>'execution_deadline')::timestamptz FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(durable, permit.expires_at);
    f.repo
        .fail_connected_command(
            f.receiver,
            request.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::BeforeEffect,
            },
        )
        .await?;
    // Authority shortened after selection must also clamp a longer grant.
    sqlx::query("UPDATE companion_connected_grants SET expires_at=clock_timestamp()+interval '30 seconds' WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(f.grant.grant_id).execute(&pool).await?;
    sqlx::query("UPDATE auth_sessions SET expires_at=clock_timestamp()+interval '5 seconds' WHERE id=$1")
        .bind(f.receiver.auth_session_id).execute(&pool).await?;
    let session_deadline: chrono::DateTime<Utc> =
        sqlx::query_scalar("SELECT expires_at FROM auth_sessions WHERE id=$1")
            .bind(f.receiver.auth_session_id)
            .fetch_one(&pool)
            .await?;
    let request = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let permit = authorize(&f, &request).await?;
    assert_eq!(permit.expires_at, session_deadline);
    let durable: chrono::DateTime<Utc> = sqlx::query_scalar("SELECT (document->>'execution_deadline')::timestamptz FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(durable, session_deadline);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_review_first_completion_can_trail_passive_status_without_rewind(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let request = command(
        &f,
        Action::Seek {
            position_ms: 95_000,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let permit = authorize(&f, &request).await?;
    let mut report = observed(&f, &permit); // completion snapshot N+1
    let Some(PlaybackContext::Ordinary { binding }) = &report.snapshot.context
    else {
        unreachable!()
    };
    let binding = binding.clone();
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(binding.viewing_id).fetch_one(&pool).await?;
    let p = report.snapshot.position.clone().unwrap();
    let progress = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        binding: binding.clone(),
        local_engine_generation: report.snapshot.fence.local_generation,
        event_sequence: p.event_sequence,
        position_ms: p.position_ms,
        duration_ms: p.duration_ms,
        terminal: OrdinaryViewingTerminal::Heartbeat,
        expected_viewing_revision: revision as u64,
    };
    report.progress = Some(IdentifiedObservation::Ordinary {
        request: progress.clone(),
    });
    let mut latest = report.snapshot.clone();
    latest.sequence += 1; // passive status N+2 arrives first
    latest.position.as_mut().unwrap().event_sequence += 1;
    latest.position.as_mut().unwrap().position_ms = 96_000;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, latest.clone())
        .await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    let mut wrong_fence = report.clone();
    wrong_fence.snapshot.fence.control_epoch += 1;
    assert!(
        f.repo
            .observe_connected_command(
                f.receiver,
                &f.corpus,
                request.operation_id,
                wrong_fence
            )
            .await
            .is_err()
    );
    // Borrowing a newer sequence for an older sample is still a conflicting
    // duplicate; keep the completion snapshot paired with its own witness.
    let mut mispaired = report.clone();
    mispaired.snapshot.sequence = latest.sequence;
    assert!(
        f.repo
            .observe_connected_command(
                f.receiver,
                &f.corpus,
                request.operation_id,
                mispaired
            )
            .await
            .is_err()
    );
    let mut stale_progress = report.clone();
    if let Some(IdentifiedObservation::Ordinary { request }) =
        &mut stale_progress.progress
    {
        request.expected_viewing_revision += 1;
    }
    assert!(
        f.repo
            .observe_connected_command(
                f.receiver,
                &f.corpus,
                request.operation_id,
                stale_progress
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .connected_command_receipt(f.controller, request.operation_id)
            .await?
            .execution,
        Execution::Authorized
    );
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
            .unwrap(),
        latest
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
            .read_connected_state(f.controller, f.grant.grant_id)
            .await?
            .unwrap(),
        latest
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM watch_events WHERE owner_id=$1 AND kind='completion'")
        .bind(f.owner).fetch_one(&pool).await?;
    assert_eq!(count, 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_review_enrollment_is_factual_own_receiver_bootstrap(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let receiver = f
        .repo
        .register(
            f.sibling,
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
    let initial = f
        .repo
        .connected_receiver_enrollment(f.sibling, receiver.incarnation)
        .await?;
    assert_eq!(initial.receiver.incarnation, receiver.incarnation);
    assert_eq!(initial.control_epoch, 0);
    assert_eq!(initial.local_sequence, 0);
    assert_eq!(initial.snapshot_sequence, None);
    assert!(matches!(
        f.repo
            .connected_receiver_enrollment(f.controller, receiver.incarnation)
            .await,
        Err(CompanionError::NotFound)
    ));
    f.repo
        .local_supersession(
            f.sibling,
            receiver.incarnation,
            LocalSupersession {
                expected_control_epoch: 0,
                local_sequence: 7,
            },
        )
        .await?;
    let resumed = f
        .repo
        .connected_receiver_enrollment(f.sibling, receiver.incarnation)
        .await?;
    assert_eq!(resumed.control_epoch, 1);
    assert_eq!(resumed.local_sequence, 7);
    assert_eq!(resumed.snapshot_sequence, None);
    let existing = f
        .repo
        .connected_receiver_enrollment(f.receiver, f.incarnation)
        .await?;
    assert_eq!(existing.snapshot_sequence, Some(f.snapshot.sequence));
    f.repo
        .register(
            f.sibling,
            RegisterReceiver {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                expected_incarnation: Some(receiver.incarnation),
                platform: ReceiverPlatform::Iced,
                protocol_version: 1,
                supported_actions: vec![],
            },
        )
        .await?;
    assert!(matches!(
        f.repo
            .connected_receiver_enrollment(f.sibling, receiver.incarnation)
            .await,
        Err(CompanionError::Conflict("receiver_unavailable"))
    ));
    assert!(
        f.repo.connected_capabilities(f.controller).await?.transfer == false
    );
    Ok(())
}
