//! Guards refresh-token reuse semantics (family revocation on reuse detection).

use std::sync::Arc;

use anyhow::Result;
use ferrex_core::domain::users::auth::{
    AuthCrypto,
    domain::{
        services::{
            AuthenticationError, AuthenticationService, TokenBundle,
            create_authentication_service,
        },
        value_objects::{DeviceFingerprint, RevocationReason, SessionToken},
    },
};
use sqlx::PgPool;
use uuid::Uuid;

const TEST_USERNAME: &str = "testuser";
const TEST_PASSWORD: &str = "CorrectHorseBattery1!";

fn build_service(
    pool: PgPool,
) -> Result<(AuthenticationService, Arc<AuthCrypto>)> {
    let crypto = Arc::new(AuthCrypto::new("test-pepper", "test-token-key")?);
    let service = create_authentication_service(pool.clone(), crypto.clone())
        .with_event_repository(Arc::new(ferrex_core::domain::users::auth::infrastructure::repositories::PostgresAuthEventRepository::new(pool)));
    Ok((service, crypto))
}

async fn seed_user(pool: &PgPool, crypto: &AuthCrypto) -> Result<Uuid> {
    let user_id = Uuid::new_v4();
    let password_hash = crypto.hash_password(TEST_PASSWORD)?;

    sqlx::query!(
        r#"
        INSERT INTO users (id, username, display_name)
        VALUES ($1, $2, $3)
        "#,
        user_id,
        TEST_USERNAME,
        "Test User"
    )
    .execute(pool)
    .await?;

    sqlx::query!(
        r#"
        INSERT INTO user_credentials (user_id, password_hash)
        VALUES ($1, $2)
        "#,
        user_id,
        password_hash
    )
    .execute(pool)
    .await?;

    Ok(user_id)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn refresh_reuse_revokes_family(pool: PgPool) -> Result<()> {
    let (service, crypto) = build_service(pool.clone())?;
    let user_id = seed_user(&pool, &crypto).await?;

    let initial_bundle = service
        .authenticate_with_password(TEST_USERNAME, TEST_PASSWORD)
        .await?;

    let family_id = initial_bundle.refresh_token.family_id();
    let initial_token = initial_bundle.refresh_token.clone();

    let rotated_bundle =
        service.refresh_session(initial_token.as_str()).await?;
    let elsewhere = service
        .authenticate_with_password(TEST_USERNAME, TEST_PASSWORD)
        .await?;
    let ticket = service
        .issue_playback_session(user_id, None, chrono::Duration::hours(6))
        .await?;
    let is_in = async |token: &SessionToken| {
        service.validate_session_token(token.as_str()).await.is_ok()
    };
    assert!(is_in(&rotated_bundle.session_token).await);
    assert!(is_in(&ticket).await);

    let reused = service.refresh_session(initial_token.as_str()).await;
    assert!(matches!(reused, Err(AuthenticationError::SessionExpired)));
    assert!(
        !is_in(&rotated_bundle.session_token).await,
        "whoever renewed it is out at once"
    );
    assert!(!is_in(&ticket).await, "and streams nothing any more");
    assert!(is_in(&elsewhere.session_token).await);

    let rotated_hash = crypto.hash_token(rotated_bundle.refresh_token.as_str());
    let rotated_record = sqlx::query!(
        r#"
        SELECT revoked, revoked_reason
        FROM auth_refresh_tokens
        WHERE token_hash = $1
        "#,
        rotated_hash
    )
    .fetch_one(&pool)
    .await?;

    assert!(
        rotated_record.revoked,
        "rotated token should be revoked after reuse"
    );
    assert_eq!(
        rotated_record.revoked_reason.as_deref(),
        Some("reuse_detected"),
        "family revocation should annotate reuse"
    );

    let remaining_active: i64 = sqlx::query_scalar!(
        r#"
        SELECT COUNT(*)
        FROM auth_refresh_tokens
        WHERE family_id = $1 AND revoked = FALSE
        "#,
        family_id
    )
    .fetch_one(&pool)
    .await?
    .unwrap_or(0);

    assert_eq!(remaining_active, 0, "reuse should revoke entire family");

    Ok(())
}

/// Separate service instances exercise database serialization, not an in-memory mutex.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn simultaneous_refresh_leaves_one_login(pool: PgPool) -> Result<()> {
    let (service, crypto) = build_service(pool.clone())?;
    seed_user(&pool, &crypto).await?;
    let initial = service
        .authenticate_with_password(TEST_USERNAME, TEST_PASSWORD)
        .await?;
    let token = initial.refresh_token.as_str().to_owned();
    let barrier = Arc::new(tokio::sync::Barrier::new(8));
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let (service, _) = build_service(pool.clone())?;
        let token = token.clone();
        let barrier = barrier.clone();
        tasks.spawn(async move {
            barrier.wait().await;
            service.refresh_session(&token).await
        });
    }
    let mut renewed = Vec::new();
    while let Some(result) = tasks.join_next().await {
        renewed.push(result??.session_token);
    }
    // Nobody had used any of them, so each took the one before for lost.
    let mut works = 0;
    for session in &renewed {
        let session = service.validate_session_token(session.as_str()).await;
        works += usize::from(session.is_ok());
    }
    assert_eq!((renewed.len(), works), (8, 1));
    let live = || {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM auth_refresh_tokens
             WHERE family_id = $1 AND revoked = FALSE",
        )
        .bind(initial.refresh_token.family_id())
        .fetch_one(&pool)
    };
    assert_eq!(live().await?, 1);
    // Now that one is in use, it is a theft.
    assert!(matches!(
        service.refresh_session(&token).await,
        Err(AuthenticationError::SessionExpired)
    ));
    assert_eq!(live().await?, 0);
    Ok(())
}

