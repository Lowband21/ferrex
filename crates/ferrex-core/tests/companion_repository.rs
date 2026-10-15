//! Real PostgreSQL authority, fencing, race and recovery checks for C1.
use anyhow::Result;
use chrono::{Duration, Utc};
use ferrex_core::{
    api::types::companion::*,
    database::repositories::companion::{
        CompanionError, PostgresCompanionRepository,
    },
    domain::companion::CompanionActor,
};
use sqlx::PgPool;
use uuid::Uuid;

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
fn renewal(revision: i64) -> RenewSelection {
    RenewSelection {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now() - Duration::seconds(1),
        expected_revision: revision,
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn isolation_identity_and_endpoint_authority(pool: PgPool) -> Result<()> {
    let own = owner(&pool).await?;
    let foreign = owner(&pool).await?;
    let tv = actor(&pool, own).await?;
    let phone = actor(&pool, own).await?;
    let sibling = actor(&pool, own).await?;
    let other = actor(&pool, foreign).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let target = repo.register(tv, request()).await?;
    assert!(repo.targets(other).await?.is_empty());
    assert!(matches!(
        repo.select(other, selection(&target)).await,
        Err(CompanionError::NotFound)
    ));
    assert!(matches!(
        repo.heartbeat(phone, target.incarnation, 1).await,
        Err(CompanionError::NotFound)
    ));
    let grant = repo.select(phone, selection(&target)).await?;
    assert_eq!(grant.allowed_actions, vec!["read_target"]);
    assert!(matches!(
        repo.read_grant(sibling, grant.grant_id).await,
        Err(CompanionError::NotFound)
    ));
    assert!(matches!(
        repo.revoke(sibling, grant.grant_id).await,
        Err(CompanionError::NotFound)
    ));
    repo.revoke(tv, grant.grant_id).await?;
    repo.revoke(tv, grant.grant_id).await?;
    let revoked = repo.read_grant(phone, grant.grant_id).await?;
    assert_eq!(revoked.state, SelectionState::Revoked);
    assert!(revoked.allowed_actions.is_empty());
    assert_eq!(revoked.revision, 2);
    let forged = CompanionActor {
        owner_id: foreign,
        ..phone
    };
    assert!(repo.targets(forged).await.is_err());
    sqlx::query("UPDATE auth_device_sessions SET metadata='{}' WHERE id=$1")
        .bind(target.device_session_id)
        .execute(&pool)
        .await?;
    assert!(matches!(
        repo.heartbeat(tv, target.incarnation, 2).await,
        Err(CompanionError::Ineligible)
    ));
    assert!(repo.targets(phone).await?.is_empty());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn request_recovery_heartbeat_cas_and_reincarnation(
    pool: PgPool,
) -> Result<()> {
    let own = owner(&pool).await?;
    let tv = actor(&pool, own).await?;
    let phone = actor(&pool, own).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let r = request();
    let (a, b) = tokio::join!(
        repo.register(tv, r.clone()),
        repo.register(tv, r.clone())
    );
    let target = a?;
    assert_eq!(target, b?);
    assert_eq!(repo.registration(tv, r.request_id).await?, target);
    let mut changed = r.clone();
    changed.platform = ReceiverPlatform::Iced;
    assert!(matches!(
        repo.register(tv, changed).await,
        Err(CompanionError::Conflict("request_id_reused"))
    ));
    let heartbeat = repo.heartbeat(tv, target.incarnation, 2).await?;
    assert_eq!(repo.heartbeat(tv, target.incarnation, 2).await?, heartbeat);
    assert!(matches!(
        repo.heartbeat(tv, target.incarnation, 1).await,
        Err(CompanionError::Conflict(_))
    ));
    let grant = repo.select(phone, selection(&target)).await?;
    let mut next = request();
    next.expected_incarnation = Some(target.incarnation);
    let mut competing = next.clone();
    competing.request_id = Uuid::now_v7();
    let (a, b) =
        tokio::join!(repo.register(tv, next), repo.register(tv, competing));
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    assert!(matches!(
        repo.heartbeat(tv, target.incarnation, 3).await,
        Err(CompanionError::Conflict(_))
    ));
    assert_eq!(
        repo.read_grant(phone, grant.grant_id).await?.state,
        SelectionState::TargetUnavailable
    );
    assert!(repo.renew(phone, grant.grant_id, renewal(1)).await.is_err());
    assert_eq!(
        repo.registration(tv, r.request_id).await?.state,
        PresenceState::Withdrawn
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn grants_renew_once_and_expired_identity_cannot_rebind(
    pool: PgPool,
) -> Result<()> {
    let own = owner(&pool).await?;
    let tv = actor(&pool, own).await?;
    let phone = actor(&pool, own).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let target = repo.register(tv, request()).await?;
    let selection = selection(&target);
    let grant = repo.select(phone, selection.clone()).await?;
    assert_eq!(repo.select(phone, selection).await?, grant);
    let r = renewal(1);
    let renewed = repo.renew(phone, grant.grant_id, r.clone()).await?;
    assert_eq!(renewed.revision, 2);
    assert_eq!(repo.renew(phone, grant.grant_id, r).await?, renewed);
    assert!(repo.renew(phone, grant.grant_id, renewal(1)).await.is_err());
    sqlx::query("UPDATE companion_grants SET expires_at=now()-interval '1 second' WHERE id=$1").bind(grant.grant_id).execute(&pool).await?;
    assert_eq!(
        repo.read_grant(phone, grant.grant_id).await?.state,
        SelectionState::Expired
    );
    assert!(repo.renew(phone, grant.grant_id, renewal(2)).await.is_err());
    sqlx::query("UPDATE companion_receivers SET expires_at=now()-interval '1 second' WHERE incarnation=$1").bind(target.incarnation).execute(&pool).await?;
    assert!(repo.targets(phone).await?.is_empty());
    assert!(repo.heartbeat(tv, target.incarnation, 1).await.is_err());
    let mut old = request();
    old.issued_at = Utc::now() - Duration::days(3);
    assert!(matches!(
        repo.register(tv, old).await,
        Err(CompanionError::Invalid(_))
    ));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn live_auth_revocation_and_expiry_fence_both_endpoints(
    pool: PgPool,
) -> Result<()> {
    let own = owner(&pool).await?;
    let tv = actor(&pool, own).await?;
    let phone = actor(&pool, own).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let target = repo.register(tv, request()).await?;
    let grant = repo.select(phone, selection(&target)).await?;
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE id=$1")
        .bind(tv.auth_session_id)
        .execute(&pool)
        .await?;
    assert!(repo.targets(phone).await?.is_empty());
    assert_eq!(
        repo.read_grant(phone, grant.grant_id).await?.state,
        SelectionState::TargetUnavailable
    );
    assert!(repo.register(tv, request()).await.is_err());
    sqlx::query("UPDATE auth_sessions SET scope='playback' WHERE id=$1")
        .bind(phone.auth_session_id)
        .execute(&pool)
        .await?;
    assert!(matches!(
        repo.targets(phone).await,
        Err(CompanionError::Ineligible)
    ));
    let tv2 = actor(&pool, own).await?;
    let target2 = repo.register(tv2, request()).await?;
    sqlx::query("UPDATE auth_device_sessions SET first_authenticated_at=now()-interval '2 days',trusted_until=now()-interval '1 day' WHERE id=$1").bind(target2.device_session_id).execute(&pool).await?;
    assert_eq!(
        repo.targets(tv2).await?.len(),
        1,
        "remembered-login trust does not expire an active full session"
    );
    sqlx::query("UPDATE auth_device_sessions SET status='pending',trusted_until=NULL,metadata=metadata || '{\"remember_device\":false}'::jsonb WHERE id=$1").bind(target2.device_session_id).execute(&pool).await?;
    assert_eq!(
        repo.targets(tv2).await?.len(),
        1,
        "a signed-in device need not be remembered"
    );
    sqlx::query("UPDATE auth_device_sessions SET locked_until=now()+interval '1 hour' WHERE id=$1").bind(target2.device_session_id).execute(&pool).await?;
    assert!(matches!(
        repo.targets(tv2).await,
        Err(CompanionError::Ineligible)
    ));
    sqlx::query("UPDATE auth_device_sessions SET locked_until=NULL,status='revoked' WHERE id=$1").bind(target2.device_session_id).execute(&pool).await?;
    assert!(matches!(
        repo.targets(tv2).await,
        Err(CompanionError::Ineligible)
    ));
    let expired = actor(&pool, own).await?;
    sqlx::query("UPDATE auth_sessions SET created_at=now()-interval '2 days',expires_at=now()-interval '1 day' WHERE id=$1").bind(expired.auth_session_id).execute(&pool).await?;
    assert!(matches!(
        repo.targets(expired).await,
        Err(CompanionError::Unauthorized)
    ));
    let disabled = actor(&pool, own).await?;
    sqlx::query("UPDATE users SET is_active=false WHERE id=$1")
        .bind(own)
        .execute(&pool)
        .await?;
    assert!(matches!(
        repo.targets(disabled).await,
        Err(CompanionError::Unauthorized)
    ));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn revocation_race_rolls_back_grant_and_receipt(
    pool: PgPool,
) -> Result<()> {
    let own = owner(&pool).await?;
    let tv = actor(&pool, own).await?;
    let phone = actor(&pool, own).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let target = repo.register(tv, request()).await?;
    let mut revoke = pool.begin().await?;
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE id=$1")
        .bind(tv.auth_session_id)
        .execute(&mut *revoke)
        .await?;
    let r = selection(&target);
    let id = r.request_id;
    let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *revoke)
        .await?;
    let pending = tokio::spawn(async move { repo.select(phone, r).await });
    // Hold the uncommitted authority change while the contender reaches its
    // share lock. Commit establishes revocation before grant linearization.
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let blocked: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND $1=ANY(pg_blocking_pids(pid)))")
                .bind(blocker).fetch_one(&pool).await.unwrap();
            if blocked { break; }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }).await?;
    revoke.commit().await?;
    assert!(pending.await?.is_err());
    let grants: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_grants WHERE owner_id=$1",
    )
    .bind(own)
    .fetch_one(&pool)
    .await?;
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_receipts WHERE request_id=$1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await?;
    assert_eq!((grants, receipts), (0, 0));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn caps_serialize_competing_controllers_and_receipt_cleanup_fences_old_requests(
    pool: PgPool,
) -> Result<()> {
    let own = owner(&pool).await?;
    let tv = actor(&pool, own).await?;
    let phone = actor(&pool, own).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let target = repo.register(tv, request()).await?;
    sqlx::query("INSERT INTO companion_grants(id,owner_id,controller_session_id,controller_device_session_id,controller_client_device_id,target_incarnation,expires_at) SELECT uuidv7(),$1,$2,s.device_session_id,(d.metadata->>'device_id')::uuid,$3,now()+interval '5 minutes' FROM auth_sessions s JOIN auth_device_sessions d ON d.id=s.device_session_id CROSS JOIN generate_series(1,63) WHERE s.id=$2").bind(own).bind(phone.auth_session_id).bind(target.incarnation).execute(&pool).await?;
    let (a, b) = tokio::join!(
        repo.select(phone, selection(&target)),
        repo.select(phone, selection(&target))
    );
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    assert!(matches!(
        if a.is_err() { a } else { b },
        Err(CompanionError::Capacity)
    ));
    let mut old_bytes = *Uuid::now_v7().as_bytes();
    let old_millis = (Utc::now() - Duration::days(3)).timestamp_millis() as u64;
    old_bytes[..6].copy_from_slice(&old_millis.to_be_bytes()[2..]);
    let old_id = Uuid::from_bytes(old_bytes);
    sqlx::query("INSERT INTO companion_receipts(owner_id,auth_session_id,request_id,kind,payload,response,retained_until) VALUES($1,$2,$3,'register','{}','{}',now()-interval '1 day')").bind(own).bind(tv.auth_session_id).bind(old_id).execute(&pool).await?;
    let mut next = request();
    next.expected_incarnation = Some(target.incarnation);
    repo.register(tv, next).await?;
    let mut old = request();
    old.request_id = old_id;
    old.issued_at = Utc::now() - Duration::days(3);
    assert!(matches!(
        repo.register(tv, old.clone()).await,
        Err(CompanionError::Invalid(_))
    ));
    // Even after receipt pruning, changing issued_at cannot reuse an old UUID.
    old.issued_at = Utc::now() - Duration::seconds(1);
    assert!(matches!(
        repo.register(tv, old).await,
        Err(CompanionError::Invalid(_))
    ));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn fresh_pool_recovers_durable_receipts_without_renewing_ttl(
    pool: PgPool,
) -> Result<()> {
    let own = owner(&pool).await?;
    let tv = actor(&pool, own).await?;
    let phone = actor(&pool, own).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let r = request();
    let target = repo.register(tv, r.clone()).await?;
    let grant = repo.select(phone, selection(&target)).await?;
    let options = pool.connect_options();
    drop(repo);
    let reconnected = PgPool::connect_with((*options).clone()).await?;
    let recovered = PostgresCompanionRepository::new(reconnected.clone());
    assert_eq!(recovered.registration(tv, r.request_id).await?, target);
    assert_eq!(recovered.read_grant(phone, grant.grant_id).await?, grant);
    assert_eq!(recovered.register(tv, r).await?, target);
    reconnected.close().await;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn receiver_cap_and_controller_mapping_fences(
    pool: PgPool,
) -> Result<()> {
    let own = owner(&pool).await?;
    let phone = actor(&pool, own).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let tv = actor(&pool, own).await?;
    let target = repo.register(tv, request()).await?;
    let grant = repo.select(phone, selection(&target)).await?;
    sqlx::query("UPDATE auth_device_sessions SET metadata=jsonb_build_object('device_id',$2::text) WHERE id=(SELECT device_session_id FROM auth_sessions WHERE id=$1)")
        .bind(phone.auth_session_id).bind(Uuid::now_v7().to_string()).execute(&pool).await?;
    assert!(matches!(
        repo.read_grant(phone, grant.grant_id).await,
        Err(CompanionError::Ineligible)
    ));
    for _ in 0..15 {
        let a = actor(&pool, own).await?;
        repo.register(a, request()).await?;
    }
    let extra = actor(&pool, own).await?;
    assert!(matches!(
        repo.register(extra, request()).await,
        Err(CompanionError::Capacity)
    ));
    repo.withdraw(tv, target.incarnation).await?;
    assert!(repo.register(extra, request()).await.is_ok());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn presence_and_grants_never_outlive_authentication(
    pool: PgPool,
) -> Result<()> {
    let own = owner(&pool).await?;
    let tv = actor(&pool, own).await?;
    let phone = actor(&pool, own).await?;
    let expiry = Utc::now() + Duration::seconds(10);
    sqlx::query("UPDATE auth_sessions SET expires_at=$2 WHERE id=$1")
        .bind(tv.auth_session_id)
        .bind(expiry)
        .execute(&pool)
        .await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let target = repo.register(tv, request()).await?;
    assert!(target.expires_at <= expiry);
    let heartbeat = repo.heartbeat(tv, target.incarnation, 1).await?;
    assert!(heartbeat.expires_at <= expiry);
    let grant = repo.select(phone, selection(&target)).await?;
    assert!(grant.expires_at <= expiry);
    let renew = repo.renew(phone, grant.grant_id, renewal(1)).await?;
    assert!(renew.expires_at <= expiry);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn refreshed_login_requires_new_incarnation_and_selection(
    pool: PgPool,
) -> Result<()> {
    let own = owner(&pool).await?;
    let tv = actor(&pool, own).await?;
    let phone = actor(&pool, own).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    let target = repo.register(tv, request()).await?;
    let grant = repo.select(phone, selection(&target)).await?;
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE id=$1")
        .bind(tv.auth_session_id)
        .execute(&pool)
        .await?;
    let refreshed = CompanionActor {
        owner_id: own,
        auth_session_id: Uuid::now_v7(),
    };
    sqlx::query("INSERT INTO auth_sessions(id,user_id,device_session_id,session_token_hash,expires_at) VALUES($1,$2,$3,$4,now()+interval '1 hour')")
        .bind(refreshed.auth_session_id).bind(own).bind(target.device_session_id).bind(refreshed.auth_session_id.simple().to_string().repeat(2)).execute(&pool).await?;
    assert!(matches!(
        repo.heartbeat(refreshed, target.incarnation, 1).await,
        Err(CompanionError::NotFound)
    ));
    // Start recovery with only the new authenticated actor; do not use the
    // old login's request ID or a remembered incarnation as the CAS input.
    let discovered = repo
        .current_receiver(refreshed)
        .await?
        .expect("own prior receiver");
    assert_eq!(discovered.state, PresenceState::Revoked);
    let mut registration = request();
    registration.expected_incarnation = Some(discovered.incarnation);
    let replacement = repo.register(refreshed, registration).await?;
    assert_ne!(replacement.incarnation, target.incarnation);
    assert_eq!(
        repo.read_grant(phone, grant.grant_id).await?.state,
        SelectionState::TargetUnavailable
    );
    assert!(repo.renew(phone, grant.grant_id, renewal(1)).await.is_err());
    let newly_selected = repo.select(phone, selection(&replacement)).await?;
    assert_eq!(newly_selected.state, SelectionState::Active);
    assert_ne!(newly_selected.grant_id, grant.grant_id);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn own_receiver_read_recovers_stale_and_withdrawn_without_renewal(
    pool: PgPool,
) -> Result<()> {
    let own = owner(&pool).await?;
    let tv = actor(&pool, own).await?;
    let phone = actor(&pool, own).await?;
    let foreign_owner = owner(&pool).await?;
    let foreign = actor(&pool, foreign_owner).await?;
    let repo = PostgresCompanionRepository::new(pool.clone());
    assert!(repo.current_receiver(tv).await?.is_none());
    let target = repo.register(tv, request()).await?;
    sqlx::query("UPDATE companion_receivers SET expires_at=now()-interval '1 second' WHERE incarnation=$1").bind(target.incarnation).execute(&pool).await?;
    let stale = repo.current_receiver(tv).await?.unwrap();
    assert_eq!(stale.state, PresenceState::Stale);
    assert_eq!(repo.current_receiver(tv).await?, Some(stale.clone()));
    assert!(repo.current_receiver(phone).await?.is_none());
    assert!(repo.current_receiver(foreign).await?.is_none());
    assert!(repo.targets(phone).await?.is_empty());
    repo.withdraw(tv, target.incarnation).await?;
    assert_eq!(
        repo.current_receiver(tv).await?.unwrap().state,
        PresenceState::Withdrawn
    );
    assert!(repo.heartbeat(tv, target.incarnation, 1).await.is_err());
    Ok(())
}
