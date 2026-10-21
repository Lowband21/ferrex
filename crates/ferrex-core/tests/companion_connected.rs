//! Disposable PostgreSQL status/grant authority. No receiver effects or real accounts.
use anyhow::Result;
use chrono::Utc;
use ferrex_core::{
    api::types::companion::{connected::*, *},
    database::repositories::companion::{
        CompanionError, PostgresCompanionRepository,
    },
    domain::companion::CompanionActor,
};
use sqlx::PgPool;
use uuid::Uuid;

async fn owner(pool: &PgPool) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Connected fixture')")
        .bind(id).bind(format!("connected-{id}")).execute(pool).await?;
    Ok(id)
}
async fn actor(pool: &PgPool, owner_id: Uuid) -> Result<CompanionActor> {
    let device = Uuid::now_v7();
    let session = Uuid::now_v7();
    sqlx::query("INSERT INTO auth_device_sessions(id,user_id,device_fingerprint,device_name,status,first_authenticated_by,trusted_until,metadata) VALUES($1,$2,$3,'Connected receiver','trusted',$2,now()+interval '1 day',$4)")
        .bind(device).bind(owner_id).bind(device.simple().to_string().repeat(2)).bind(serde_json::json!({"device_id":Uuid::now_v7()})).execute(pool).await?;
    sqlx::query("INSERT INTO auth_sessions(id,user_id,device_session_id,session_token_hash,expires_at) VALUES($1,$2,$3,$4,now()+interval '1 hour')")
        .bind(session).bind(owner_id).bind(device).bind(session.simple().to_string().repeat(2)).execute(pool).await?;
    Ok(CompanionActor {
        owner_id,
        auth_session_id: session,
    })
}
async fn receiver(
    repo: &PostgresCompanionRepository,
    actor: CompanionActor,
) -> Result<ReceiverPresence> {
    Ok(repo
        .register(
            actor,
            RegisterReceiver {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                expected_incarnation: None,
                platform: ReceiverPlatform::Iced,
                protocol_version: 1,
                supported_actions: vec![],
            },
        )
        .await?)
}
fn idle(incarnation: Uuid) -> ReceiverSnapshot {
    ReceiverSnapshot {
        native_observation_revision: None,
        version: 1,
        fence: ReceiverFence {
            incarnation,
            control_epoch: 0,
            local_generation: 1,
        },
        sequence: 1,
        context: None,
        state: RuntimeState::Idle,
        position: None,
        volume: Some(PlayerVolume {
            level: 500,
            muted: false,
        }),
        audio_tracks: vec![],
        subtitle_tracks: vec![],
        selected_audio: None,
        selected_subtitle: None,
        capabilities: ReceiverCapabilities {
            contexts: vec![ContextKind::Ordinary],
            actions: vec![ActionKind::Pause],
        },
    }
}
async fn selected(
    repo: &PostgresCompanionRepository,
    controller: CompanionActor,
    target: &ReceiverPresence,
) -> Result<SelectionGrant> {
    Ok(repo
        .select(
            controller,
            SelectTarget {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                target_device_session_id: target.device_session_id,
                expected_incarnation: target.incarnation,
            },
        )
        .await?)
}
fn connect(grant: &SelectionGrant) -> ConnectSelection {
    ConnectSelection {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        selection_grant_id: grant.grant_id,
        expected_revision: grant.revision as u64,
    }
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_status_selection_is_account_session_scoped_and_truthful(
    pool: PgPool,
) -> Result<()> {
    let account = owner(&pool).await?;
    let other = owner(&pool).await?;
    let receiver_actor = actor(&pool, account).await?;
    let phone = actor(&pool, account).await?;
    let sibling = actor(&pool, account).await?;
    let foreign = actor(&pool, other).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let target = receiver(&repo, receiver_actor).await?;
    let snapshot = idle(target.incarnation);
    assert!(matches!(
        repo.publish_connected_state(
            phone,
            target.incarnation,
            snapshot.clone()
        )
        .await,
        Err(CompanionError::NotFound)
    ));
    assert!(matches!(
        repo.publish_connected_state(
            foreign,
            target.incarnation,
            snapshot.clone()
        )
        .await,
        Err(CompanionError::NotFound)
    ));
    repo.publish_connected_state(
        receiver_actor,
        target.incarnation,
        snapshot.clone(),
    )
    .await?;
    let selected = selected(&repo, phone, &target).await?;
    let request = connect(&selected);
    let grant = repo.connect_selection(phone, request.clone()).await?;
    assert!(grant.actions.is_empty());
    assert_eq!(
        repo.connect_selection(phone, request).await?.grant_id,
        grant.grant_id
    );
    assert!(matches!(
        repo.read_connected_state(sibling, grant.grant_id).await,
        Err(CompanionError::NotFound)
    ));
    assert!(matches!(
        repo.read_connected_state(foreign, grant.grant_id).await,
        Err(CompanionError::NotFound)
    ));
    let current = repo
        .read_connected_state(phone, grant.grant_id)
        .await?
        .unwrap();
    assert_eq!(current.fence, snapshot.fence);
    assert!(current.capabilities.actions.is_empty());
    let caps = repo.connected_capabilities(phone).await?;
    assert!(caps.target_state);
    assert!(
        !caps.command_lifecycle
            && !caps.queue
            && !caps.transfer
            && caps.actions.is_empty()
    );
    repo.revoke(phone, selected.grant_id).await?;
    assert!(matches!(
        repo.read_connected_state(phone, grant.grant_id).await,
        Err(CompanionError::Conflict("selection_changed"))
    ));
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_snapshot_cas_rejects_stale_payload_and_replaced_receiver(
    pool: PgPool,
) -> Result<()> {
    let account = owner(&pool).await?;
    let receiver_actor = actor(&pool, account).await?;
    let phone = actor(&pool, account).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let target = receiver(&repo, receiver_actor).await?;
    let first = idle(target.incarnation);
    assert_eq!(
        repo.publish_connected_state(
            receiver_actor,
            target.incarnation,
            first.clone()
        )
        .await?,
        first
    );
    assert_eq!(
        repo.publish_connected_state(
            receiver_actor,
            target.incarnation,
            first.clone()
        )
        .await?,
        first
    );
    let mut changed = first.clone();
    changed.volume.as_mut().unwrap().level = 700;
    assert!(matches!(
        repo.publish_connected_state(
            receiver_actor,
            target.incarnation,
            changed.clone()
        )
        .await,
        Err(CompanionError::Conflict("context_changed"))
    ));
    changed.sequence += 1;
    repo.publish_connected_state(receiver_actor, target.incarnation, changed)
        .await?;
    assert!(matches!(
        repo.publish_connected_state(receiver_actor, target.incarnation, first)
            .await,
        Err(CompanionError::Conflict("context_changed"))
    ));
    let selected = selected(&repo, phone, &target).await?;
    let grant = repo.connect_selection(phone, connect(&selected)).await?;
    repo.register(
        receiver_actor,
        RegisterReceiver {
            request_id: Uuid::now_v7(),
            issued_at: Utc::now(),
            expected_incarnation: Some(target.incarnation),
            platform: ReceiverPlatform::Iced,
            protocol_version: 1,
            supported_actions: vec![],
        },
    )
    .await?;
    assert!(matches!(
        repo.publish_connected_state(
            receiver_actor,
            target.incarnation,
            idle(target.incarnation)
        )
        .await,
        Err(CompanionError::Conflict("receiver_unavailable"))
    ));
    assert!(matches!(
        repo.read_connected_state(phone, grant.grant_id).await,
        Err(CompanionError::Conflict("selection_changed"))
    ));
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_second_explicit_target_keeps_source_grant_and_revocation_fences(
    pool: PgPool,
) -> Result<()> {
    let account = owner(&pool).await?;
    let phone = actor(&pool, account).await?;
    let a = actor(&pool, account).await?;
    let b = actor(&pool, account).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let source = receiver(&repo, a).await?;
    let destination = receiver(&repo, b).await?;
    repo.publish_connected_state(
        a,
        source.incarnation,
        idle(source.incarnation),
    )
    .await?;
    repo.publish_connected_state(
        b,
        destination.incarnation,
        idle(destination.incarnation),
    )
    .await?;
    let source_selection = selected(&repo, phone, &source).await?;
    let source_grant = repo
        .connect_selection(phone, connect(&source_selection))
        .await?;
    let destination_selection = selected(&repo, phone, &destination).await?;
    let destination_grant = repo
        .connect_selection(phone, connect(&destination_selection))
        .await?;
    assert_eq!(
        repo.read_grant(phone, source_selection.grant_id)
            .await?
            .state,
        SelectionState::Active
    );
    assert_eq!(
        repo.read_connected_state(phone, source_grant.grant_id)
            .await?
            .unwrap()
            .fence
            .incarnation,
        source.incarnation
    );
    assert_eq!(
        repo.read_connected_state(phone, destination_grant.grant_id)
            .await?
            .unwrap()
            .fence
            .incarnation,
        destination.incarnation
    );
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE id=$1")
        .bind(b.auth_session_id)
        .execute(&pool)
        .await?;
    assert!(
        repo.read_connected_state(phone, destination_grant.grant_id)
            .await
            .is_err()
    );
    assert!(
        repo.read_connected_state(phone, source_grant.grant_id)
            .await?
            .is_some()
    );
    // A different request UUID cannot recover a revoked account session's grant.
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE id=$1")
        .bind(phone.auth_session_id)
        .execute(&pool)
        .await?;
    assert!(repo.connected_capabilities(phone).await.is_err());
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn connected_ordinary_status_requires_real_binding_and_never_writes_progress(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::database::{
        repositories::{
            content_access::PostgresContentAccessRepository,
            watch_status::PostgresWatchStatusRepository,
        },
        repository_ports::{
            content_access::ContentAccessRepository,
            watch_status::IdentifiedWatchStatusRepository,
        },
    };
    use ferrex_core::domain::watch::{
        BeginOrdinaryViewingRequest, OrdinaryViewingStartIntent,
    };
    use ferrex_model::{MediaID, MovieID};
    let account = owner(&pool).await?;
    let target_actor = actor(&pool, account).await?;
    let phone = actor(&pool, account).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let target = receiver(&repo, target_actor).await?;
    let library = Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa")?;
    let media = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'connected.mkv',100)")
        .bind(file).bind(library).bind(media).bind(format!("/fixture/connected/{media}.mkv")).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,550,'Connected movie',1)")
        .bind(media).bind(library).bind(file).execute(&pool).await?;
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(account)
        .await?;
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let binding = watch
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
    let before: serde_json::Value = sqlx::query_scalar("SELECT to_jsonb(v) FROM watch_viewings v WHERE owner_id=$1 AND viewing_id=$2")
        .bind(account).bind(binding.viewing_id).fetch_one(&pool).await?;
    let mut report = idle(target.incarnation);
    report.context = Some(PlaybackContext::Ordinary {
        binding: binding.clone(),
    });
    report.state = RuntimeState::Playing;
    report.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 99_000,
        duration_ms: Some(100_000),
    });
    repo.publish_connected_state(
        target_actor,
        target.incarnation,
        report.clone(),
    )
    .await?;
    let selection = selected(&repo, phone, &target).await?;
    let grant = repo.connect_selection(phone, connect(&selection)).await?;
    let current = repo
        .read_connected_state(phone, grant.grant_id)
        .await?
        .unwrap();
    assert_eq!(current.context, report.context);
    assert!(current.capabilities.actions.is_empty());
    let after: serde_json::Value = sqlx::query_scalar("SELECT to_jsonb(v) FROM watch_viewings v WHERE owner_id=$1 AND viewing_id=$2")
        .bind(account).bind(binding.viewing_id).fetch_one(&pool).await?;
    assert_eq!(before, after);
    let completions: i64 = sqlx::query_scalar("SELECT count(*) FROM watch_events WHERE owner_id=$1 AND kind='completion'")
        .bind(account).fetch_one(&pool).await?;
    assert_eq!(completions, 0);
    let epoch = repo
        .local_supersession(
            target_actor,
            target.incarnation,
            ferrex_core::api::types::companion::operations::LocalSupersession {
                expected_control_epoch: 0,
                local_sequence: 1,
            },
        )
        .await?;
    assert!(matches!(
        repo.read_connected_state(phone, grant.grant_id).await,
        Err(CompanionError::Conflict("context_changed"))
    ));
    report.fence.control_epoch = epoch as u64;
    report.sequence += 1;
    repo.publish_connected_state(
        target_actor,
        target.incarnation,
        report.clone(),
    )
    .await?;
    assert!(
        repo.read_connected_state(phone, grant.grant_id)
            .await?
            .is_some()
    );
    let mut forged = report;
    forged.sequence += 1;
    if let Some(PlaybackContext::Ordinary { binding }) = &mut forged.context {
        binding.delivery_id = Uuid::new_v4();
    }
    assert!(matches!(
        repo.publish_connected_state(target_actor, target.incarnation, forged)
            .await,
        Err(CompanionError::Conflict("context_changed"))
    ));
    Ok(())
}

