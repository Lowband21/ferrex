//! Confirm a local authenticator through the same API that the UI uses.
//! The password alone must no longer register a device or yield a session.
use super::*;
use ferrex_console::browser;
use totp_rs::{Algorithm, TOTP};

const NAME: &str = "viewer";
const PASSWORD: &str = "DeviceSecret#123";

fn local() -> Value {
    json!({"username": NAME, "password": PASSWORD})
}

async fn enable(
    server: &TestServer,
    token: &str,
) -> Result<(TOTP, String, Vec<String>)> {
    let setup = server
        .post(browser::ENROLL)
        .add_header("Authorization", bearer(token))
        .await;
    setup.assert_status_ok();
    assert_eq!(setup.headers()["cache-control"], "no-store");
    let body = &setup.json::<Value>()["data"];
    let seed = body["secret"].as_str().context("seed")?;
    assert!(
        body["qr"]
            .as_str()
            .unwrap()
            .starts_with("data:image/svg+xml;base64,")
    );
    let authenticator = TOTP::new_unchecked(
        Algorithm::SHA1,
        6,
        1,
        30,
        data_encoding::BASE32_NOPAD.decode(seed.as_bytes())?,
    );
    let code = authenticator.generate(Utc::now().timestamp() as u64);
    let mut change = json!({"password": PASSWORD, "action": "enable",
        "ticket": body["ticket"], "two_factor_code": code});
    let submit = |token: &str, body: &Value| {
        server
            .post(browser::SECURITY)
            .add_header("Authorization", bearer(token))
            .json(body)
    };
    // A second session of the same account cannot finish the first session's setup.
    let other = server.post(v1::auth::LOGIN).json(&local()).await;
    other.assert_status_ok();
    let other = &other.json::<Value>()["data"];
    submit(other["access_token"].as_str().unwrap(), &change)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    change["two_factor_code"] = json!("bogus");
    submit(token, &change)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    change["two_factor_code"] = json!(code);
    let response = submit(token, &change).await;
    response.assert_status_ok();
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert!(!response.text().contains(seed));
    let security = &response.json::<Value>()["data"];
    assert_eq!(security["signed_out"], true);
    let codes: Vec<String> =
        serde_json::from_value(security["recovery_codes"].clone())?;
    assert_eq!(codes.len(), 10);
    removal::signed_out(server, other).await;
    Ok((authenticator, code, codes))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn old_devices_lose_access_but_the_pin_works_after_a_full_sign_in(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _folder) = spawn(pool.clone()).await?;
    let user = create_user(&state, NAME, PASSWORD).await?;
    let key = signing_key();
    let info = test_device_info(Uuid::new_v4(), "remembered");
    let login = device_login(
        &server,
        NAME,
        PASSWORD,
        info.clone(),
        Some(&public_key_b64(&key)),
        true,
    )
    .await;
    let device = serde_json::from_value(login["device_session_id"].clone())?;
    let token = login["access_token"].as_str().unwrap();
    assert_eq!(login["pin_enrollment"], "create_if_absent");
    set_pin(&server, token, &key, user, device).await?;
    let pin_hash: String = sqlx::query_scalar(
        "SELECT pin_hash FROM user_credentials WHERE user_id=$1",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    let pin = login_with_pin(&server, &key, user, device).await?;
    server
        .post(browser::ENROLL)
        .add_header(
            "Authorization",
            bearer(pin["access_token"].as_str().unwrap()),
        )
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let pending = issue_challenge(&server, device).await?;
    let parent = state
        .auth_service()
        .validate_session_token(pin["access_token"].as_str().unwrap())
        .await?
        .session_id;
    let before = state
        .auth_service()
        .issue_playback_ticket(user, parent, chrono::Duration::hours(6))
        .await?;
    let other = server.post(v1::auth::LOGIN).json(&local()).await;
    other.assert_status_ok();
    let (authenticator, first, _) = enable(
        &server,
        other.json::<Value>()["data"]["access_token"]
            .as_str()
            .unwrap(),
    )
    .await?;
    assert!(
        state
            .auth_service()
            .validate_session_token(before.as_str())
            .await
            .is_err()
    );
    assert!(
        state
            .auth_service()
            .issue_playback_ticket(user, parent, chrono::Duration::hours(6))
            .await
            .is_err()
    );
    removal::signed_out(&server, &login).await;
    removal::signed_out(&server, &pin).await;
    let challenge = serde_json::from_value(pending["challenge_id"].clone())?;
    let signature = sign_challenge(
        &key,
        challenge,
        pending["nonce"].as_str().unwrap(),
        user,
    )?;
    let old = server.post(v1::auth::device::PIN_LOGIN).json(&json!({
        "device_id": device, "client_proof": PIN_PROOF, "challenge_id": challenge,
        "device_signature": signature,
    })).await;
    assert!(!old.status_code().is_success());
    let mut request = json!({
        "username": NAME, "password": PASSWORD, "device_info": info, "remember_device": true,
        "device_public_key": public_key_b64(&key), "device_key_alg": "ed25519",
    });
    let submit = |body: &Value| {
        server
            .post(v1::auth::device::LOGIN)
            .add_header("user-agent", USER_AGENT)
            .json(body)
    };
    submit(&request)
        .await
        .assert_status(StatusCode::PRECONDITION_REQUIRED);
    request["two_factor_code"] = json!(first);
    submit(&request)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let trusted: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM auth_device_sessions
        WHERE user_id = $1 AND revoked_at IS NULL AND trusted_until > now())",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert!(!trusted);
    request["two_factor_code"] =
        json!(authenticator.generate(Utc::now().timestamp() as u64 + 30));
    let fresh = submit(&request).await;
    fresh.assert_status_ok();
    let fresh = &fresh.json::<Value>()["data"];
    let replacement =
        serde_json::from_value(fresh["device_session_id"].clone())?;
    assert_ne!(device, replacement);
    assert_eq!(fresh["requires_pin_setup"], false);
    assert_eq!(fresh["device_registration"]["pin_configured"], true);
    assert_eq!(fresh["pin_enrollment"], "verify_existing");
    let token = fresh["access_token"].as_str().unwrap();
    let pin_available = || async {
        let response = server
            .get(&format!(
                "{}?device_id={replacement}",
                v1::auth::device::STATUS
            ))
            .add_header("Authorization", bearer(token))
            .await;
        response.assert_status_ok();
        response.json::<Value>()["data"]["has_pin"].clone()
    };
    assert_eq!(pin_available().await, false);
    let challenge =
        enrollment_challenge(&server, token, replacement, "verify_existing")
            .await;
    assert_eq!(challenge["status"]["trusted"], false);
    let body = enrollment_body(&challenge, &key, user, replacement, PIN_PROOF)?;
    let result = enroll(&server, token, &body).await;
    assert_eq!(result["operation"]["state"], "succeeded");
    assert_eq!(result["trusted"], true);
    assert_eq!(pin_available().await, true);
    let unchanged: String = sqlx::query_scalar(
        "SELECT pin_hash FROM user_credentials WHERE user_id=$1",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert_eq!(pin_hash, unchanged);
    let pin = login_with_pin(&server, &key, user, replacement).await?;
    assert_eq!(pin["scope"], "playback");
    server
        .get(browser::SECURITY)
        .add_header(
            "Authorization",
            bearer(pin["access_token"].as_str().unwrap()),
        )
        .await
        .assert_status(StatusCode::FORBIDDEN);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn recovery_is_single_use_and_an_operator_reset_requires_an_audit_record(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _folder) = spawn(pool.clone()).await?;
    let user = create_user(&state, NAME, PASSWORD).await?;
    let answer = server.post(v1::auth::LOGIN).json(&local()).await;
    answer.assert_status_ok();
    let token = answer.json::<Value>()["data"]["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, _, codes) = enable(&server, &token).await?;
    let login = |body: &Value| server.post(v1::auth::LOGIN).json(body);
    login(&local())
        .await
        .assert_status(StatusCode::PRECONDITION_REQUIRED);
    let browser = server
        .post(browser::LOGIN)
        .add_header(browser::OURS, "1")
        .json(&local())
        .await;
    browser.assert_status(StatusCode::PRECONDITION_REQUIRED);
    assert!(!browser.headers().contains_key("set-cookie"));
    let mut proof = local();
    proof["two_factor_code"] = json!(codes[0].to_lowercase());
    let (left, right) = tokio::join!(async { login(&proof).await }, async {
        login(&proof).await
    });
    let (ok, replay) = if left.status_code().is_success() {
        (left, right)
    } else {
        (right, left)
    };
    ok.assert_status_ok();
    replay.assert_status(StatusCode::UNAUTHORIZED);
    let active = &ok.json::<Value>()["data"];
    let auth = bearer(active["access_token"].as_str().unwrap());
    let status = server
        .get(browser::SECURITY)
        .add_header("Authorization", &auth)
        .await;
    status.assert_status_ok();
    assert_eq!(
        status.json::<Value>()["data"]["account"]["recovery_codes_left"],
        9
    );
    assert!(!status.text().contains(&codes[1]));
    let replace = json!({"action": "replace_codes", "password": PASSWORD, "two_factor_code": codes[1]});
    let changed = server
        .post(browser::SECURITY)
        .add_header("Authorization", &auth)
        .json(&replace)
        .await;
    changed.assert_status_ok();
    let fresh = changed.json::<Value>()["data"]["recovery_codes"].clone();
    proof["two_factor_code"] = json!(codes[2]);
    login(&proof).await.assert_status(StatusCode::UNAUTHORIZED);
    let old = &proof;
    assert!(
        !server
            .post(browser::SECURITY)
            .add_header("Authorization", &auth)
            .json(&json!({"action":"reset", "password":PASSWORD}))
            .await
            .status_code()
            .is_success()
    );
    login(old).await.assert_status(StatusCode::UNAUTHORIZED);
    let service = state.auth_service();
    sqlx::raw_sql("CREATE FUNCTION refuse_reset() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN IF NEW.action = 'user.totp_reset' THEN RAISE EXCEPTION 'cannot audit'; END IF;
        RETURN NEW; END $$; CREATE TRIGGER refuse_reset BEFORE INSERT ON server_changes
        FOR EACH ROW EXECUTE FUNCTION refuse_reset()").execute(&pool).await?;
    assert!(
        service
            .reset_authenticator_from_command_line(NAME)
            .await
            .is_err()
    );
    server
        .get(browser::SECURITY)
        .add_header("Authorization", &auth)
        .await
        .assert_status_ok();
    login(&local())
        .await
        .assert_status(StatusCode::PRECONDITION_REQUIRED);
    proof["two_factor_code"] = fresh[0].clone();
    let browser = server
        .post(browser::LOGIN)
        .add_header(browser::OURS, "1")
        .json(&proof)
        .await;
    browser.assert_status_ok();
    assert!(browser.headers().contains_key("set-cookie"));
    sqlx::raw_sql("DROP TRIGGER refuse_reset ON server_changes")
        .execute(&pool)
        .await?;
    assert!(service.reset_authenticator_from_command_line(NAME).await?);
    assert!(!service.reset_authenticator_from_command_line(NAME).await?);
    removal::signed_out(&server, active).await;
    login(&local()).await.assert_status_ok();
    let audit: Vec<String> = sqlx::query_scalar("SELECT actor_name FROM server_changes WHERE action = 'user.totp_reset' AND target_id = $1")
        .bind(user.to_string()).fetch_all(&pool).await?;
    assert_eq!(audit, ["The command line"]);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn local_credentials_are_required_to_turn_off_a_factor(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _folder) = spawn(pool).await?;
    create_user(&state, NAME, PASSWORD).await?;
    let before = server.post(v1::auth::LOGIN).json(&local()).await;
    let token = before.json::<Value>()["data"]["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, _, codes) = enable(&server, &token).await?;
    let mut proof = local();
    proof["two_factor_code"] = json!(codes[0]);
    let active = server.post(v1::auth::LOGIN).json(&proof).await;
    active.assert_status_ok();
    let active = &active.json::<Value>()["data"];
    let auth = bearer(active["access_token"].as_str().unwrap());
    let disable = |password: &str, code: &str| {
        server.post(browser::SECURITY)
        .add_header("Authorization", &auth)
        .json(&json!({"action": "disable", "password":password, "two_factor_code":code}))
    };
    disable("incorrect", &codes[1])
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    disable(PASSWORD, &codes[0])
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    disable(PASSWORD, "")
        .await
        .assert_status(StatusCode::PRECONDITION_REQUIRED);
    let answer = disable(PASSWORD, &codes[1]).await;
    answer.assert_status_ok();
    assert_eq!(answer.json::<Value>()["data"]["signed_out"], true);
    removal::signed_out(&server, active).await;
    server
        .post(v1::auth::LOGIN)
        .json(&local())
        .await
        .assert_status_ok();
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn invalid_codes_share_the_password_lockout(pool: PgPool) -> Result<()> {
    let (server, state, _folder) = spawn(pool.clone()).await?;
    let user = create_user(&state, NAME, PASSWORD).await?;
    let login = |body: &Value| server.post(v1::auth::LOGIN).json(body);
    let before = login(&local()).await;
    let token = before.json::<Value>()["data"]["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, _, codes) = enable(&server, &token).await?;
    let mut proof = local();
    proof["two_factor_code"] = json!("wrong");
    for _ in 0..5 {
        login(&local())
            .await
            .assert_status(StatusCode::PRECONDITION_REQUIRED);
        login(&proof).await.assert_status(StatusCode::UNAUTHORIZED);
    }
    let locked: bool = sqlx::query_scalar(
        "SELECT is_locked AND locked_until > now() FROM users WHERE id=$1",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert!(locked);
    proof["two_factor_code"] = json!(codes[0]);
    assert!(!login(&proof).await.status_code().is_success());
    Ok(())
}
