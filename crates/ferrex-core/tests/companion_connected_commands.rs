//! Real PostgreSQL connected service controls; no native adapter or real account.
#[path = "companion_connected_commands/reliable.rs"]
mod reliable;

#[path = "companion_connected_commands/consolidation.rs"]
mod consolidation;

#[path = "companion_connected_commands/separate_enrollment.rs"]
mod separate_enrollment;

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
        native_observation_revision: None,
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
    let permit = seed_historical_control(&pool, &f, &request, true)
        .await?
        .unwrap();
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
    latest.capabilities.actions.clear(); // Ordinary controls are advertised by live state only.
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
    latest.capabilities.actions.clear(); // Ordinary controls are advertised by live state only.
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

/// Pre-upgrade rows are fixture data, never freshly authorized through production
/// HTTP/repository entry points. Preserve them to exercise factual recovery.
async fn seed_historical_control(
    pool: &PgPool,
    f: &Fixture,
    request: &SubmitCommand,
    authorized: bool,
) -> Result<Option<ExecutionPermit>> {
    use ferrex_core::domain::companion::connected::ConnectedOperation;
    use sha2::{Digest, Sha256};
    let mut operation = ConnectedOperation::accept(
        request.clone(),
        &f.snapshot,
        &f.snapshot.capabilities,
        Utc::now(),
    )?;
    let permit = if authorized {
        Some(operation.authorize(
            Uuid::now_v7(),
            &f.snapshot,
            &f.snapshot.capabilities,
            Utc::now(),
        )?)
    } else {
        None
    };
    let identity = |actor: CompanionActor| async move {
        sqlx::query_as::<_, (Uuid, Uuid)>("SELECT s.device_session_id,(d.metadata->>'device_id')::uuid FROM auth_sessions s JOIN auth_device_sessions d ON d.id=s.device_session_id WHERE s.id=$1")
            .bind(actor.auth_session_id).fetch_one(pool).await
    };
    let (controller_device, controller_client) = identity(f.controller).await?;
    let (receiver_device, receiver_client) = identity(f.receiver).await?;
    let payload = serde_json::to_value(request)?;
    let digest = hex::encode(Sha256::digest(serde_json::to_vec(&payload)?));
    f.repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    sqlx::query("INSERT INTO companion_connected_operations(owner_id,id,controller_session_id,receiver_session_id,incarnation,grant_id,request,digest,document,execution,expires_at,retained_until,endpoint_identity_version,origin_server_id,controller_device_session_id,controller_client_device_id,receiver_device_session_id,receiver_client_device_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$17,$10,$11,1,$12,$13,$14,$15,$16)")
        .bind(f.owner).bind(request.operation_id).bind(f.controller.auth_session_id).bind(f.receiver.auth_session_id).bind(f.incarnation).bind(request.grant_id)
        .bind(payload).bind(digest).bind(serde_json::to_value(&operation)?).bind(request.expires_at).bind(Utc::now()+Duration::days(7))
        .bind(f.corpus.server_id()).bind(controller_device).bind(controller_client).bind(receiver_device).bind(receiver_client)
        .bind(if authorized { "authorized" } else { "pending" }).execute(pool).await?;
    let sequence: i64 = sqlx::query_scalar("INSERT INTO companion_connected_sequences(owner_id,sequence) VALUES($1,1) ON CONFLICT(owner_id) DO UPDATE SET sequence=companion_connected_sequences.sequence+1 RETURNING sequence")
        .bind(f.owner).fetch_one(pool).await?;
    sqlx::query("INSERT INTO companion_connected_events(owner_id,sequence,incarnation,operation_id) VALUES($1,$2,$3,$4)")
        .bind(f.owner).bind(sequence).bind(f.incarnation).bind(request.operation_id).execute(pool).await?;
    Ok(permit)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn ordinary_controls_require_live_transport_without_durable_rows_or_watch_writes(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    for action in [
        Action::Play,
        Action::Pause,
        Action::Seek { position_ms: 5000 },
        Action::SetVolume { level: 500 },
        Action::SetMuted { muted: true },
        Action::SelectAudio {
            track_id: "audio:2".into(),
        },
        Action::SelectSubtitle { track_id: None },
    ] {
        assert!(matches!(
            f.repo
                .submit_connected_command(
                    f.controller,
                    &f.corpus,
                    command(&f, action)
                )
                .await,
            Err(CompanionError::Conflict("live_control_required"))
        ));
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_connected_operations WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(count, 0);
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn historical_control_receipts_remain_factual_without_fresh_execution_authority(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let request = command(&f, Action::Pause);
    seed_historical_control(&pool, &f, &request, true).await?;
    let before = f
        .repo
        .connected_command_receipt(f.controller, request.operation_id)
        .await?;
    assert_eq!(before.execution, Execution::Authorized);
    assert_eq!(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, request.clone())
            .await?,
        before
    );
    assert!(
        authorize(&f, &request)
            .await
            .unwrap_err()
            .to_string()
            .contains("live_control_required")
    );
    assert_eq!(
        f.repo
            .connected_command_receipt(f.controller, request.operation_id)
            .await?
            .execution,
        Execution::Authorized
    );
    Ok(())
}
