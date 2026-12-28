//! Account-scoped device lifecycle through the real auth routes.
use super::*;
use ferrex_core::domain::users::auth::{
    domain::repositories::DeviceSessionRepository,
    infrastructure::repositories::PostgresDeviceSessionRepository,
};

const OWNER: &str = "device_owner";
const PASSWORD: &str = "AccountSecret#123";

async fn list(server: &TestServer, login: &Value) -> Vec<Value> {
    let response = server
        .get(v1::auth::device::LIST)
        .add_header(
            "Authorization",
            bearer(login["access_token"].as_str().unwrap()),
        )
        .await;
    response.assert_status_ok();
    response.json::<Value>()["data"].as_array().unwrap().clone()
}

async fn change(
    server: &TestServer,
    login: &Value,
    route: &str,
    target: &Value,
    expected: StatusCode,
) {
    server
        .post(route)
        .add_header(
            "Authorization",
            bearer(login["access_token"].as_str().unwrap()),
        )
        .json(&json!({"device_id":target["device_session_id"]}))
        .await
        .assert_status(expected);
}

pub(super) async fn signed_out(server: &TestServer, login: &Value) {
    server
        .get(v1::users::CURRENT)
        .add_header(
            "Authorization",
            bearer(login["access_token"].as_str().unwrap()),
        )
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .post(v1::auth::REFRESH)
        .json(&json!({"refresh_token":login["refresh_token"]}))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn removal_is_account_scoped_retires_credentials_and_releases_the_name(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _temp) = spawn(pool.clone()).await?;
    let user = create_user(&state, OWNER, PASSWORD).await?;
    create_user(&state, "another_account", PASSWORD).await?;
    let info = test_device_info(Uuid::new_v4(), "screen");
    let key = signing_key();
    let target = device_login(
        &server,
        OWNER,
        PASSWORD,
        info.clone(),
        Some(&public_key_b64(&key)),
        true,
    )
    .await;
    let registration =
        serde_json::from_value(target["device_session_id"].clone())?;
    set_pin(
        &server,
        target["access_token"].as_str().unwrap(),
        &key,
        user,
        registration,
    )
    .await?;
    let challenge = issue_challenge(&server, registration).await?;
    let repo =
        PostgresDeviceSessionRepository::new(pool.clone(), state.auth_crypto());
    let stale = repo.find_by_id(registration).await?.unwrap();
    let foreign =
        device_login(&server, "another_account", PASSWORD, info, None, false)
            .await;
    change(
        &server,
        &foreign,
        v1::auth::device::REMOVE,
        &target,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(list(&server, &target).await.len(), 1);

    let controller = device_login(
        &server,
        OWNER,
        PASSWORD,
        test_device_info(Uuid::new_v4(), "phone"),
        None,
        false,
    )
    .await;
    assert_eq!(
        controller["device_registration"]["device_name"],
        "Living Room TV (2)"
    );
    change(
        &server,
        &controller,
        v1::auth::device::REMOVE,
        &target,
        StatusCode::OK,
    )
    .await;
    signed_out(&server, &target).await;
    assert!(
        repo.save(&stale).await.is_err(),
        "a late trust update cannot restore the device"
    );
    assert!(repo.find_by_id(registration).await?.is_none());
    let challenge_id: Uuid =
        serde_json::from_value(challenge["challenge_id"].clone())?;
    let pending: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM auth_device_challenges WHERE id=$1)",
    )
    .bind(challenge_id)
    .fetch_one(&pool)
    .await?;
    assert!(!pending);
    let retained: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM auth_events WHERE user_id=$1 AND device_session_id IS NULL AND metadata->>'reason'='device_removed' AND metadata->>'registration_id'=$2)")
        .bind(user).bind(registration.to_string()).fetch_one(&pool).await?;
    assert!(retained);
    assert_eq!(list(&server, &controller).await.len(), 1);
    assert_eq!(list(&server, &foreign).await.len(), 1);

    let next = device_login(
        &server,
        OWNER,
        PASSWORD,
        test_device_info(Uuid::new_v4(), "another screen"),
        None,
        false,
    )
    .await;
    assert_eq!(next["device_registration"]["device_name"], "Living Room TV");
    assert_ne!(target["device_session_id"], next["device_session_id"]);
    change(
        &server,
        &controller,
        v1::auth::device::REMOVE,
        &target,
        StatusCode::NOT_FOUND,
    )
    .await;
    change(
        &server,
        &next,
        v1::auth::device::REMOVE,
        &next,
        StatusCode::OK,
    )
    .await;
    signed_out(&server, &next).await;
    let audit_count: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM auth_events
           WHERE user_id = $1 AND device_session_id IS NULL AND session_id IS NULL
             AND metadata->>'registration_id' = $2 AND metadata->>'reason' = 'device_removed'"#,
    )
    .bind(user)
    .bind(next["device_session_id"].as_str().unwrap())
    .fetch_one(&pool)
    .await?;
    assert_eq!(audit_count, 1);
    let renamed = server.patch(v1::auth::device::LIST)
        .add_header("Authorization", bearer(controller["access_token"].as_str().unwrap()))
        .json(&json!({"device_id":controller["device_session_id"],"device_name":"Living Room TV"})).await;
    renamed.assert_status_ok();
    assert_eq!(
        renamed.json::<Value>()["data"]["device_name"],
        "Living Room TV"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn revoke_reserves_a_name_until_removal_or_a_matching_sign_in(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _temp) = spawn(pool).await?;
    let user = create_user(&state, OWNER, PASSWORD).await?;
    let info = test_device_info(Uuid::new_v4(), "screen");
    let key = public_key_b64(&signing_key());
    let old =
        device_login(&server, OWNER, PASSWORD, info.clone(), Some(&key), true)
            .await;
    change(
        &server,
        &old,
        v1::auth::device::REVOKE,
        &old,
        StatusCode::OK,
    )
    .await;
    let other = device_login(
        &server,
        OWNER,
        PASSWORD,
        test_device_info(Uuid::new_v4(), "screen"),
        None,
        false,
    )
    .await;
    assert_eq!(
        other["device_registration"]["device_name"],
        "Living Room TV (2)"
    );
    assert!(list(&server, &other).await.iter().any(|d| d["id"]
        == old["device_session_id"]
        && d["status"] == "revoked"));

    let returned =
        device_login(&server, OWNER, PASSWORD, info.clone(), None, false).await;
    assert_eq!(
        returned["device_registration"]["device_name"],
        "Living Room TV"
    );
    assert_ne!(returned["device_session_id"], old["device_session_id"]);
    assert_eq!(list(&server, &returned).await.len(), 2);
    // A previously verified PIN update queued against the old registration
    // cannot attach trust to the new one via their shared fingerprint.
    assert!(
        state
            .auth_facade()
            .set_device_pin(
                user,
                serde_json::from_value(old["device_session_id"].clone())?,
                PIN_PROOF.into(),
                &Default::default(),
                chrono::Duration::days(7),
                None,
            )
            .await
            .is_err()
    );
    assert!(
        list(&server, &returned)
            .await
            .iter()
            .all(|row| row["pin_configured"] == false)
    );
    change(
        &server,
        &other,
        v1::auth::device::REVOKE,
        &old,
        StatusCode::NOT_FOUND,
    )
    .await;
    change(
        &server,
        &other,
        v1::auth::device::REVOKE,
        &returned,
        StatusCode::OK,
    )
    .await;
    change(
        &server,
        &other,
        v1::auth::device::REMOVE,
        &returned,
        StatusCode::OK,
    )
    .await;
    let unrelated = device_login(
        &server,
        OWNER,
        PASSWORD,
        test_device_info(Uuid::new_v4(), "different"),
        None,
        false,
    )
    .await;
    assert_eq!(
        unrelated["device_registration"]["device_name"],
        "Living Room TV"
    );
    assert_eq!(list(&server, &other).await.len(), 2);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn returning_client_survives_a_user_agent_update_without_transferring_trust(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _temp) = spawn(pool.clone()).await?;
    let user = create_user(&state, OWNER, PASSWORD).await?;
    let id = Uuid::new_v4();
    let info = test_device_info(id, "screen");
    let key = signing_key();
    let old = device_login(
        &server,
        OWNER,
        PASSWORD,
        info.clone(),
        Some(&public_key_b64(&key)),
        true,
    )
    .await;
    set_pin(
        &server,
        old["access_token"].as_str().unwrap(),
        &key,
        user,
        serde_json::from_value(old["device_session_id"].clone())?,
    )
    .await?;
    let login = |password: &str| {
        let mut updated = info.clone();
        updated["device_name"] = json!("  living room TV  ");
        updated["app_version"] = json!("3.0");
        server.post(v1::auth::device::LOGIN)
            .add_header("user-agent", "FerrexAndroid/3.0 (Android TV)")
            .json(&json!({"username":OWNER, "password":password,"device_info":updated, "remember_device":false}))
    };
    login("wrong").await.assert_status(StatusCode::UNAUTHORIZED);
    assert_eq!(list(&server, &old).await.len(), 1);
    // A failure after displacement must leave the original trust and login intact.
    sqlx::raw_sql("CREATE FUNCTION fail_device_login() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture issuance failure'; END $$; CREATE TRIGGER fail_device_login BEFORE INSERT ON auth_refresh_tokens FOR EACH ROW EXECUTE FUNCTION fail_device_login()").execute(&pool).await?;
    login(PASSWORD)
        .await
        .assert_status(StatusCode::INTERNAL_SERVER_ERROR);
    sqlx::query("DROP TRIGGER fail_device_login ON auth_refresh_tokens")
        .execute(&pool)
        .await?;
    assert_eq!(list(&server, &old).await[0]["status"], "trusted");
    let response = login(PASSWORD).await;
    response.assert_status_ok();
    let updated = response.json::<Value>()["data"].clone();
    assert_ne!(updated["device_session_id"], old["device_session_id"]);
    assert_eq!(
        updated["device_registration"]["device_name"],
        "living room TV"
    );
    let devices = list(&server, &updated).await;
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0]["status"], "pending");
    assert_eq!(devices[0]["metadata"]["device_id"], json!(id));
    signed_out(&server, &old).await;
    let again = login(PASSWORD).await;
    again.assert_status_ok();
    assert_eq!(
        again.json::<Value>()["data"]["device_session_id"],
        updated["device_session_id"]
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn existing_duplicate_reclaims_its_original_name_but_keeps_an_explicit_rename(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _temp) = spawn(pool.clone()).await?;
    let user = create_user(&state, OWNER, PASSWORD).await?;
    let info = test_device_info(Uuid::new_v4(), "screen");
    let login =
        || device_login(&server, OWNER, PASSWORD, info.clone(), None, false);
    let old = login().await;
    let original: Uuid =
        serde_json::from_value(old["device_session_id"].clone())?;
    change(
        &server,
        &old,
        v1::auth::device::REVOKE,
        &old,
        StatusCode::OK,
    )
    .await;
    // Simulate the live, numbered row created by an older server on re-login.
    let current: Uuid = sqlx::query_scalar(
        r#"INSERT INTO auth_device_sessions
               (id, user_id, device_fingerprint, device_name, platform,
                hardware_id, first_authenticated_by, metadata)
           SELECT gen_random_uuid(), user_id, device_fingerprint,
                  'Living Room TV (2)', platform, hardware_id, first_authenticated_by, metadata
           FROM auth_device_sessions WHERE id = $1 RETURNING id"#,
    )
    .bind(original)
    .fetch_one(&pool)
    .await?;
    let fresh = login().await;
    assert_eq!(fresh["device_session_id"], json!(current));
    assert_eq!(
        fresh["device_registration"]["device_name"],
        "Living Room TV"
    );
    assert_eq!(list(&server, &fresh).await.len(), 1);
    ferrex_core::domain::users::auth::infrastructure::repositories::device_session_repository::rename_device(
        &pool, user, current, "Cinema",
    ).await?.unwrap();
    let renamed = login().await;
    assert_eq!(renamed["device_registration"]["device_name"], "Cinema");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn conflicting_hardware_and_missing_identity_do_not_displace_a_device(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _temp) = spawn(pool).await?;
    create_user(&state, OWNER, PASSWORD).await?;
    let id = Uuid::new_v4();
    let first = device_login(
        &server,
        OWNER,
        PASSWORD,
        test_device_info(id, "A"),
        None,
        false,
    )
    .await;
    let different = device_login(
        &server,
        OWNER,
        PASSWORD,
        test_device_info(id, "B"),
        None,
        false,
    )
    .await;
    assert_eq!(
        different["device_registration"]["device_name"],
        "Living Room TV (2)"
    );
    server.post(v1::auth::device::LOGIN)
        .add_header("user-agent", USER_AGENT)
        .json(&json!({
            "username": OWNER, "password": PASSWORD,
            "device_info": test_device_info(Uuid::nil(), "A"), "remember_device": false
        }))
        .await.assert_status(StatusCode::BAD_REQUEST);
    assert_eq!(list(&server, &first).await.len(), 2);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn racing_app_versions_leave_one_registration_and_only_its_tokens_work(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _temp) = spawn(pool).await?;
    create_user(&state, OWNER, PASSWORD).await?;
    let info = test_device_info(Uuid::new_v4(), "screen");
    let request = |agent: &'static str| {
        server
            .post(v1::auth::device::LOGIN)
            .add_header("user-agent", agent)
            .json(&json!({"username": OWNER, "password": PASSWORD,
                     "device_info": info, "remember_device": false}))
    };
    let (a, b) = tokio::join!(async { request("Player/1").await }, async {
        request("Player/2").await
    });
    a.assert_status_ok();
    b.assert_status_ok();
    let a = a.json::<Value>()["data"].clone();
    let b = b.json::<Value>()["data"].clone();
    assert_ne!(a["device_session_id"], b["device_session_id"]);
    let status = server
        .get(v1::users::CURRENT)
        .add_header(
            "Authorization",
            bearer(a["access_token"].as_str().unwrap()),
        )
        .await
        .status_code();
    let (current, retired) = if status == StatusCode::OK {
        (&a, &b)
    } else {
        (&b, &a)
    };
    signed_out(&server, retired).await;
    let devices = list(&server, current).await;
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0]["id"], current["device_session_id"]);
    assert_eq!(devices[0]["name"], "Living Room TV");
    Ok(())
}
