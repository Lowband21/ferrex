//! A real server with an isolated issuer. Discovery, key retrieval, signing,
//! PKCE, callback cookies and code exchange all use the production paths.
use super::*;
use axum::{
    Form, Json,
    extract::State,
    http::HeaderMap,
    routing::{get as serve_get, post},
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64},
};
use chrono::Utc;
use ferrex_console::browser;
use reqwest::{
    Client, Response, Url,
    header::{COOKIE, LOCATION, SET_COOKIE},
};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

struct Issuer {
    method: &'static str,
    origin: String,
    key: EcdsaKeyPair,
    codes: Mutex<HashMap<String, Authorization>>,
}

struct Authorization {
    challenge: String,
    redirect: String,
    claims: Value,
    bad_signature: bool,
}

#[derive(Clone, Copy, Default)]
enum Fault {
    #[default]
    None,
    Nonce,
    Expiry,
    Signature,
    Audience,
    Issuer,
    AuthorizedParty,
}

impl Issuer {
    async fn start(method: &'static str) -> Result<Arc<Self>> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let origin = format!("http://{}", listener.local_addr()?);
        let algorithm = &ECDSA_P256_SHA256_FIXED_SIGNING;
        let rng = SystemRandom::new();
        let key = EcdsaKeyPair::generate_pkcs8(algorithm, &rng).unwrap();
        let key =
            EcdsaKeyPair::from_pkcs8(algorithm, key.as_ref(), &rng).unwrap();
        let state = Arc::new(Self {
            origin,
            key,
            method,
            codes: Mutex::default(),
        });
        let app = Router::new()
            .route("/.well-known/openid-configuration", serve_get(discovery))
            .route("/keys", serve_get(keys))
            .route("/token", post(exchange))
            .with_state(state.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Ok(state)
    }

    async fn server(
        &self,
        site: &Installed,
        create: bool,
        all: bool,
    ) -> Result<Running> {
        site.start_with(|command, url| {
            command
                .env("FERREX_OIDC_ISSUER", &self.origin)
                .env("FERREX_OIDC_CLIENT_ID", "ferrex")
                .env("FERREX_OIDC_PUBLIC_URL", url)
                .env("FERREX_OIDC_AUTO_CREATE", create.to_string())
                .env("FERREX_OIDC_ALL_LIBRARIES", all.to_string());
            if self.method != "none" {
                command.env("FERREX_OIDC_CLIENT_SECRET", "test-secret");
            }
        })
        .await
    }

    async fn begin(
        &self,
        server: &Running,
        path: &str,
        token: Option<&str>,
        subject: &str,
        fault: Fault,
    ) -> Result<Visit> {
        let client = client()?;
        let url = format!("{}{path}", server.url);
        let player = path == browser::OIDC_PLAYER;
        let start = if player {
            client.get(url)
        } else {
            client.post(url).header(browser::OURS, "1")
        };
        let start = if let Some(token) = token {
            start.bearer_auth(token)
        } else {
            start
        };
        let response = start.send().await?.error_for_status()?;
        let cookie = cookies(&response);
        assert!(cookie.starts_with("ferrex_oidc="));
        assert!(!cookie.contains("test-secret"));
        let address = if player {
            response.headers()[LOCATION].to_str()?.to_owned()
        } else {
            response.json::<Value>().await?["data"]["url"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert!(!address.contains("test-secret"));
        let url = Url::parse(&address)?;
        assert_eq!(url.origin().ascii_serialization(), self.origin);
        assert_eq!(url.path(), "/authorize");
        let params: HashMap<String, String> =
            url.query_pairs().into_owned().collect();
        let redirect = format!("{}{}", server.url, browser::OIDC_CALLBACK);
        assert_eq!(params["redirect_uri"], redirect);
        assert_eq!(params["response_type"], "code");
        assert_eq!(params["client_id"], "ferrex");
        assert_eq!(params["code_challenge_method"], "S256");
        assert!(params["scope"].split(' ').any(|part| part == "openid"));
        if path == browser::OIDC_LINK {
            assert_eq!(params["prompt"], "select_account");
        }
        let now = Utc::now().timestamp();
        let mut claims = json!({
            "iss": self.origin, "sub": subject, "aud": "ferrex", "iat": now, "exp": now + 300,
            "nonce": params["nonce"], "preferred_username": "anna", "email": "anna@example.org",
            "email_verified": true, "groups": ["admin"], "roles": ["admin"],
        });
        match fault {
            Fault::None | Fault::Signature => (),
            Fault::Nonce => claims["nonce"] = json!("incorrect"),
            Fault::Expiry => claims["exp"] = json!(now - 300),
            Fault::Audience => claims["aud"] = json!("another-app"),
            Fault::Issuer => claims["iss"] = json!("https://other.example/"),
            Fault::AuthorizedParty => claims["azp"] = json!("another-app"),
        }
        let code = Uuid::new_v4().to_string();
        self.codes.lock().unwrap().insert(
            code.clone(),
            Authorization {
                redirect: redirect.clone(),
                challenge: params["code_challenge"].clone(),
                claims,
                bad_signature: matches!(fault, Fault::Signature),
            },
        );
        let mut callback = Url::parse(&redirect)?;
        callback
            .query_pairs_mut()
            .append_pair("state", &params["state"])
            .append_pair("code", &code)
            .append_pair("iss", &self.origin);
        Ok(Visit { cookie, callback })
    }
}

fn client() -> Result<Client> {
    Ok(Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()?)
}

fn cookies(response: &Response) -> String {
    response
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .map(|h| h.to_str().unwrap().split(';').next().unwrap())
        .collect::<Vec<_>>()
        .join("; ")
}

struct Visit {
    cookie: String,
    callback: Url,
}
impl Visit {
    async fn finish(&self) -> Result<Response> {
        Ok(client()?
            .get(self.callback.clone())
            .header(COOKIE, &self.cookie)
            .send()
            .await?)
    }
    async fn player_code(&self) -> Result<String> {
        let response = self.finish().await?;
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert!(!cookies(&response).contains("ferrex_session"));
        let html = response.text().await?;
        let code = html
            .split_once("<code>")
            .unwrap()
            .1
            .split_once("</code>")
            .unwrap()
            .0;
        assert_eq!(code.replace('-', "").len(), 20);
        Ok(code.to_owned())
    }
}

async fn discovery(State(id): State<Arc<Issuer>>) -> Json<Value> {
    Json(json!({
        "issuer": id.origin, "authorization_endpoint": format!("{}/authorize",id.origin),
        "token_endpoint": format!("{}/token",id.origin), "jwks_uri": format!("{}/keys",id.origin),
        "token_endpoint_auth_methods_supported":[id.method],
        "response_types_supported":["code"], "subject_types_supported":["public"],
        "id_token_signing_alg_values_supported":["ES256"], "code_challenge_methods_supported":["S256"],
    }))
}

async fn keys(State(id): State<Arc<Issuer>>) -> Json<Value> {
    let public = id.key.public_key().as_ref();
    Json(
        json!({"keys": [{"kid":"test", "use":"sig", "kty":"EC", "crv":"P-256", "alg":"ES256",
        "x": B64.encode(&public[1..33]), "y": B64.encode(&public[33..])}]}),
    )
}

async fn exchange(
    State(id): State<Arc<Issuer>>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Json<Value> {
    match id.method {
        "client_secret_basic" => {
            assert_eq!(
                headers["authorization"],
                format!("Basic {}", STANDARD.encode("ferrex:test-secret"))
            );
            assert!(!form.contains_key("client_secret"));
        }
        method => {
            assert!(!headers.contains_key("authorization"));
            assert_eq!(form["client_id"], "ferrex");
            if method == "client_secret_post" {
                assert_eq!(form["client_secret"], "test-secret");
            } else {
                assert!(!form.contains_key("client_secret"));
            }
        }
    }
    assert_eq!(form["grant_type"], "authorization_code");
    let auth = id.codes.lock().unwrap().remove(&form["code"]).unwrap();
    assert_eq!(form["redirect_uri"], auth.redirect);
    assert_eq!(
        B64.encode(Sha256::digest(form["code_verifier"].as_bytes())),
        auth.challenge
    );
    let header = B64.encode(br#"{"alg":"ES256","kid":"test","typ":"JWT"}"#);
    let claims = B64.encode(serde_json::to_vec(&auth.claims).unwrap());
    let body = format!("{header}.{claims}");
    let mut signature = id
        .key
        .sign(&SystemRandom::new(), body.as_bytes())
        .unwrap()
        .as_ref()
        .to_vec();
    if auth.bad_signature {
        signature[0] ^= 1;
    }
    let token = format!("{}.{}", body, B64.encode(signature));
    Json(
        json!({"access_token":"not-a-ferrex-credential", "token_type":"Bearer", "id_token":token}),
    )
}

async fn provision(pool: &PgPool) -> Result<(Installed, TempDir, Uuid)> {
    let (server, state, work) = api(pool).await?;
    let (admin, _) =
        common::create_test_account(&server, &state, "anna").await?;
    make_admin(pool, admin).await?;
    Ok((Installed::new(pool, work.path())?, work, admin))
}

async fn account(pool: &PgPool, sub: &str) -> Result<Uuid> {
    Ok(sqlx::query_scalar(
        "SELECT user_id FROM user_credentials WHERE oidc_subject = $1",
    )
    .bind(sub)
    .fetch_one(pool)
    .await?)
}

async fn visible(pool: &PgPool, user: Uuid) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar("SELECT ferrex.content_library_ids($1)")
        .bind(user)
        .fetch_one(pool)
        .await?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_verified_subject_can_only_create_a_viewer_with_the_selected_library_policy(
    pool: PgPool,
) -> Result<()> {
    let (installed, work, anna) = provision(&pool).await?;
    let films = library(&pool, "Films", &work.path().join("films")).await?;
    sqlx::query(
        "INSERT INTO libraries (name,library_type,paths,private_owner_id)
        VALUES ('Home','personal_videos',ARRAY[$1],$2)",
    )
    .bind(
        work.path()
            .join("home_movies")
            .to_string_lossy()
            .to_string(),
    )
    .bind(anna)
    .execute(&pool)
    .await?;
    let id = Issuer::start("client_secret_basic").await?;
    let server = id.server(&installed, true, false).await?;
    let client = client()?;
    let setup = get(&server.url, v1::setup::STATUS, "").await?;
    assert_eq!(
        setup["data"]["oidc_player_url"],
        format!("{}{}", server.url, browser::OIDC_PLAYER)
    );
    let login =
        |fault| id.begin(&server, browser::OIDC_LOGIN, None, "one", fault);
    for fault in [
        Fault::Signature,
        Fault::Nonce,
        Fault::Audience,
        Fault::Issuer,
        Fault::Expiry,
        Fault::AuthorizedParty,
    ] {
        let attempt = login(fault).await?;
        assert_eq!(attempt.finish().await?.status(), 401);
        assert_eq!(attempt.finish().await?.status(), 401);
    }
    assert_eq!(count(&pool, "users").await?, 1);
    let visit = login(Fault::None).await?;
    assert_eq!(
        client.get(visit.callback.clone()).send().await?.status(),
        401
    );
    let response = visit.finish().await?;
    assert_eq!(response.status(), 303);
    assert_eq!(response.headers()[LOCATION], "/");
    let cookie = cookies(&response);
    assert!(cookie.contains("ferrex_session="));
    assert!(!cookie.contains("not-a-ferrex-credential"));
    assert_eq!(visit.finish().await?.status(), 401);
    let first = account(&pool, "one").await?;
    assert_ne!(first, anna);
    let roles: Vec<String> = sqlx::query_scalar(
        "SELECT r.name FROM roles r JOIN user_roles ur
        ON ur.role_id = r.id WHERE ur.user_id = $1",
    )
    .bind(first)
    .fetch_all(&pool)
    .await?;
    assert_eq!(roles, ["user"]);
    assert!(visible(&pool, first).await?.is_empty());
    let security = client
        .get(format!("{}{}", server.url, browser::SECURITY))
        .header(COOKIE, &cookie)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(security["data"]["account"]["has_password"], false);
    assert_eq!(security["data"]["account"]["linked_issuer"], id.origin);
    drop(server);

    // Changing the default never broadens an already provisioned account.
    let server = id.server(&installed, true, true).await?;
    let visit = id
        .begin(&server, browser::OIDC_LOGIN, None, "one", Fault::None)
        .await?;
    assert_eq!(visit.finish().await?.status(), 303);
    assert!(visible(&pool, first).await?.is_empty());
    let visit = id
        .begin(&server, browser::OIDC_PLAYER, None, "two", Fault::None)
        .await?;
    let code = visit.player_code().await?;
    let second = account(&pool, "two").await?;
    assert_eq!(visible(&pool, second).await?, [films]);
    let device = |code: &str, expected: Option<Uuid>| {
        client.post(format!("{}{}",server.url,v1::auth::device::LOGIN))
        .json(&json!({"oidc_code":code,"remember_device":false,"expected_user_id":expected,
            "device_info":{"device_id":Uuid::new_v4(),"platform":"android","device_name":"Test","app_version":"1"}}))
    };
    let response = device(&code, None)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(response["data"]["user_id"], json!(second));
    assert_eq!(device(&code, None).send().await?.status(), 401);
    // When remembering the current account, don't give a different
    // provider account trust on the selected device.
    let player =
        || id.begin(&server, browser::OIDC_PLAYER, None, "two", Fault::None);
    let wrong = player().await?.player_code().await?;
    assert_eq!(device(&wrong, Some(first)).send().await?.status(), 401);
    assert_eq!(device(&wrong, Some(second)).send().await?.status(), 401);

    let earlier = player().await?.player_code().await?;
    let logout = client
        .post(format!("{}/api/v1/auth/logout-everywhere", server.url))
        .bearer_auth(response["data"]["access_token"].as_str().unwrap())
        .send()
        .await?;
    assert_eq!(logout.status(), 204);
    assert_eq!(device(&earlier, Some(second)).send().await?.status(), 401);
    let fresh = player().await?.player_code().await?;
    device(&fresh, Some(second))
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(count(&pool, "users").await?, 3);
    sqlx::query("UPDATE users SET is_active=false WHERE id=$1")
        .bind(first)
        .execute(&pool)
        .await?;
    let visit = id
        .begin(&server, browser::OIDC_LOGIN, None, "one", Fault::None)
        .await?;
    assert!(visit.finish().await?.status().is_client_error());
    assert_eq!(count(&pool, "users").await?, 3);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn linking_needs_the_original_session_and_password_and_only_local_sign_in_asks_for_totp(
    pool: PgPool,
) -> Result<()> {
    use totp_rs::{Algorithm, TOTP};
    let (installed, _work, anna) = provision(&pool).await?;
    let id = Issuer::start("client_secret_post").await?;
    let server = id.server(&installed, false, true).await?;
    let client = client()?;
    let token = sign_in(&server.url, "anna").await?;
    let start = |path| format!("{}{path}", server.url);
    // A matching display name, verified mail and even administrator claims
    // never cause an implicit link. Neither does the library switch.
    let unknown = id
        .begin(&server, browser::OIDC_LOGIN, None, "one", Fault::None)
        .await?;
    assert_eq!(unknown.finish().await?.status(), 403);
    assert_eq!(count(&pool, "users").await?, 1);
    assert_eq!(
        client
            .post(start(browser::OIDC_LOGIN))
            .send()
            .await?
            .status(),
        403
    );
    let link = id
        .begin(
            &server,
            browser::OIDC_LINK,
            Some(&token),
            "one",
            Fault::None,
        )
        .await?;
    let pending = link.finish().await?;
    assert_eq!(pending.status(), 303);
    assert_eq!(pending.headers()[LOCATION], "/#security");
    let cookie = cookies(&pending);
    let confirm = |auth: &str| {
        client
            .post(start(browser::SECURITY))
            .bearer_auth(auth)
            .header(COOKIE, &cookie)
            .json(&json!({"action":"link","password":"Password#123"}))
    };
    let other = sign_in(&server.url, "anna").await?;
    let wrong = client
        .get(start(browser::SECURITY))
        .bearer_auth(&other)
        .header(COOKIE, &cookie)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert!(wrong["data"]["pending_link"].is_null());
    let right = client
        .get(start(browser::SECURITY))
        .bearer_auth(&token)
        .header(COOKIE, &cookie)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(right["data"]["pending_link"], "anna");
    confirm(&token).send().await?.error_for_status()?;
    assert!(confirm(&token).send().await?.status().is_client_error());
    assert_eq!(account(&pool, "one").await?, anna);
    let early = id
        .begin(&server, browser::OIDC_PLAYER, None, "one", Fault::None)
        .await?
        .player_code()
        .await?;

    let setup = client
        .post(start(browser::ENROLL))
        .bearer_auth(&token)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    let seed = setup["data"]["secret"].as_str().unwrap();
    let totp = TOTP::new_unchecked(
        Algorithm::SHA1,
        6,
        1,
        30,
        data_encoding::BASE32_NOPAD.decode(seed.as_bytes())?,
    );
    let change = json!({
        "action":"enable", "password":"Password#123", "ticket":setup["data"]["ticket"],
        "two_factor_code":totp.generate(Utc::now().timestamp() as u64),
    });
    let enabled = client
        .post(start(browser::SECURITY))
        .bearer_auth(&token)
        .json(&change)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    let recovery = enabled["data"]["recovery_codes"][0].as_str().unwrap();
    let local = || {
        client
            .post(start(v1::auth::LOGIN))
            .json(&json!({"username":"anna","password":"Password#123"}))
    };
    assert_eq!(local().send().await?.status(), 428);
    let stale = client.post(start(v1::auth::device::LOGIN)).json(&json!({"oidc_code":early,"remember_device":false,
        "device_info":{"device_id":Uuid::new_v4(),"device_name":"Stale","platform":"android","app_version":"1"}}));
    assert_eq!(stale.send().await?.status(), 401);
    let visit = id
        .begin(&server, browser::OIDC_LOGIN, None, "one", Fault::None)
        .await?;
    let response = visit.finish().await?;
    assert_eq!(response.status(), 303);
    let session = cookies(&response);
    let status = || {
        client
            .get(start(browser::SECURITY))
            .header(COOKIE, &session)
    };
    let profile = status()
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(profile["data"]["account"]["recovery_codes_left"], 10);
    assert_eq!(profile["data"]["account"]["two_factor"], true);
    // A federated session alone cannot remove the local authenticator.
    let disable = client
        .post(start(browser::SECURITY))
        .header(COOKIE, &session)
        .header(browser::OURS, "1")
        .json(&json!({"action":"disable","password":"Password#123"}));
    assert_eq!(disable.send().await?.status(), 428);
    let people = installed.folder.join(PEOPLE);
    soon(&people, |file| {
        file["accounts"][0]["credentials"]["recovery_hashes"]
            .as_array()
            .is_some_and(|v| v.len() == 10)
    })
    .await?;
    let saved = fs::read_to_string(&people)?;
    assert!(!saved.contains(seed) && !saved.contains(recovery));
    assert!(!saved.contains("test-secret"));
    let log = fs::read_to_string(&server.log)?;
    assert!(!log.contains(visit.callback.query().unwrap()));
    assert!(
        !log.contains(seed)
            && !log.contains(recovery)
            && !log.contains("test-secret")
    );
    let password_login = |code: &str| {
        client.post(start(v1::auth::LOGIN))
        .json(&json!({"username":"anna", "password":"Password#123", "two_factor_code": code}))
    };
    password_login(recovery).send().await?.error_for_status()?;
    soon(&people, |file| {
        file["accounts"][0]["credentials"]["recovery_hashes"]
            .as_array()
            .is_some_and(|v| v.len() == 9)
    })
    .await?;
    drop(server);

    // The same local factor and link are required if the isolated database
    // is rebuilt from the server folder. Used codes must stay used.
    let pool = delete_database(&pool).await?;
    let server = id.server(&installed, false, false).await?;
    let start = |path| format!("{}{path}", server.url);
    let local = || {
        client
            .post(start(v1::auth::LOGIN))
            .json(&json!({"username":"anna","password":"Password#123"}))
    };
    assert_eq!(local().send().await?.status(), 428);
    let login = |code: &str| {
        client.post(start(v1::auth::LOGIN))
        .json(&json!({"username":"anna", "password":"Password#123", "two_factor_code": code}))
    };
    assert_eq!(login(recovery).send().await?.status(), 401);
    login(&totp.generate(Utc::now().timestamp() as u64 + 30))
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(account(&pool, "one").await?, anna);
    let visit = id
        .begin(&server, browser::OIDC_LOGIN, None, "one", Fault::None)
        .await?;
    let response = visit.finish().await?;
    assert_eq!(response.status(), 303);
    let session = cookies(&response);
    let status = || {
        client
            .get(start(browser::SECURITY))
            .header(COOKIE, &session)
    };
    status().send().await?.error_for_status()?;
    let answer = installed.command().args(["reset-2fa", "anna"]).output()?;
    assert!(
        answer.status.success(),
        "{}",
        String::from_utf8_lossy(&answer.stderr)
    );
    assert!(!String::from_utf8_lossy(&answer.stdout).contains(seed));
    assert_eq!(status().send().await?.status(), 401);
    local().send().await?.error_for_status()?;
    let audit: (i64, bool) = sqlx::query_as("SELECT count(*),bool_and(actor_id IS NULL AND actor_name = 'The command line')
        FROM server_changes WHERE action='user.totp_reset' AND target_id = $1")
        .bind(anna.to_string()).fetch_one(&pool).await?;
    assert_eq!(audit, (1, true));
    soon(&people, |file| {
        file["accounts"][0]["credentials"]["totp_secret"].is_null()
    })
    .await?;
    assert_eq!(account(&pool, "one").await?, anna);
    let token = sign_in(&server.url, "anna").await?;
    client
        .post(start(browser::SECURITY))
        .bearer_auth(&token)
        .json(&json!({"action":"unlink","password":"Password#123"}))
        .send()
        .await?
        .error_for_status()?;
    let visit = id
        .begin(&server, browser::OIDC_LOGIN, None, "one", Fault::None)
        .await?;
    assert_eq!(visit.finish().await?.status(), 403);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn provisioning_needs_a_local_admin_and_serializes_first_visits(
    pool: PgPool,
) -> Result<()> {
    let (local, state, work) = api(&pool).await?;
    let installed = Installed::new(&pool, work.path())?;
    let id = Issuer::start("none").await?;
    let server = id.server(&installed, true, true).await?;
    let setup = get(&server.url, v1::setup::STATUS, "").await?;
    assert_eq!(setup["data"]["needs_setup"], true);
    assert!(setup["data"]["oidc_player_url"].is_null());
    let begin =
        || id.begin(&server, browser::OIDC_LOGIN, None, "one", Fault::None);
    let first = begin().await?;
    assert_eq!(first.finish().await?.status(), 403);
    assert_eq!(count(&pool, "users").await?, 0);
    let (admin, _) =
        common::create_test_account(&local, &state, "anna").await?;
    make_admin(&pool, admin).await?;
    let left = begin().await?;
    let right = begin().await?;
    let (left, right) = tokio::try_join!(left.finish(), right.finish())?;
    assert_eq!(left.status(), 303);
    assert_eq!(right.status(), 303);
    assert_eq!(count(&pool, "users").await?, 2);
    let federated = account(&pool, "one").await?;
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM server_changes WHERE action='user.oidc_create' AND target_id=$1")
        .bind(federated.to_string()).fetch_one(&pool).await?;
    assert_eq!(events, 1);
    drop(server);

    // A second issuer can use the same subject string for someone else.
    let other = Issuer::start("none").await?;
    let server = other.server(&installed, false, false).await?;
    let visit = other
        .begin(&server, browser::OIDC_LOGIN, None, "one", Fault::None)
        .await?;
    assert_eq!(visit.finish().await?.status(), 403);
    assert_eq!(count(&pool, "users").await?, 2);
    Ok(())
}
