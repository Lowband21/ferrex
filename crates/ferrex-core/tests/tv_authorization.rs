//! Published proof conformance and disposable PostgreSQL authority/race tests.
use anyhow::Result;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{Duration, Utc};
use ed25519_dalek::{Signer, SigningKey};
use ferrex_core::{
    api::types::tv_authorization::*,
    domain::users::auth::{
        AuthCrypto,
        device::Platform,
        domain::{services::*, value_objects::DeviceFingerprint},
        infrastructure::repositories::PostgresAuthEventRepository,
    },
};
use sqlx::PgPool;
use std::{net::IpAddr, sync::Arc};
use uuid::Uuid;
const VECTOR: &str = r#"{"input": {"server_id": "00112233-4455-6677-8899-aabbccddeeff", "create_id": "019077fd-3000-7000-8000-000000000001", "device_id": "10213243-5465-7687-98a9-bacbdcedfe0f", "challenge_id": "20314253-6475-7687-98a9-bacbdcedfe0f", "redeem_id": "019077fd-3000-7000-8000-000000000002", "cancel_id": "019077fd-3000-7000-8000-000000000003", "abandon_id": "019077fd-3000-7000-8000-000000000004", "issued_at_ms": 1720000000000, "platform": "android", "app_version": "1.0", "device_name": "TV \u03b1", "hardware_id": null, "user_agent": "Ferrex-TV/1.0", "remember_device": false, "poll_secret_hex": "202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f", "test_only_seed_hex": "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f", "public_key_hex": "03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8"}, "device_bytes_hex": "000000134665727265782d54562d6465766963652d763100000010102132435465768798a9bacbdcedfe0f00000007656432353531390000002003a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b800000007616e64726f696400000003312e3000000005545620ceb1000000000000000d4665727265782d54562f312e300000000100", "poll_secret_sha256": "72dbb7336c76780023f83da4c355f2eeea85733b13d3477697917790c1229084", "request_digest_hex": "313ee34cf2d95c0992ba9a59bd308f12da48938db3f0e59cf3b118b4b5a2ca67", "vectors": {"create": {"length": 260, "message_hex": "000000134665727265782d54562d6372656174652d763100010000001000112233445566778899aabbccddeeff00000010019077fd300070008000000000000001000000080000019077fd30000000008f000000134665727265782d54562d6465766963652d763100000010102132435465768798a9bacbdcedfe0f00000007656432353531390000002003a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b800000007616e64726f696400000003312e3000000005545620ceb1000000000000000d4665727265782d54562f312e3000000001000000002072dbb7336c76780023f83da4c355f2eeea85733b13d3477697917790c1229084", "sha256": "313ee34cf2d95c0992ba9a59bd308f12da48938db3f0e59cf3b118b4b5a2ca67", "signature_hex": "3bf4b60488848f871165167ff194c017220b992d43a2584522720569353a80e1ab6baf6c47f06156fcd282409df965b9540315930f2b5856cff444548e92f90f"}, "redeem": {"length": 189, "message_hex": "000000134665727265782d54562d72656465656d2d763100010000001000112233445566778899aabbccddeeff00000010203142536475768798a9bacbdcedfe0f00000010019077fd30007000800000000000000100000010019077fd30007000800000000000000200000008000000000000000100000020313ee34cf2d95c0992ba9a59bd308f12da48938db3f0e59cf3b118b4b5a2ca670000002072dbb7336c76780023f83da4c355f2eeea85733b13d3477697917790c1229084", "sha256": "370ace36f1239864fa873f3068d6652663220ae7e0cc8056205cc333ddaf3fbf", "signature_hex": "d6161d879d2058d3c09b2b18d848d2b44073df8c389edf49b52d90b213806664a1ba9ddb6f6a5b2d5f55c0ab1bc9539665753b6d5b8f3584fdca891e422ef103"}, "cancel": {"length": 189, "message_hex": "000000134665727265782d54562d63616e63656c2d763100010000001000112233445566778899aabbccddeeff00000010203142536475768798a9bacbdcedfe0f00000010019077fd30007000800000000000000100000010019077fd30007000800000000000000300000008000000000000000000000020313ee34cf2d95c0992ba9a59bd308f12da48938db3f0e59cf3b118b4b5a2ca670000002072dbb7336c76780023f83da4c355f2eeea85733b13d3477697917790c1229084", "sha256": "dc4a654e2f295764c679c9831a163ebcd6a1cbbd6d7a582f27d4b6fc60aa6bd1", "signature_hex": "9c105c64c94cc5438b014ad41a2b86f25c2aff7d7bfc8046c704def3671ed8b33468f3682c53a553daf0b48c2bfa94fad6b4917a18b978c51a8906cc1230ab02"}, "abandon": {"length": 210, "message_hex": "000000144665727265782d54562d6162616e646f6e2d763100010000001000112233445566778899aabbccddeeff00000010203142536475768798a9bacbdcedfe0f00000010019077fd30007000800000000000000100000010019077fd30007000800000000000000400000008000000000000000200000020313ee34cf2d95c0992ba9a59bd308f12da48938db3f0e59cf3b118b4b5a2ca670000002072dbb7336c76780023f83da4c355f2eeea85733b13d3477697917790c122908400000010019077fd300070008000000000000002", "sha256": "c4e4ca3ab229476058e8ff0aa96f2552a3e87bae8a017549dccbb397bd526636", "signature_hex": "d9f2e1833cfda1dfdea3fbf187f6ac60a99c7cee715d0ed083cc20efed347cdc12e70002543d004b28c696ad5edcfd6062910b966256f61161480326303f9101"}}}"#;
#[test]
fn independently_published_vectors_and_mutations() -> Result<()> {
    let v: serde_json::Value = serde_json::from_str(VECTOR)?;
    let i = &v["input"];
    let id = |key: &str| Uuid::parse_str(i[key].as_str().unwrap()).unwrap();
    let public =
        STANDARD.encode(hex::decode(i["public_key_hex"].as_str().unwrap())?);
    let secret =
        STANDARD.encode(hex::decode(i["poll_secret_hex"].as_str().unwrap())?);
    let d = TvDevice {
        device_id: id("device_id"),
        key_algorithm: "ed25519".into(),
        public_key: public.clone(),
        platform: Platform::Android,
        app_version: "1.0".into(),
        device_name: "TV α".into(),
        hardware_id: None,
        user_agent: "Ferrex-TV/1.0".into(),
        remember_device: false,
    };
    assert_eq!(
        hex::encode(tv_device_bytes(&d).unwrap()),
        v["device_bytes_hex"]
    );
    let c = TvCreate {
        server_id: id("server_id"),
        create_id: id("create_id"),
        issued_at_ms: "1720000000000".into(),
        device: d,
        poll_secret: secret.clone(),
        signature: String::new(),
    };
    for (kind, revision) in [
        ("create", "0"),
        ("redeem", "1"),
        ("cancel", "0"),
        ("abandon", "2"),
    ] {
        let bytes = if kind == "create" {
            tv_create_proof(&c).unwrap()
        } else {
            tv_action_proof(
                kind,
                id("challenge_id"),
                &TvAction {
                    server_id: c.server_id,
                    create_id: c.create_id,
                    action_id: id(&format!("{kind}_id")),
                    expected_revision: revision.into(),
                    request_digest: v["request_digest_hex"]
                        .as_str()
                        .unwrap()
                        .into(),
                    poll_secret: secret.clone(),
                    signature: String::new(),
                    original_redeem_id: (kind == "abandon")
                        .then(|| id("redeem_id")),
                },
            )
            .unwrap()
        };
        assert_eq!(hex::encode(&bytes), v["vectors"][kind]["message_hex"]);
        assert_eq!(
            hex::encode(tv_digest(&bytes)),
            v["vectors"][kind]["sha256"]
        );
        let signature = STANDARD.encode(hex::decode(
            v["vectors"][kind]["signature_hex"].as_str().unwrap(),
        )?);
        assert!(tv_verify(&public, &signature, &bytes).is_ok());
        let mut bad = bytes;
        bad[9] ^= 1;
        assert!(tv_verify(&public, &signature, &bad).is_err());
    }
    for invalid in ["", "00", "01", "-1", "+1", "9223372036854775808"] {
        assert!(tv_decimal(invalid).is_err());
    }
    let mut wire = serde_json::to_value(c)?;
    wire["server_id"] =
        serde_json::json!("00112233-4455-6677-8899-AABBCCDDEEFF");
    assert!(serde_json::from_value::<TvCreate>(wire).is_err());
    Ok(())
}
fn service(pool: PgPool) -> Result<(AuthenticationService, Arc<AuthCrypto>)> {
    let c = Arc::new(AuthCrypto::new("tv-fixture-pepper", "tv-fixture-hmac")?);
    Ok((
        create_authentication_service(pool.clone(), c.clone())
            .with_event_repository(Arc::new(PostgresAuthEventRepository::new(
                pool,
            ))),
        c,
    ))
}
async fn owner(pool: &PgPool, c: &AuthCrypto) -> Result<TvActor> {
    let id = Uuid::now_v7();
    let session = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'TV fixture')").bind(id).bind(id.to_string()).execute(pool).await?;
    sqlx::query(
        "INSERT INTO user_credentials(user_id,password_hash) VALUES($1,$2)",
    )
    .bind(id)
    .bind(c.hash_password("FixturePassword123!")?)
    .execute(pool)
    .await?;
    sqlx::query("INSERT INTO auth_sessions(id,user_id,session_token_hash,expires_at) VALUES($1,$2,$3,now()+interval '1 hour')").bind(session).bind(id).bind(c.hash_token(&session.to_string())).execute(pool).await?;
    Ok(TvActor {
        user_id: id,
        session_id: session,
    })
}
fn ip() -> IpAddr {
    "192.0.2.1".parse().unwrap()
}
async fn create(
    s: &AuthenticationService,
) -> Result<(TvCreate, TvCreated, SigningKey)> {
    let seed = *Uuid::now_v7().as_bytes();
    let mut key = [0; 32];
    key[..16].copy_from_slice(&seed);
    create_as(s, SigningKey::from_bytes(&key), Uuid::now_v7(), "1").await
}
/// A request from one TV identity. Each app version gets its own fingerprint, as the
/// User-Agent in the real one carries the version.
async fn create_as(
    s: &AuthenticationService,
    key: SigningKey,
    device_id: Uuid,
    app_version: &str,
) -> Result<(TvCreate, TvCreated, SigningKey)> {
    let mut fingerprint = device_id.as_bytes().to_vec();
    if app_version != "1" {
        fingerprint.extend_from_slice(app_version.as_bytes());
    }
    let mut r = TvCreate {
        server_id: s.tv_capabilities().await?.server_id,
        create_id: Uuid::now_v7(),
        issued_at_ms: Utc::now().timestamp_millis().to_string(),
        device: TvDevice {
            device_id,
            key_algorithm: "ed25519".into(),
            public_key: STANDARD.encode(key.verifying_key().as_bytes()),
            platform: Platform::Android,
            app_version: app_version.into(),
            device_name: "Fixture TV".into(),
            hardware_id: None,
            user_agent: "Fixture".into(),
            remember_device: false,
        },
        poll_secret: STANDARD.encode([8; 32]),
        signature: String::new(),
    };
    r.signature =
        STANDARD.encode(key.sign(&tv_create_proof(&r).unwrap()).to_bytes());
    let created = s
        .tv_create(
            ip(),
            r.clone(),
            DeviceFingerprint::from_hash(hex::encode(tv_digest(&fingerprint)))?,
        )
        .await?;
    Ok((r, created, key))
}
/// Approve and redeem a request from this TV identity; returns the device record used.
async fn sign_in_as(
    s: &AuthenticationService,
    a: TvActor,
    key: SigningKey,
    device_id: Uuid,
    app_version: &str,
) -> Result<Uuid> {
    let (request, created, key) =
        create_as(s, key, device_id, app_version).await?;
    let approved = approve(s, a, &created).await?;
    let r = action("redeem", &request, &created, &approved, &key, None);
    match s
        .tv_redeem(
            ip(),
            approved.challenge_id,
            r,
            Duration::days(7),
            Default::default(),
        )
        .await?
    {
        TvRedemption::Delivered { device, .. } => Ok(device.id()),
        TvRedemption::Consumed(_) => anyhow::bail!("redemption not delivered"),
    }
}
/// What a username/password sign-in on the TV leaves: its device ID and no key.
async fn password_record(
    pool: &PgPool,
    user_id: Uuid,
    device_id: Uuid,
) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO auth_device_sessions(id,user_id,device_fingerprint,device_name,status,first_authenticated_by,metadata) VALUES($1,$2,$3,'Password TV','trusted',$2,$4)").bind(id).bind(user_id).bind(id.simple().to_string().repeat(2)).bind(serde_json::json!({"device_id":device_id,"remember_device":false})).execute(pool).await?;
    Ok(id)
}
async fn approve(
    s: &AuthenticationService,
    a: TvActor,
    c: &TvCreated,
) -> Result<TvStatus> {
    let review = s.tv_review(ip(), a, c.code.as_ref().unwrap()).await?;
    Ok(s.tv_decide(
        ip(),
        a,
        c.status.challenge_id,
        TvDecision {
            decision_id: Uuid::now_v7(),
            expected_revision: review.status.revision,
            request_digest: review.request_digest,
            review_handle: review.review_handle,
            approve: true,
        },
    )
    .await?)
}
fn action(
    kind: &str,
    c: &TvCreate,
    created: &TvCreated,
    status: &TvStatus,
    key: &SigningKey,
    original: Option<Uuid>,
) -> TvAction {
    let mut a = TvAction {
        server_id: c.server_id,
        create_id: c.create_id,
        action_id: Uuid::now_v7(),
        expected_revision: status.revision.clone(),
        request_digest: created.request_digest.clone(),
        poll_secret: c.poll_secret.clone(),
        signature: String::new(),
        original_redeem_id: original,
    };
    a.signature = STANDARD.encode(
        key.sign(&tv_action_proof(kind, status.challenge_id, &a).unwrap())
            .to_bytes(),
    );
    a
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn concurrent_redemption_single_delivery_and_exact_family_abandon(
    pool: PgPool,
) -> Result<()> {
    let (s, c) = service(pool.clone())?;
    let a = owner(&pool, &c).await?;
    let (request, created, key) = create(&s).await?;
    let approved = approve(&s, a, &created).await?;
    let r = action("redeem", &request, &created, &approved, &key, None);
    let (other, _) = service(pool.clone())?;
    let (one, two) = tokio::join!(
        s.tv_redeem(
            ip(),
            approved.challenge_id,
            r.clone(),
            Duration::days(7),
            Default::default()
        ),
        other.tv_redeem(
            ip(),
            approved.challenge_id,
            r.clone(),
            Duration::days(7),
            Default::default()
        )
    );
    let delivered = match (one?, two?) {
        (
            TvRedemption::Delivered {
                status,
                bundle,
                device,
            },
            TvRedemption::Consumed(_),
        )
        | (
            TvRedemption::Consumed(_),
            TvRedemption::Delivered {
                status,
                bundle,
                device,
            },
        ) => (status, bundle, device),
        _ => panic!("exactly one delivery"),
    };
    let rotated = s
        .refresh_session(delivered.1.refresh_token.as_str())
        .await?;
    let abandon = action(
        "abandon",
        &request,
        &created,
        &delivered.0,
        &key,
        Some(r.action_id),
    );
    assert_eq!(
        s.tv_abandon(ip(), approved.challenge_id, abandon.clone())
            .await?
            .state,
        TvState::Abandoned
    );
    let revoked: bool =
        sqlx::query_scalar("SELECT revoked FROM auth_sessions WHERE id=$1")
            .bind(rotated.session_record_id)
            .fetch_one(&pool)
            .await?;
    assert!(revoked);
    assert_eq!(
        s.tv_abandon(ip(), approved.challenge_id, abandon)
            .await?
            .state,
        TvState::Abandoned
    );
    assert!(matches!(
        s.tv_redeem(
            ip(),
            approved.challenge_id,
            r,
            Duration::days(7),
            Default::default()
        )
        .await?,
        TvRedemption::Consumed(_)
    ));
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM auth_sessions WHERE device_session_id=$1",
    )
    .bind(delivered.2.id())
    .fetch_one(&pool)
    .await?;
    assert_eq!(count, 2);
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn two_accounts_cannot_approve_same_request_and_rotated_phone_is_fenced(
    pool: PgPool,
) -> Result<()> {
    let (s, c) = service(pool.clone())?;
    let a = owner(&pool, &c).await?;
    let b = owner(&pool, &c).await?;
    let (request, created, key) = create(&s).await?;
    let ra = s.tv_review(ip(), a, created.code.as_ref().unwrap()).await?;
    let rb = s.tv_review(ip(), b, created.code.as_ref().unwrap()).await?;
    let decision = |v: TvReview| TvDecision {
        decision_id: Uuid::now_v7(),
        expected_revision: v.status.revision,
        request_digest: v.request_digest,
        review_handle: v.review_handle,
        approve: true,
    };
    let (other, _) = service(pool.clone())?;
    let (x, y) = tokio::join!(
        s.tv_decide(ip(), a, created.status.challenge_id, decision(ra)),
        other.tv_decide(ip(), b, created.status.challenge_id, decision(rb))
    );
    assert_ne!(x.is_ok(), y.is_ok());
    let (winner, status) = if let Ok(status) = x {
        (a, status)
    } else {
        (b, y?)
    };
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE id=$1")
        .bind(winner.session_id)
        .execute(&pool)
        .await?;
    let r = action("redeem", &request, &created, &status, &key, None);
    assert!(matches!(
        s.tv_redeem(
            ip(),
            status.challenge_id,
            r,
            Duration::days(7),
            Default::default()
        )
        .await,
        Err(TvAuthError::Forbidden)
    ));
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM auth_refresh_tokens")
            .fetch_one(&pool)
            .await?;
    assert_eq!(count, 0);
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn issuance_failure_rolls_back_tokens_device_and_request(
    pool: PgPool,
) -> Result<()> {
    let (s, c) = service(pool.clone())?;
    let a = owner(&pool, &c).await?;
    let (request, created, key) = create(&s).await?;
    let approved = approve(&s, a, &created).await?;
    sqlx::raw_sql("CREATE FUNCTION reject_tv_issue() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.state='issued' THEN RAISE EXCEPTION 'fixture failure after token inserts'; END IF; RETURN NEW; END $$; CREATE TRIGGER reject_tv_issue BEFORE UPDATE ON tv_authorization_requests FOR EACH ROW EXECUTE FUNCTION reject_tv_issue();").execute(&pool).await?;
    let r = action("redeem", &request, &created, &approved, &key, None);
    assert!(
        s.tv_redeem(
            ip(),
            approved.challenge_id,
            r.clone(),
            Duration::days(7),
            Default::default()
        )
        .await
        .is_err()
    );
    let sessions:i64=sqlx::query_scalar("SELECT count(*) FROM auth_sessions WHERE device_session_id IS NOT NULL").fetch_one(&pool).await?;
    assert_eq!(sessions, 0);
    let devices: i64 =
        sqlx::query_scalar("SELECT count(*) FROM auth_device_sessions")
            .fetch_one(&pool)
            .await?;
    assert_eq!(devices, 0);
    let state: String = sqlx::query_scalar(
        "SELECT state FROM tv_authorization_requests WHERE id=$1",
    )
    .bind(approved.challenge_id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(state, "approved");
    sqlx::query("DROP TRIGGER reject_tv_issue ON tv_authorization_requests")
        .execute(&pool)
        .await?;
    assert!(matches!(
        s.tv_redeem(
            ip(),
            approved.challenge_id,
            r,
            Duration::days(7),
            Default::default()
        )
        .await?,
        TvRedemption::Delivered { .. }
    ));
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn abandonment_preserves_later_independent_login(
    pool: PgPool,
) -> Result<()> {
    let (s, c) = service(pool.clone())?;
    let a = owner(&pool, &c).await?;
    let (request, created, key) = create(&s).await?;
    let approved = approve(&s, a, &created).await?;
    let r = action("redeem", &request, &created, &approved, &key, None);
    let (status, device) = match s
        .tv_redeem(
            ip(),
            approved.challenge_id,
            r.clone(),
            Duration::days(7),
            Default::default(),
        )
        .await?
    {
        TvRedemption::Delivered { status, device, .. } => (status, device),
        _ => panic!("first issuance"),
    };
    let (independent, _) = s
        .issue_device_password_session_with_policy(
            a.user_id,
            device.id(),
            Duration::days(7),
        )
        .await?;
    let abandon = action(
        "abandon",
        &request,
        &created,
        &status,
        &key,
        Some(r.action_id),
    );
    s.tv_abandon(ip(), approved.challenge_id, abandon).await?;
    let revoked: bool =
        sqlx::query_scalar("SELECT revoked FROM auth_sessions WHERE id=$1")
            .bind(independent.session_record_id)
            .fetch_one(&pool)
            .await?;
    assert!(!revoked);
    let revoked: bool = sqlx::query_scalar(
        "SELECT revoked FROM auth_refresh_tokens WHERE id=$1",
    )
    .bind(independent.refresh_record_id)
    .fetch_one(&pool)
    .await?;
    assert!(!revoked);
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn revoked_records_are_not_revived_and_mismatched_ones_refuse(
    pool: PgPool,
) -> Result<()> {
    let (s, c) = service(pool.clone())?;
    let a = owner(&pool, &c).await?;
    // The TV's own earlier record, revoked: same ID, key and fingerprint.
    let device_id = Uuid::now_v7();
    let key = SigningKey::from_bytes(&[9; 32]);
    let revoked = Uuid::now_v7();
    let fp = hex::encode(tv_digest(device_id.as_bytes()));
    sqlx::query("INSERT INTO auth_device_sessions(id,user_id,device_fingerprint,device_name,status,first_authenticated_by,device_public_key,device_key_alg,metadata,revoked_at) VALUES($1,$2,$3,'Old TV','revoked',$2,$4,'ed25519',$5,now())").bind(revoked).bind(a.user_id).bind(&fp).bind(STANDARD.encode(key.verifying_key().as_bytes())).bind(serde_json::json!({"device_id":device_id})).execute(&pool).await?;
    let approved = sign_in_as(&s, a, key.clone(), device_id, "1").await?;
    assert_ne!(approved, revoked, "a revoked record is not revived");
    // The revoked and the new record now share a fingerprint; then an app update.
    for version in ["1", "2"] {
        let again = sign_in_as(&s, a, key.clone(), device_id, version).await?;
        assert_eq!(again, approved, "the new record is re-admitted");
    }
    let status: String = sqlx::query_scalar(
        "SELECT status::text FROM auth_device_sessions WHERE id=$1",
    )
    .bind(revoked)
    .fetch_one(&pool)
    .await?;
    assert_eq!(status, "revoked");
    // A live record holding a TV's ID under another key still refuses approval.
    let (request, created, _key) = create(&s).await?;
    let fp = hex::encode(tv_digest(request.device.device_id.as_bytes()));
    sqlx::query("INSERT INTO auth_device_sessions(id,user_id,device_fingerprint,device_name,status,first_authenticated_by,device_public_key,device_key_alg,metadata) VALUES($1,$2,$3,'Other TV','trusted',$2,$4,'ed25519',$5)").bind(Uuid::now_v7()).bind(a.user_id).bind(&fp).bind(STANDARD.encode([5;32])).bind(serde_json::json!({"device_id":request.device.device_id})).execute(&pool).await?;
    assert!(approve(&s, a, &created).await.is_err());
    let state: String = sqlx::query_scalar(
        "SELECT state FROM tv_authorization_requests WHERE id=$1",
    )
    .bind(created.status.challenge_id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(state, "pending");
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn password_sign_ins_and_app_updates_do_not_block_phone_approval(
    pool: PgPool,
) -> Result<()> {
    let (s, c) = service(pool.clone())?;
    let a = owner(&pool, &c).await?;
    let device_id = Uuid::now_v7();
    let key = SigningKey::from_bytes(&[7; 32]);
    let earlier = password_record(&pool, a.user_id, device_id).await?;
    let approved = sign_in_as(&s, a, key.clone(), device_id, "1").await?;
    assert_ne!(approved, earlier, "a keyless record is not taken over");
    let later = password_record(&pool, a.user_id, device_id).await?;
    // An app update changes the fingerprint; the TV keeps its ID and key.
    let updated = sign_in_as(&s, a, key.clone(), device_id, "2").await?;
    assert_eq!(updated, approved, "the keyed record is re-admitted");
    for (id, expected) in [
        (earlier, None),
        (later, None),
        (
            approved,
            Some(STANDARD.encode(key.verifying_key().as_bytes())),
        ),
    ] {
        let stored: Option<String> = sqlx::query_scalar(
            "SELECT device_public_key FROM auth_device_sessions WHERE id=$1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await?;
        assert_eq!(stored, expected);
    }
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn cancellation_and_redemption_have_one_terminal_winner(
    pool: PgPool,
) -> Result<()> {
    let (s, c) = service(pool.clone())?;
    let a = owner(&pool, &c).await?;
    let (request, created, key) = create(&s).await?;
    let approved = approve(&s, a, &created).await?;
    let redeem = action("redeem", &request, &created, &approved, &key, None);
    let cancel = action("cancel", &request, &created, &approved, &key, None);
    let (other, _) = service(pool.clone())?;
    let (x, y) = tokio::join!(
        s.tv_redeem(
            ip(),
            approved.challenge_id,
            redeem,
            Duration::days(7),
            Default::default()
        ),
        other.tv_cancel(ip(), approved.challenge_id, cancel)
    );
    assert_ne!(x.is_ok(), y.is_ok());
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM auth_refresh_tokens")
            .fetch_one(&pool)
            .await?;
    assert_eq!(count, if x.is_ok() { 1 } else { 0 });
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn concurrent_tv_redemptions_accept_more_than_ten_devices(
    pool: PgPool,
) -> Result<()> {
    let (s, c) = service(pool.clone())?;
    let a = owner(&pool, &c).await?;
    for _ in 0..11 {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO auth_device_sessions(id,user_id,device_fingerprint,device_name,status,first_authenticated_by,trusted_until) VALUES($1,$2,$3,'Existing','trusted',$2,now()+interval '1 day')").bind(id).bind(a.user_id).bind(id.simple().to_string().repeat(2)).execute(&pool).await?;
    }
    let (r1, c1, k1) = create(&s).await?;
    let (r2, c2, k2) = create(&s).await?;
    let p1 = approve(&s, a, &c1).await?;
    let p2 = approve(&s, a, &c2).await?;
    let a1 = action("redeem", &r1, &c1, &p1, &k1, None);
    let a2 = action("redeem", &r2, &c2, &p2, &k2, None);
    let (other, _) = service(pool.clone())?;
    let (x, y) = tokio::join!(
        s.tv_redeem(
            ip(),
            p1.challenge_id,
            a1,
            Duration::days(7),
            Default::default()
        ),
        other.tv_redeem(
            ip(),
            p2.challenge_id,
            a2,
            Duration::days(7),
            Default::default()
        )
    );
    assert!(x.is_ok(), "{:?}", x.as_ref().err());
    assert!(y.is_ok(), "{:?}", y.as_ref().err());
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM auth_device_sessions WHERE user_id=$1",
    )
    .bind(a.user_id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(count, 13);
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn actual_phone_refresh_and_account_lock_fence_unissued_approval(
    pool: PgPool,
) -> Result<()> {
    let (s, c) = service(pool.clone())?;
    let mut a = owner(&pool, &c).await?;
    let phone = s
        .authenticate_with_password(
            &a.user_id.to_string(),
            "FixturePassword123!",
        )
        .await?;
    a.session_id = phone.session_record_id;
    let (request, created, key) = create(&s).await?;
    let approved = approve(&s, a, &created).await?;
    let rotated = s.refresh_session(phone.refresh_token.as_str()).await?;
    let r = action("redeem", &request, &created, &approved, &key, None);
    assert!(matches!(
        s.tv_redeem(
            ip(),
            approved.challenge_id,
            r,
            Duration::days(7),
            Default::default()
        )
        .await,
        Err(TvAuthError::Forbidden)
    ));
    a.session_id = rotated.session_record_id;
    let (request, created, key) = create(&s).await?;
    let approved = approve(&s, a, &created).await?;
    sqlx::query("UPDATE users SET is_locked=true,locked_until=now()+interval '1 hour' WHERE id=$1").bind(a.user_id).execute(&pool).await?;
    let r = action("redeem", &request, &created, &approved, &key, None);
    assert!(matches!(
        s.tv_redeem(
            ip(),
            approved.challenge_id,
            r,
            Duration::days(7),
            Default::default()
        )
        .await,
        Err(TvAuthError::Forbidden)
    ));
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn polling_replay_retention_and_capacity_do_not_issue(
    pool: PgPool,
) -> Result<()> {
    let (s, _) = service(pool.clone())?;
    let (r, c, key) = create(&s).await?;
    let p = TvPoll {
        poll_secret: r.poll_secret.clone(),
    };
    assert_eq!(
        s.tv_poll(ip(), c.status.challenge_id, p.clone())
            .await?
            .state,
        TvState::Pending
    );
    assert!(matches!(
        s.tv_poll(ip(), c.status.challenge_id, p).await,
        Err(TvAuthError::Limited(5))
    ));
    let (other, _) = service(pool.clone())?;
    let replay = other
        .tv_create(
            ip(),
            r.clone(),
            DeviceFingerprint::from_hash(hex::encode(tv_digest(
                r.device.device_id.as_bytes(),
            )))?,
        )
        .await?;
    assert_eq!(replay.code, c.code);
    assert_eq!(replay.status.expires_at, c.status.expires_at);
    let mut old = r.clone();
    let mut bytes = *old.create_id.as_bytes();
    bytes[..6].copy_from_slice(&[1, 0, 0, 0, 0, 0]);
    old.create_id = Uuid::from_bytes(bytes);
    old.signature =
        STANDARD.encode(key.sign(&tv_create_proof(&old).unwrap()).to_bytes());
    assert!(matches!(
        s.tv_create(ip(), old, DeviceFingerprint::from_hash("a".repeat(64))?)
            .await,
        Err(TvAuthError::Invalid)
    ));
    // Fill only active admission slots; real quota queries and capacity lock run.
    sqlx::query("INSERT INTO tv_authorization_requests(id,create_id,server_id,device,fingerprint,request_digest,poll_hash,code_nonce,code_hash,state,created_at,expires_at,retained_until,next_poll_at) SELECT gen_random_uuid(),gen_random_uuid(),server_id,device,fingerprint,request_digest,poll_hash,code_nonce,gen_random_uuid()::text,'pending',created_at,expires_at,retained_until,next_poll_at FROM tv_authorization_requests CROSS JOIN generate_series(1,1023) WHERE id=$1").bind(c.status.challenge_id).execute(&pool).await?;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM auth_refresh_tokens")
            .fetch_one(&pool)
            .await?;
    assert_eq!(count, 0);
    assert!(matches!(
        create(&s)
            .await
            .err()
            .expect("capacity rejection")
            .downcast_ref::<TvAuthError>(),
        Some(TvAuthError::Limited(300))
    ));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn approved_tv_reclaims_its_revoked_name_with_a_fresh_registration(
    pool: PgPool,
) -> Result<()> {
    let (service, crypto) = service(pool.clone())?;
    let actor = owner(&pool, &crypto).await?;
    let id = Uuid::now_v7();
    let key = SigningKey::from_bytes(&[9; 32]);
    let original = sign_in_as(&service, actor, key.clone(), id, "1").await?;
    service
        .change_device_access(
            actor.user_id,
            actor.session_id,
            original,
            DeviceAccessChange::Revoke,
        )
        .await?;
    let returned = sign_in_as(&service, actor, key, id, "2").await?;
    assert_ne!(original, returned);
    let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT id, device_name, status::text FROM auth_device_sessions WHERE user_id=$1"
    ).bind(actor.user_id).fetch_all(&pool).await?;
    assert_eq!(
        rows,
        vec![(returned, "Fixture TV".into(), "pending".into())]
    );
    Ok(())
}