/// The answer to a renewal can get lost on its way. So the same one works
/// again, until somebody has used what it brought.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_renewal_whose_answer_got_lost_works_again(
    pool: PgPool,
) -> Result<()> {
    let harness = support::auth::TestAuthHarness::new(pool)?;
    let service = harness.auth();
    let user = harness.create_user(TEST_USERNAME, TEST_PASSWORD).await?;
    let screen = DeviceFingerprint::from_hash("e".repeat(64))?;
    let device = harness
        .register_device_with_pin(user, screen.clone(), "fixture", "4821")
        .await?;
    let renew = async |tokens: &TokenBundle| {
        service.refresh_session(tokens.refresh_token.as_str()).await
    };
    let is_in = async |tokens: &TokenBundle| {
        let token = tokens.session_token.as_str();
        service.validate_session_token(token).await.is_ok()
    };
    for login in ["browser", "device", "PIN"] {
        for then in ["used", "renewed", "known", "left"] {
            let first = match login {
                "browser" => {
                    service
                        .authenticate_with_password(
                            TEST_USERNAME,
                            TEST_PASSWORD,
                        )
                        .await?
                }
                "device" => {
                    service.issue_device_password_session(user, device).await?.0
                }
                _ => {
                    service
                        .authenticate_device_with_pin(user, &screen, "4821")
                        .await?
                }
            };
            let lost = renew(&first).await?;
            let again = renew(&first).await?;
            let last = renew(&first).await?;
            for ended in [&first, &lost, &again] {
                assert!(!is_in(ended).await, "{login} {then}");
            }
            let (stolen, last) = match then {
                "used" => {
                    assert!(is_in(&last).await, "{login}");
                    (&first, last)
                }
                "renewed" => (&first, renew(&last).await?),
                "left" => {
                    let left = RevocationReason::UserLogout;
                    service.revoke_all_sessions_for_user(user, left).await?;
                    (&first, last)
                }
                // Somebody has got one of the lost answers after all.
                _ => (&again, last),
            };
            for tokens in [stolen, &last] {
                assert!(
                    matches!(
                        renew(tokens).await,
                        Err(AuthenticationError::SessionExpired)
                    ),
                    "{login} {then}"
                );
            }
            assert!(!is_in(&last).await, "{login} {then}: out at once");
        }
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn failed_rotation_rolls_back_consumption_and_access_replacement(
    pool: PgPool,
) -> Result<()> {
    let (service, crypto) = build_service(pool.clone())?;
    seed_user(&pool, &crypto).await?;
    let initial = service
        .authenticate_with_password(TEST_USERNAME, TEST_PASSWORD)
        .await?;
    // Fail after consuming the old token and inserting the new access session.
    sqlx::raw_sql("CREATE FUNCTION reject_rotation() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN RAISE EXCEPTION 'injected refresh insertion failure'; END $$;
        CREATE TRIGGER reject_rotation BEFORE INSERT ON auth_refresh_tokens
        FOR EACH ROW EXECUTE FUNCTION reject_rotation();")
        .execute(&pool).await?;
    assert!(matches!(
        service
            .refresh_session(initial.refresh_token.as_str())
            .await,
        Err(AuthenticationError::DatabaseError(_))
    ));
    service
        .validate_session_token(initial.session_token.as_str())
        .await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM auth_sessions")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 1, "failed rotation must not leak an access session");
    sqlx::query("DROP TRIGGER reject_rotation ON auth_refresh_tokens")
        .execute(&pool)
        .await?;
    let rotated = service
        .refresh_session(initial.refresh_token.as_str())
        .await?;
    service
        .validate_session_token(rotated.session_token.as_str())
        .await?;
    Ok(())
}

async fn seed_device(
    pool: &PgPool,
    crypto: Arc<AuthCrypto>,
    user_id: Uuid,
) -> Result<Uuid> {
    use ferrex_core::domain::users::auth::{
        domain::{
            aggregates::DeviceSession, repositories::DeviceSessionRepository,
            value_objects::DeviceFingerprint,
        },
        infrastructure::repositories::PostgresDeviceSessionRepository,
    };
    let fingerprint = DeviceFingerprint::from_hash("a".repeat(64))?;
    let device =
        DeviceSession::new(user_id, fingerprint, "isolated fixture".to_owned());
    PostgresDeviceSessionRepository::new(pool.clone(), crypto)
        .insert(&device)
        .await?;
    Ok(device.id())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn full_device_refresh_preserves_ticket_but_logout_revokes_it(
    pool: PgPool,
) -> Result<()> {
    use chrono::Duration;
    use ferrex_core::domain::users::auth::domain::value_objects::RevocationReason;
    let (service, crypto) = build_service(pool.clone())?;
    let user_id = seed_user(&pool, &crypto).await?;
    let device = seed_device(&pool, crypto, user_id).await?;
    let (initial, _) = service
        .issue_device_password_session(user_id, device)
        .await?;
    let ticket = service
        .issue_playback_session(user_id, Some(device), Duration::minutes(5))
        .await?;
    service.validate_session_token(ticket.as_str()).await?;
    let rotated = service
        .refresh_session(initial.refresh_token.as_str())
        .await?;
    service.validate_session_token(ticket.as_str()).await?;
    service
        .validate_session_token(rotated.session_token.as_str())
        .await?;
    assert!(matches!(
        service
            .validate_session_token(initial.session_token.as_str())
            .await,
        Err(AuthenticationError::SessionExpired)
    ));
    service
        .revoke_all_sessions_for_user(user_id, RevocationReason::UserLogout)
        .await?;
    assert!(matches!(
        service.validate_session_token(ticket.as_str()).await,
        Err(AuthenticationError::SessionExpired)
    ));
    assert!(matches!(
        service
            .refresh_session(rotated.refresh_token.as_str())
            .await,
        Err(AuthenticationError::SessionExpired)
    ));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn relogin_retires_previous_device_refresh_family(
    pool: PgPool,
) -> Result<()> {
    let (service, crypto) = build_service(pool.clone())?;
    let user_id = seed_user(&pool, &crypto).await?;
    let device = seed_device(&pool, crypto, user_id).await?;
    let (first, _) = service
        .issue_device_password_session(user_id, device)
        .await?;
    let (second, _) = service
        .issue_device_password_session(user_id, device)
        .await?;
    assert!(matches!(
        service.refresh_session(first.refresh_token.as_str()).await,
        Err(AuthenticationError::SessionExpired)
    ));
    let refreshed = service
        .refresh_session(second.refresh_token.as_str())
        .await?;
    service
        .validate_session_token(refreshed.session_token.as_str())
        .await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn logout_racing_refresh_cannot_leave_a_live_session(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::domain::users::auth::domain::value_objects::RevocationReason;
    let (service, crypto) = build_service(pool.clone())?;
    let user_id = seed_user(&pool, &crypto).await?;
    let initial = service
        .authenticate_with_password(TEST_USERNAME, TEST_PASSWORD)
        .await?;
    let (other_service, _) = build_service(pool.clone())?;
    let barrier = tokio::sync::Barrier::new(2);
    let (refresh, logout) = tokio::join!(
        async {
            barrier.wait().await;
            service
                .refresh_session(initial.refresh_token.as_str())
                .await
        },
        async {
            barrier.wait().await;
            other_service
                .revoke_all_sessions_for_user(
                    user_id,
                    RevocationReason::UserLogout,
                )
                .await
        }
    );
    logout?;
    if let Ok(bundle) = refresh {
        assert!(matches!(
            service
                .validate_session_token(bundle.session_token.as_str())
                .await,
            Err(AuthenticationError::SessionExpired)
        ));
        assert!(matches!(
            service.refresh_session(bundle.refresh_token.as_str()).await,
            Err(AuthenticationError::SessionExpired)
        ));
    } else {
        assert!(matches!(refresh, Err(AuthenticationError::SessionExpired)));
    }
    let live: i64 = sqlx::query_scalar("SELECT count(*) FROM auth_sessions WHERE user_id = $1 AND revoked = FALSE")
        .bind(user_id).fetch_one(&pool).await?;
    assert_eq!(live, 0);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn device_password_login_and_revoke_use_atomic_service_path(
    pool: PgPool,
) -> Result<()> {
    use chrono::Duration;
    use ferrex_core::domain::users::auth::domain::{
        aggregates::DeviceSessionClientMetadata, services::AuthEventContext,
        value_objects::DeviceFingerprint,
    };
    let (service, crypto) = build_service(pool.clone())?;
    let user_id = seed_user(&pool, &crypto).await?;
    let fingerprint = DeviceFingerprint::from_hash("b".repeat(64))?;
    let (first, _) = service
        .device_password_login(
            TEST_USERNAME,
            TEST_PASSWORD,
            fingerprint.clone(),
            "fixture".into(),
            DeviceSessionClientMetadata::default(),
            Duration::days(30),
            AuthEventContext::default(),
        )
        .await?;
    let ticket = service
        .issue_playback_session(
            user_id,
            first.device_session_id,
            Duration::minutes(5),
        )
        .await?;
    let (second, _) = service
        .device_password_login(
            TEST_USERNAME,
            TEST_PASSWORD,
            fingerprint.clone(),
            "fixture".into(),
            DeviceSessionClientMetadata::default(),
            Duration::days(30),
            AuthEventContext::default(),
        )
        .await?;
    assert!(matches!(
        service.refresh_session(first.refresh_token.as_str()).await,
        Err(AuthenticationError::SessionExpired)
    ));
    service.validate_session_token(ticket.as_str()).await?;
    service
        .revoke_device_with_context(
            user_id,
            &fingerprint,
            Some("fixture revoke".into()),
            None,
        )
        .await?;
    assert!(matches!(
        service.refresh_session(second.refresh_token.as_str()).await,
        Err(AuthenticationError::SessionExpired)
    ));
    assert!(matches!(
        service.validate_session_token(ticket.as_str()).await,
        Err(AuthenticationError::SessionExpired)
    ));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn rejected_device_password_attempts_commit_account_lockout(
    pool: PgPool,
) -> Result<()> {
    use chrono::Duration;
    use ferrex_core::domain::users::auth::domain::{
        aggregates::DeviceSessionClientMetadata,
        services::{AuthEventContext, DevicePasswordLoginError},
        value_objects::DeviceFingerprint,
    };
    let (service, crypto) = build_service(pool.clone())?;
    let user_id = seed_user(&pool, &crypto).await?;
    let fingerprint = DeviceFingerprint::from_hash("c".repeat(64))?;
    for _ in 0..5 {
        let result = service
            .device_password_login(
                TEST_USERNAME,
                "wrong fixture password",
                fingerprint.clone(),
                "fixture".into(),
                DeviceSessionClientMetadata::default(),
                Duration::days(30),
                AuthEventContext::default(),
            )
            .await;
        assert!(matches!(
            result,
            Err(DevicePasswordLoginError::Authentication(
                AuthenticationError::InvalidCredentials
            ))
        ));
    }
    let (attempts, locked): (i16, bool) = sqlx::query_as(
        "SELECT failed_login_attempts, is_locked FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(attempts, 5);
    assert!(locked, "credential denials must commit security state");
    let result = service
        .device_password_login(
            TEST_USERNAME,
            TEST_PASSWORD,
            fingerprint,
            "fixture".into(),
            DeviceSessionClientMetadata::default(),
            Duration::days(30),
            AuthEventContext::default(),
        )
        .await;
    assert!(matches!(
        result,
        Err(DevicePasswordLoginError::Authentication(
            AuthenticationError::TooManyFailedAttempts
        ))
    ));
    let audit_count: i64 = sqlx::query_scalar("SELECT count(*) FROM auth_events WHERE user_id = $1 AND success = FALSE")
        .bind(user_id).fetch_one(&pool).await?;
    assert!(
        audit_count >= 5,
        "denied attempts retain their audit events"
    );
    Ok(())
}

#[path = "support/mod.rs"]
mod support;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn rejected_pin_attempts_commit_device_lockout(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::domain::users::auth::domain::value_objects::DeviceFingerprint;
    let harness = support::auth::TestAuthHarness::new(pool.clone())?;
    let user_id = harness.create_user(TEST_USERNAME, TEST_PASSWORD).await?;
    let fingerprint = DeviceFingerprint::from_hash("d".repeat(64))?;
    let device = harness
        .register_device_with_pin(
            user_id,
            fingerprint.clone(),
            "fixture",
            "4821",
        )
        .await?;
    for _ in 0..3 {
        let result = harness
            .auth()
            .authenticate_device_with_pin(
                user_id,
                &fingerprint,
                "incorrect proof",
            )
            .await;
        assert!(matches!(
            result,
            Err(AuthenticationError::InvalidPin
                | AuthenticationError::TooManyFailedAttempts)
        ));
    }
    let (attempts, locked): (i16, bool) = sqlx::query_as(
        "SELECT failed_attempts, locked_until > NOW() FROM auth_device_sessions WHERE id = $1")
        .bind(device).fetch_one(&pool).await?;
    assert_eq!(attempts, 3);
    assert!(locked);
    assert!(matches!(
        harness
            .auth()
            .authenticate_device_with_pin(user_id, &fingerprint, "4821")
            .await,
        Err(AuthenticationError::TooManyFailedAttempts)
    ));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn possession_denial_still_consumes_one_time_challenge(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::domain::users::auth::{
        domain::repositories::DeviceChallengeRepository,
        infrastructure::repositories::PostgresDeviceChallengeRepository,
    };
    let (service, crypto) = build_service(pool.clone())?;
    let user_id = seed_user(&pool, &crypto).await?;
    let device = seed_device(&pool, crypto, user_id).await?;
    let challenges = Arc::new(PostgresDeviceChallengeRepository::new(pool));
    let service = service.with_challenge_repository(challenges.clone());
    let (challenge, _) = service.create_device_challenge(device, 60).await?;
    // The fixture has no possession key, so authentication is denied after
    // consuming the challenge. Retrying that challenge must remain impossible.
    let result = service
        .authenticate_with_pin_session(device, "proof", challenge, &[])
        .await;
    assert!(matches!(result, Err(AuthenticationError::DeviceNotTrusted)));
    assert!(challenges.consume_if_fresh(challenge).await?.is_none());
    Ok(())
}
