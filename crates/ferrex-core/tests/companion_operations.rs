//! C2a persistence, concurrency and rollback with generated media and identities.
use anyhow::Result;
use chrono::{Duration, Utc};
use ferrex_core::{
    api::types::{
        channels::*,
        companion::{operations::*, *},
    },
    database::repositories::{
        channels::PostgresChannelRepository,
        companion::{CompanionError, PostgresCompanionRepository},
    },
    domain::companion::CompanionActor,
};
use ferrex_model::{EpisodeID, LibraryId, MediaID, MovieID};
use sqlx::PgPool;
use uuid::Uuid;
fn library() -> LibraryId {
    LibraryId(Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa").unwrap())
}
async fn media(pool: &PgPool, episode: bool) -> Result<MediaID> {
    let id = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,$4::media_type,$5,'fixture.mkv',100)")
        .bind(file).bind(library().to_uuid()).bind(id).bind(if episode {"episode"}else{"movie"}).bind(format!("/fixture/channels/{id}.mkv")).execute(pool).await?;
    if episode {
        let series = Uuid::now_v7();
        let season = Uuid::now_v7();
        sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,999,'Fixture series')").bind(series).bind(library().to_uuid()).execute(pool).await?;
        sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,999,$3)").bind(season).bind(series).bind(library().to_uuid()).execute(pool).await?;
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,1,999)").bind(id).bind(series).bind(season).bind(file).execute(pool).await?;
        Ok(MediaID::Episode(EpisodeID(id)))
    } else {
        sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,$4,'Fixture movie',1)").bind(id).bind(library().to_uuid()).bind(file).bind((id.as_u128()%100000000) as i64).execute(pool).await?;
        Ok(MediaID::Movie(MovieID(id)))
    }
}
async fn create(
    repo: &PostgresChannelRepository,
    user: Uuid,
    ids: Vec<MediaID>,
) -> Result<ChannelDefinition> {
    let preview = repo
        .preview(
            user,
            ChannelPreviewRequest {
                title: "Fixture channel".into(),
                library_id: library(),
                additional_library_ids: Vec::new(),
                source: ChannelSource::Manual { media_ids: ids },
                policy: Default::default(),
            },
        )
        .await?;
    Ok(repo
        .save(
            user,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
        )
        .await?)
}
fn command(
    mode: &ChannelMode,
    session: &ChannelSession,
    device: Uuid,
    command: ChannelCommand,
) -> ChannelCommandRequest {
    ChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: mode.revision,
        expected_definition_revision: None,
        expected_session_revision: Some(session.revision),
        device_id: device,
        command,
    }
}
fn observed(
    ticket: ChannelPlaybackTicket,
    position: u64,
    sequence: u64,
) -> ChannelPlaybackObservation {
    ChannelPlaybackObservation {
        ticket,
        local_engine_generation: 1,
        event_sequence: sequence,
        position_ms: position,
        duration_ms: Some(600_000),
    }
}

async fn owner(pool: &PgPool) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'C1 fixture')").bind(id).bind(format!("c1-{id}")).execute(pool).await?;
    Ok(id)
}
async fn actor(pool: &PgPool, owner_id: Uuid) -> Result<CompanionActor> {
    let device = Uuid::now_v7();
    let session = Uuid::now_v7();
    sqlx::query("INSERT INTO auth_device_sessions(id,user_id,device_fingerprint,device_name,status,first_authenticated_by,trusted_until,metadata) VALUES($1,$2,$3,'Fixture TV','trusted',$2,now()+interval '1 day',$4)")
        .bind(device).bind(owner_id).bind(device.simple().to_string().repeat(2)).bind(serde_json::json!({"device_id":Uuid::now_v7()})).execute(pool).await?;
    sqlx::query("INSERT INTO auth_sessions(id,user_id,device_session_id,session_token_hash,expires_at) VALUES($1,$2,$3,$4,now()+interval '1 hour')")
        .bind(session).bind(owner_id).bind(device).bind(session.simple().to_string().repeat(2)).execute(pool).await?;
    Ok(CompanionActor {
        owner_id,
        auth_session_id: session,
    })
}
fn request() -> RegisterReceiver {
    RegisterReceiver {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now() - Duration::seconds(1),
        expected_incarnation: None,
        platform: ReceiverPlatform::AndroidTv,
        protocol_version: 1,
        supported_actions: vec![],
    }
}
fn selection(target: &ReceiverPresence) -> SelectTarget {
    SelectTarget {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now() - Duration::seconds(1),
        target_device_session_id: target.device_session_id,
        expected_incarnation: target.incarnation,
    }
}