// A sequence is deliberately not transactional: it records each actual attempt
// while the AFTER INSERT trigger proves the snapshot write itself rolls back.
async fn snapshot_failure_trigger(
    pool: &PgPool,
    code: &str,
    count: i64,
) -> Result<()> {
    assert!(matches!(code, "40001" | "40P01" | "08006"));
    sqlx::query("CREATE SEQUENCE snapshot_attempts")
        .execute(pool)
        .await?;
    sqlx::query(&format!(r#"
        CREATE FUNCTION fail_snapshot_attempt() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            IF nextval('snapshot_attempts') <= {count} THEN
                RAISE EXCEPTION 'injected snapshot failure' USING ERRCODE = '{code}';
            END IF;
            RETURN NEW;
        END $$
    "#)).execute(pool).await?;
    sqlx::query("CREATE TRIGGER fail_snapshot_attempt AFTER INSERT OR UPDATE ON companion_connected_states FOR EACH ROW EXECUTE FUNCTION fail_snapshot_attempt()")
        .execute(pool).await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn snapshot_retries_aborted_write_with_original_identity(
    pool: PgPool,
) -> Result<()> {
    let account = owner(&pool).await?;
    let actor = actor(&pool, account).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let receiver = receiver(&repo, actor).await?;
    let snapshot = idle(receiver.incarnation);
    snapshot_failure_trigger(&pool, "40001", 1).await?;
    let actual = repo
        .publish_connected_state(actor, receiver.incarnation, snapshot.clone())
        .await?;
    assert_eq!(actual, snapshot);
    let attempts: i64 =
        sqlx::query_scalar("SELECT last_value FROM snapshot_attempts")
            .fetch_one(&pool)
            .await?;
    assert_eq!(attempts, 2);
    let saved: serde_json::Value = sqlx::query_scalar("SELECT snapshot FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2")
        .bind(account).bind(receiver.incarnation).fetch_one(&pool).await?;
    assert_eq!(saved, serde_json::to_value(&snapshot)?);
    // A caller replay stays on the existing sequence; it cannot produce another write.
    assert_eq!(
        repo.publish_connected_state(
            actor,
            receiver.incarnation,
            snapshot.clone()
        )
        .await?,
        snapshot
    );
    let attempts: i64 =
        sqlx::query_scalar("SELECT last_value FROM snapshot_attempts")
            .fetch_one(&pool)
            .await?;
    assert_eq!(attempts, 2);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn snapshot_aborted_retry_budget_is_finite_and_rolls_back(
    pool: PgPool,
) -> Result<()> {
    let account = owner(&pool).await?;
    let actor = actor(&pool, account).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let receiver = receiver(&repo, actor).await?;
    snapshot_failure_trigger(&pool, "40P01", 10).await?;
    let result = repo
        .publish_connected_state(
            actor,
            receiver.incarnation,
            idle(receiver.incarnation),
        )
        .await;
    assert!(
        matches!(result, Err(CompanionError::Storage(sqlx::Error::Database(e))) if e.code().as_deref() == Some("40P01"))
    );
    let attempts: i64 =
        sqlx::query_scalar("SELECT last_value FROM snapshot_attempts")
            .fetch_one(&pool)
            .await?;
    assert_eq!(attempts, 3);
    let saved: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_connected_states WHERE owner_id=$1",
    )
    .bind(account)
    .fetch_one(&pool)
    .await?;
    assert_eq!(saved, 0);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn snapshot_connection_failure_is_never_retried(
    pool: PgPool,
) -> Result<()> {
    let account = owner(&pool).await?;
    let actor = actor(&pool, account).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let receiver = receiver(&repo, actor).await?;
    snapshot_failure_trigger(&pool, "08006", 1).await?;
    let result = repo
        .publish_connected_state(
            actor,
            receiver.incarnation,
            idle(receiver.incarnation),
        )
        .await;
    assert!(
        matches!(result, Err(CompanionError::Storage(sqlx::Error::Database(e))) if e.code().as_deref() == Some("08006"))
    );
    let attempts: i64 =
        sqlx::query_scalar("SELECT last_value FROM snapshot_attempts")
            .fetch_one(&pool)
            .await?;
    assert_eq!(attempts, 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn snapshot_recovers_from_concurrent_account_update(
    pool: PgPool,
) -> Result<()> {
    let account = owner(&pool).await?;
    let actor = actor(&pool, account).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let receiver = receiver(&repo, actor).await?;
    let snapshot = idle(receiver.incarnation);
    let original = snapshot.clone();
    let mut blocker = pool.begin().await?;
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *blocker)
        .await?;
    sqlx::query(
        "UPDATE users SET display_name='Concurrent account update' WHERE id=$1",
    )
    .bind(account)
    .execute(&mut *blocker)
    .await?;
    let publish = tokio::spawn(async move {
        repo.publish_connected_state(actor, receiver.incarnation, snapshot)
            .await
    });
    // Release only after publication acquired its repeatable-read snapshot and
    // is actually waiting on the updated account row. This produces ExecLockRows
    // 40001 at the production begin_on boundary, without timing assumptions.
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let waiting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND $1 = ANY(pg_blocking_pids(pid)))")
                .bind(pid).fetch_one(&pool).await?;
            if waiting { break Ok::<_, sqlx::Error>(()); }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }).await??;
    blocker.commit().await?;
    let actual =
        tokio::time::timeout(std::time::Duration::from_secs(3), publish)
            .await???;
    assert_eq!(actual, original);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn snapshot_retry_rechecks_concurrently_revoked_authority(
    pool: PgPool,
) -> Result<()> {
    let account = owner(&pool).await?;
    let actor = actor(&pool, account).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let receiver = receiver(&repo, actor).await?;
    let mut blocker = pool.begin().await?;
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *blocker)
        .await?;
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE id=$1")
        .bind(actor.auth_session_id)
        .execute(&mut *blocker)
        .await?;
    let publish = tokio::spawn(async move {
        repo.publish_connected_state(
            actor,
            receiver.incarnation,
            idle(receiver.incarnation),
        )
        .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let waiting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND $1 = ANY(pg_blocking_pids(pid)))")
                .bind(pid).fetch_one(&pool).await?;
            if waiting { break Ok::<_, sqlx::Error>(()); }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }).await??;
    blocker.commit().await?;
    let result =
        tokio::time::timeout(std::time::Duration::from_secs(3), publish)
            .await??;
    assert!(matches!(result, Err(CompanionError::Unauthorized)));
    let saved: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_connected_states WHERE owner_id=$1",
    )
    .bind(account)
    .fetch_one(&pool)
    .await?;
    assert_eq!(saved, 0);
    Ok(())
}