struct Fixture {
    repo: PostgresCompanionRepository,
    channels: PostgresChannelRepository,
    tv: CompanionActor,
    phone: CompanionActor,
    target: ReceiverPresence,
    grant: SelectionGrant,
    read_grant: SelectionGrant,
    context: PauseContext,
    device: Uuid,
}
impl Fixture {
    async fn new(pool: &PgPool) -> Result<Self> {
        let user = owner(pool).await?;
        let tv = actor(pool, user).await?;
        let phone = actor(pool, user).await?;
        let device: Uuid = sqlx::query_scalar("SELECT (d.metadata->>'device_id')::uuid FROM auth_sessions s JOIN auth_device_sessions d ON d.id=s.device_session_id WHERE s.id=$1").bind(tv.auth_session_id).fetch_one(pool).await?;
        let repo = PostgresCompanionRepository::new(pool.clone());
        let channels = PostgresChannelRepository::new(pool.clone());
        let target = repo.register(tv, request()).await?;
        let read_grant = repo.select(phone, selection(&target)).await?;
        repo.negotiate_pause(
            tv,
            target.incarnation,
            ReceiverProtocol {
                version: 2,
                actions: vec![PauseIntent::Pause],
            },
        )
        .await?;
        let grant = repo
            .pause_grant(
                phone,
                PauseGrantRequest {
                    request_id: Uuid::now_v7(),
                    issued_at: Utc::now() - Duration::seconds(1),
                    selection_grant_id: read_grant.grant_id,
                    expected_revision: read_grant.revision,
                },
            )
            .await?;
        let media = media(pool, false).await?;
        let definition = create(&channels, user, vec![media]).await?;
        let mode = channels.mode(user).await?.mode;
        let session = channels.session(user, definition.id).await?;
        channels
            .command(
                user,
                command(
                    &mode,
                    &session,
                    device,
                    ChannelCommand::Start {
                        channel_id: definition.id,
                    },
                ),
            )
            .await?;
        let context =
            repo.selected_channel_context(phone, grant.grant_id).await?;
        Ok(Self {
            repo,
            channels,
            tv,
            phone,
            target,
            grant,
            read_grant,
            context,
            device,
        })
    }
    fn intent(&self) -> SubmitPause {
        let issued_at = Utc::now() - Duration::milliseconds(10);
        SubmitPause {
            operation_id: Uuid::now_v7(),
            issued_at,
            expires_at: issued_at + Duration::seconds(15),
            grant_id: self.grant.grant_id,
            grant_revision: self.grant.revision,
            incarnation: self.target.incarnation,
            context: self.context.clone(),
            intent: PauseIntent::Pause,
        }
    }
    async fn delivered(&self, r: SubmitPause) -> Result<Uuid> {
        let id = r.operation_id;
        self.repo.submit_pause(self.phone, r).await?;
        let page = self
            .repo
            .pause_events(self.tv, self.target.incarnation, 0)
            .await?;
        let event = page
            .events
            .into_iter()
            .find(|e| e.receipt.operation_id == id)
            .unwrap();
        self.repo
            .pause_delivered(
                self.tv,
                id,
                DeliveryAck {
                    payload_digest: event.payload_digest,
                },
            )
            .await?;
        Ok(id)
    }
    fn authorization(&self) -> AuthorizePause {
        AuthorizePause {
            observation: observed(self.context.ticket.clone(), 1000, 1),
        }
    }
    fn report(&self, auth: &PauseAuthorization) -> ObservedPause {
        ObservedPause {
            execution_id: auth.execution_id,
            observed_at: Utc::now(),
            observation: observed(self.context.ticket.clone(), 1200, 2),
        }
    }
    async fn watch_count(&self, pool: &PgPool) -> Result<i64> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM user_watch_progress WHERE user_id=$1",
        )
        .bind(self.tv.owner_id)
        .fetch_one(pool)
        .await?)
    }
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn observed_effect_only_atomic_and_immutable_scope(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool).await?;
    assert_eq!(
        f.repo
            .read_grant(f.phone, f.read_grant.grant_id)
            .await?
            .allowed_actions,
        vec!["read_target"]
    );
    let mut r = f.intent();
    r.grant_id = f.read_grant.grant_id;
    assert!(f.repo.submit_pause(f.phone, r).await.is_err());
    let r = f.intent();
    let id = f.delivered(r.clone()).await?;
    assert_eq!(f.watch_count(&pool).await?, 0);
    let auth = f.repo.authorize_pause(f.tv, id, f.authorization()).await?;
    assert_eq!(f.watch_count(&pool).await?, 0);
    assert_eq!(
        f.repo
            .selected_channel_context(f.phone, f.grant.grant_id)
            .await?,
        f.context
    );
    assert!(
        f.repo
            .authorize_pause(f.tv, id, f.authorization())
            .await
            .is_err()
    );
    assert_eq!(
        f.repo.cancel_pause(f.phone, id).await?.execution,
        Execution::Authorized
    );
    // Revoking controller authority after authorization cannot erase an observed effect.
    f.repo.revoke(f.phone, f.grant.grant_id).await?;
    let report = f.report(&auth);
    let receipt = f.repo.observed_pause(f.tv, id, report.clone()).await?;
    assert_eq!(receipt.execution, Execution::Observed);
    assert_eq!(f.watch_count(&pool).await?, 1);
    assert_eq!(
        f.channels
            .session(f.tv.owner_id, f.context.ticket.channel_id)
            .await?
            .status,
        ChannelSessionStatus::Paused
    );
    assert_eq!(f.repo.observed_pause(f.tv, id, report).await?, receipt);
    assert_eq!(
        f.repo.submit_pause(f.phone, r.clone()).await?.execution,
        Execution::Observed
    );
    let mut changed = r;
    changed.expires_at -= Duration::milliseconds(1);
    assert!(matches!(
        f.repo.submit_pause(f.phone, changed).await,
        Err(CompanionError::Conflict("operation_id_reused"))
    ));
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn competing_authorizations_and_cancel_race(pool: PgPool) -> Result<()> {
    let f = Fixture::new(&pool).await?;
    let a = f.delivered(f.intent()).await?;
    let second_phone = actor(&pool, f.tv.owner_id).await?;
    let selected = f.repo.select(second_phone, selection(&f.target)).await?;
    let grant = f
        .repo
        .pause_grant(
            second_phone,
            PauseGrantRequest {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now() - Duration::seconds(1),
                selection_grant_id: selected.grant_id,
                expected_revision: selected.revision,
            },
        )
        .await?;
    let mut second = f.intent();
    second.grant_id = grant.grant_id;
    second.grant_revision = grant.revision;
    let b = second.operation_id;
    f.repo.submit_pause(second_phone, second).await?;
    let event = f
        .repo
        .pause_events(f.tv, f.target.incarnation, 0)
        .await?
        .events
        .into_iter()
        .find(|event| event.receipt.operation_id == b)
        .unwrap();
    f.repo
        .pause_delivered(
            f.tv,
            b,
            DeliveryAck {
                payload_digest: event.payload_digest,
            },
        )
        .await?;
    let (ar, br) = tokio::join!(
        f.repo.authorize_pause(f.tv, a, f.authorization()),
        f.repo.authorize_pause(f.tv, b, f.authorization())
    );
    assert_eq!(usize::from(ar.is_ok()) + usize::from(br.is_ok()), 1);
    let auth = ar.or(br)?;
    f.repo
        .pause_failed_before_effect(
            f.tv,
            auth.operation_id,
            PauseFailure {
                execution_id: auth.execution_id,
            },
        )
        .await?;
    let c = f.delivered(f.intent()).await?;
    let (cancel, auth) = tokio::join!(
        f.repo.cancel_pause(f.phone, c),
        f.repo.authorize_pause(f.tv, c, f.authorization())
    );
    let cancel = cancel?;
    if auth.is_ok() {
        assert_eq!(cancel.execution, Execution::Authorized);
    } else {
        assert_eq!(cancel.execution, Execution::CancelledBeforeAuthorization);
    }
    assert_eq!(f.watch_count(&pool).await?, 0);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn stale_checkpoint_and_local_supersession_fence_reports(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool).await?;
    let id = f.delivered(f.intent()).await?;
    let auth = f.repo.authorize_pause(f.tv, id, f.authorization()).await?;
    let session = f
        .channels
        .session(f.tv.owner_id, f.context.ticket.channel_id)
        .await?;
    let mode = f.channels.mode(f.tv.owner_id).await?.mode;
    f.channels
        .command(
            f.tv.owner_id,
            command(
                &mode,
                &session,
                f.device,
                ChannelCommand::Checkpoint {
                    observation: observed(f.context.ticket.clone(), 1100, 2),
                },
            ),
        )
        .await?;
    assert_eq!(
        f.repo.pause_receipt(f.phone, id).await?.execution,
        Execution::Unknown
    );
    assert!(
        f.repo
            .observed_pause(f.tv, id, f.report(&auth))
            .await
            .is_err()
    );
    assert_eq!(
        f.channels
            .session(f.tv.owner_id, f.context.ticket.channel_id)
            .await?
            .status,
        ChannelSessionStatus::Playing
    );
    let event = LocalSupersession {
        expected_control_epoch: 0,
        local_sequence: 1,
    };
    assert_eq!(
        f.repo
            .local_supersession(f.tv, f.target.incarnation, event.clone())
            .await?,
        1
    );
    assert_eq!(
        f.repo
            .local_supersession(f.tv, f.target.incarnation, event)
            .await?,
        1
    );
    assert_eq!(
        f.repo.pause_receipt(f.phone, id).await?.execution,
        Execution::Superseded
    );
    assert!(
        f.repo
            .observed_pause(f.tv, id, f.report(&auth))
            .await
            .is_err()
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn observation_storage_failure_rolls_back_channel_and_watch(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool).await?;
    let id = f.delivered(f.intent()).await?;
    let auth = f.repo.authorize_pause(f.tv, id, f.authorization()).await?;
    let report = f.report(&auth);
    sqlx::raw_sql("CREATE FUNCTION fail_companion_observed() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.receipt->>'execution'='observed' THEN RAISE EXCEPTION 'fixture fault after channel/watch writes'; END IF; RETURN NEW; END $$; CREATE TRIGGER companion_observation_fault BEFORE UPDATE ON companion_operations FOR EACH ROW EXECUTE FUNCTION fail_companion_observed();").execute(&pool).await?;
    assert!(
        f.repo
            .observed_pause(f.tv, id, report.clone())
            .await
            .is_err()
    );
    assert_eq!(f.watch_count(&pool).await?, 0);
    assert_eq!(
        f.repo
            .selected_channel_context(f.phone, f.grant.grant_id)
            .await?,
        f.context
    );
    assert_eq!(
        f.repo.pause_receipt(f.phone, id).await?.execution,
        Execution::Authorized
    );
    sqlx::query(
        "DROP TRIGGER companion_observation_fault ON companion_operations",
    )
    .execute(&pool)
    .await?;
    assert_eq!(
        f.repo.observed_pause(f.tv, id, report).await?.execution,
        Execution::Observed
    );
    assert_eq!(f.watch_count(&pool).await?, 1);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn identities_revocation_and_release_fence_authority(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool).await?;
    let id = f.delivered(f.intent()).await?;
    let sibling = actor(&pool, f.tv.owner_id).await?;
    assert!(matches!(
        f.repo.pause_receipt(sibling, id).await,
        Err(CompanionError::NotFound)
    ));
    assert!(
        f.repo
            .authorize_pause(f.phone, id, f.authorization())
            .await
            .is_err()
    );
    let foreign = actor(&pool, owner(&pool).await?).await?;
    assert!(matches!(
        f.repo.pause_receipt(foreign, id).await,
        Err(CompanionError::NotFound)
    ));
    f.repo.revoke(f.phone, f.grant.grant_id).await?;
    assert!(
        f.repo
            .authorize_pause(f.tv, id, f.authorization())
            .await
            .is_err()
    );
    // Same owner-first transaction boundary used by device revocation/channel release.
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE")
        .bind(f.tv.owner_id)
        .fetch_one(&mut *tx)
        .await?;
    f.channels
        .release_device_in_transaction(&mut tx, f.tv.owner_id, f.device)
        .await?;
    tx.commit().await?;
    assert_eq!(
        f.repo.pause_receipt(f.phone, id).await?.execution,
        Execution::Superseded
    );
    assert_eq!(f.watch_count(&pool).await?, 0);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn expiry_unknown_and_authorization_recovery_never_reissue(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool).await?;
    let mut r = f.intent();
    r.expires_at = Utc::now() + Duration::milliseconds(600);
    let id = f.delivered(r).await?;
    let auth = f.repo.authorize_pause(f.tv, id, f.authorization()).await?;
    let report = f.report(&auth);
    tokio::time::sleep(std::time::Duration::from_millis(650)).await;
    assert_eq!(
        f.repo.pause_receipt(f.phone, id).await?.execution,
        Execution::Unknown
    );
    assert!(
        f.repo
            .authorize_pause(f.tv, id, f.authorization())
            .await
            .is_err()
    );
    let next = f.delivered(f.intent()).await?;
    assert!(matches!(
        f.repo.authorize_pause(f.tv, next, f.authorization()).await,
        Err(CompanionError::Conflict("unresolved_receiver_effect"))
    ));
    // A retained factual observation from before the deadline may reconcile afterward.
    assert_eq!(
        f.repo.observed_pause(f.tv, id, report).await?.execution,
        Execution::Observed
    );
    assert_eq!(f.watch_count(&pool).await?, 1);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn inaccessible_media_hidden_but_local_fence_still_commits(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool).await?;
    let id = f.delivered(f.intent()).await?;
    f.repo.authorize_pause(f.tv, id, f.authorization()).await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(f.tv.owner_id).execute(&pool).await?;
    assert!(matches!(
        f.repo.pause_receipt(f.phone, id).await,
        Err(CompanionError::NotFound)
    ));
    let page = f.repo.pause_events(f.tv, f.target.incarnation, 0).await?;
    assert!(page.events.is_empty());
    assert!(page.next_sequence > 0);
    assert_eq!(
        f.repo
            .local_supersession(
                f.tv,
                f.target.incarnation,
                LocalSupersession {
                    expected_control_epoch: 0,
                    local_sequence: 1
                }
            )
            .await?,
        1
    );
    let state:String=sqlx::query_scalar("SELECT receipt->>'execution' FROM companion_operations WHERE owner_id=$1 AND id=$2").bind(f.tv.owner_id).bind(id).fetch_one(&pool).await?;
    assert_eq!(state, "superseded");
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn receiver_revocation_races_authorization_on_owner_lock(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool).await?;
    let id = f.delivered(f.intent()).await?;
    let mut revoke = pool.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE")
        .bind(f.tv.owner_id)
        .fetch_one(&mut *revoke)
        .await?;
    let repo = f.repo.clone();
    let actor = f.tv;
    let request = f.authorization();
    let authorize =
        tokio::spawn(
            async move { repo.authorize_pause(actor, id, request).await },
        );
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE id=$1")
        .bind(f.tv.auth_session_id)
        .execute(&mut *revoke)
        .await?;
    f.channels
        .release_device_in_transaction(&mut revoke, f.tv.owner_id, f.device)
        .await?;
    revoke.commit().await?;
    assert!(matches!(
        authorize.await?,
        Err(CompanionError::Unauthorized)
    ));
    assert_eq!(
        f.repo.pause_receipt(f.phone, id).await?.execution,
        Execution::Superseded
    );
    assert_eq!(f.watch_count(&pool).await?, 0);
    Ok(())
}
