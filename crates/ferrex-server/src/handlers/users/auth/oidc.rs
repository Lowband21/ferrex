//! One provider per server. Generate and consume all redirect state here.
//! Players never see an ID token, a provider secret or a browser session.
//! Each browser gets a separate random binding cookie in addition to state.
mod config;
mod protocol;

use self::{config::Provider, protocol::Authorization};
use super::{
    browser::{self as cookies, Https, is_over},
    handlers::{Peer, map_auth_error, noted, whoever},
    middleware::ValidatedAuthSessionContext,
    security,
};
use crate::{
    handlers::users::UserService,
    infra::{
        app_state::AppState,
        errors::{AppError, AppResult},
    },
};
use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header::SET_COOKIE},
    middleware,
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ferrex_console::browser;
use ferrex_core::{
    api::types::ApiResponse,
    domain::users::{
        auth::domain::services::{OpenIdGrant, SecurityActor, SignIn},
        user::User,
        user_management::UserAdminError,
    },
};
use rand::{TryRngCore, rngs::OsRng};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const FLOW_TIME: Duration = Duration::from_secs(300);
const PLAYER_TIME: Duration = Duration::from_secs(120);
const LIMIT: usize = 256;

type Key = [u8; 32];
type Answer = AppResult<Response>;

/// Pending proofs belong to this server instance. Restarting drops them,
/// and a full table refuses new entries instead of evicting a live proof.
#[derive(Clone, Default)]
pub(crate) struct OpenId {
    provider: Option<Arc<Provider>>,
    flows: Arc<Mutex<HashMap<Key, (Instant, Flow)>>>,
}

enum Purpose {
    Login,
    Link(SecurityActor),
    Player,
}
enum Flow {
    Redirect(Purpose, Box<Authorization>),
    Link(SecurityActor, Identity),
    Player(OpenIdGrant),
}

pub(super) struct Identity {
    pub issuer: String,
    pub subject: String,
    name: Option<String>,
}

fn random() -> AppResult<String> {
    let mut bytes = [0u8; 32];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| AppError::internal("Cannot start sign-in"))?;
    Ok(data_encoding::HEXUPPER.encode(&bytes))
}

fn key(purpose: &str, binding: &str, state: &str) -> Key {
    let mut hash = Sha256::new();
    hash.update(purpose);
    hash.update([0]);
    hash.update(binding);
    hash.update([0]);
    hash.update(state);
    hash.finalize().into()
}

fn expired() -> AppError {
    AppError::unauthorized(
        "This sign-in expired or was already used. Start again",
    )
}

impl OpenId {
    pub(crate) fn from_environment() -> Self {
        match Provider::load(|key| std::env::var(key).ok()) {
            Ok(provider) => Self {
                provider: provider.map(Arc::new),
                ..Self::default()
            },
            Err(reason) => {
                tracing::warn!(
                    reason,
                    "OpenID Connect disabled by invalid configuration"
                );
                Self::default()
            }
        }
    }

    fn provider(&self) -> AppResult<&Provider> {
        self.provider.as_deref().ok_or_else(|| {
            AppError::not_found("OpenID Connect is not configured")
        })
    }

    pub(crate) fn player_url(&self) -> Option<String> {
        self.provider
            .as_ref()
            .map(|p| format!("{}{}", p.origin, browser::OIDC_PLAYER))
    }

    pub(super) fn info(&self) -> Option<Value> {
        self.provider.as_ref().map(|p| {
            json!({
                "name": p.name, "origin": p.origin, "issuer": p.issuer,
                "player_url": self.player_url(),
            })
        })
    }

    fn save(&self, key: Key, flow: Flow, duration: Duration) -> AppResult<()> {
        let mut flows = self.flows.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        flows.retain(|_, (until, _)| *until > now);
        if flows.len() >= LIMIT || flows.contains_key(&key) {
            return Err(AppError::rate_limited(
                "Too many sign-ins in progress. Try again soon",
            ));
        }
        flows.insert(key, (now + duration, flow));
        Ok(())
    }

    fn take(&self, key: Key) -> AppResult<Flow> {
        self.flows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key)
            .filter(|(until, _)| *until > Instant::now())
            .map(|(_, flow)| flow)
            .ok_or_else(expired)
    }

    fn binding(&self, headers: &HeaderMap) -> AppResult<String> {
        cookies::cookie(headers, self.provider()?.cookie_name())
            .filter(|s| {
                s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
            })
            .ok_or_else(expired)
    }

    pub(super) fn pending_link(
        &self,
        headers: &HeaderMap,
        actor: SecurityActor,
    ) -> Option<String> {
        let key = key("link", &self.binding(headers).ok()?, "");
        let flows = self.flows.lock().unwrap_or_else(|e| e.into_inner());
        let (until, Flow::Link(owner, identity)) = flows.get(&key)? else {
            return None;
        };
        if *until <= Instant::now() || *owner != actor {
            return None;
        }
        Some(
            identity
                .name
                .clone()
                .unwrap_or_else(|| identity.issuer.clone()),
        )
    }

    pub(super) fn take_link(
        &self,
        headers: &HeaderMap,
        actor: SecurityActor,
    ) -> AppResult<Identity> {
        let binding = self.binding(headers)?;
        match self.take(key("link", &binding, ""))? {
            Flow::Link(owner, identity) if owner == actor => Ok(identity),
            _ => Err(expired()),
        }
    }

    pub(super) fn redeem(&self, input: &str) -> AppResult<OpenIdGrant> {
        if input.len() > 40 {
            return Err(expired());
        }
        let code = input.replace([' ', '-'], "").to_ascii_uppercase();
        if code.len() != 20 || !code.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(expired());
        }
        match self.take(key("player", &code, ""))? {
            Flow::Player(grant) => Ok(grant),
            _ => Err(expired()),
        }
    }

    async fn start(&self, purpose: Purpose, https: bool) -> Answer {
        let provider = self.provider()?;
        if provider.https() != https {
            return Err(AppError::bad_request(
                "Open the configured public URL of this server first",
            ));
        }
        let player = matches!(purpose, Purpose::Player);
        let binding = random()?;
        let (auth, state, url) =
            protocol::begin(provider, matches!(purpose, Purpose::Link(_)))
                .await?;
        self.save(
            key("redirect", &binding, &state),
            Flow::Redirect(purpose, Box::new(auth)),
            FLOW_TIME,
        )?;
        let mut response = if player {
            Redirect::to(&url).into_response()
        } else {
            Json(ApiResponse::success(json!({"url": url}))).into_response()
        };
        set_cookie(&mut response, provider, &binding, FLOW_TIME.as_secs())?;
        Ok(response)
    }
}

fn set_cookie(
    response: &mut Response,
    provider: &Provider,
    binding: &str,
    seconds: u64,
) -> AppResult<()> {
    let value = HeaderValue::from_str(&provider.cookie(binding, seconds))
        .map_err(|_| AppError::internal("Cannot set sign-in cookie"))?;
    response.headers_mut().append(SET_COOKIE, value);
    Ok(())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(browser::PROVIDER, get(info))
        .route(browser::OIDC_LOGIN, post(login))
        .route(browser::OIDC_PLAYER, get(player))
        .route(browser::OIDC_CALLBACK, get(callback))
        .layer(middleware::from_fn(security::private))
}

async fn info(State(state): State<AppState>) -> Json<ApiResponse<Value>> {
    Json(ApiResponse::success(
        json!({ "provider": state.oidc.info() }),
    ))
}

async fn login(
    State(state): State<AppState>,
    https: Https,
    headers: HeaderMap,
) -> Answer {
    cookies::require_ours(&headers)?;
    state.oidc.start(Purpose::Login, is_over(https)).await
}

pub(super) async fn link(
    State(state): State<AppState>,
    https: Https,
    Extension(user): Extension<User>,
    Extension(session): Extension<ValidatedAuthSessionContext>,
    headers: HeaderMap,
) -> Answer {
    cookies::require_ours(&headers)?;
    let actor = security::actor(&user, session);
    let status = state
        .auth_service()
        .account_security(actor)
        .await
        .map_err(map_auth_error)?;
    if !status.has_password || status.linked_issuer.is_some() {
        return Err(AppError::conflict(
            "This account cannot add another sign-in",
        ));
    }
    state.oidc.start(Purpose::Link(actor), is_over(https)).await
}

async fn player(State(state): State<AppState>, https: Https) -> Answer {
    state.oidc.start(Purpose::Player, is_over(https)).await
}

#[derive(Deserialize)]
struct Callback {
    code: Option<String>,
    state: Option<String>,
    iss: Option<String>,
    error: Option<String>,
}

async fn callback(
    State(state): State<AppState>,
    https: Https,
    peer: Peer,
    headers: HeaderMap,
    Query(query): Query<Callback>,
) -> Response {
    match finish(&state, https, peer, &headers, query).await {
        Ok(response) => response,
        Err(err) => {
            // Never reflect values or error descriptions from a callback.
            let words = match err.status {
                StatusCode::FORBIDDEN => {
                    "This identity is not linked. Sign in with your Ferrex password and open Account security to link it."
                }
                StatusCode::BAD_GATEWAY => {
                    "The provider could not complete sign-in. Try again or use your Ferrex password."
                }
                _ => {
                    "Sign-in could not be completed. Start again in the same browser."
                }
            };
            page(err.status, words, "")
        }
    }
}

async fn finish(
    state: &AppState,
    https: Https,
    peer: Peer,
    headers: &HeaderMap,
    query: Callback,
) -> Answer {
    let oidc = &state.oidc;
    let provider = oidc.provider()?;
    if is_over(https) != provider.https() {
        return Err(expired());
    }
    let binding = oidc.binding(headers)?;
    let state_key = query.state.ok_or_else(expired)?;
    let Flow::Redirect(purpose, auth) =
        oidc.take(key("redirect", &binding, &state_key))?
    else {
        return Err(expired());
    };
    if query.error.is_some()
        || query.iss.is_some_and(|iss| iss != provider.issuer)
    {
        return Err(expired());
    }
    let code = query
        .code
        .filter(|s| !s.is_empty() && s.len() <= 4096)
        .ok_or_else(expired)?;
    let identity = protocol::verify(provider, *auth, code).await?;
    if let Purpose::Link(actor) = purpose {
        // Do not use ambient session cookies on the cross-site redirect.
        // The original full session and credentials must confirm the link.
        let link = random()?;
        oidc.save(
            key("link", &link, ""),
            Flow::Link(actor, identity),
            FLOW_TIME,
        )?;
        let mut response = Redirect::to("/#security").into_response();
        set_cookie(&mut response, provider, &link, FLOW_TIME.as_secs())?;
        return Ok(response);
    }
    let from = whoever(state, headers, peer);
    let grant = UserService::new(state)
        .by(from.clone())
        .admin()
        .open_id_account(
            &identity.issuer,
            &identity.subject,
            identity.name.as_deref(),
            provider.new_accounts.clone(),
        )
        .await
        .map_err(|err| match err {
            UserAdminError::PermissionDenied(_) => {
                AppError::forbidden("Account is not linked")
            }
            _ => AppError::internal("Could not resolve provider identity"),
        })?;
    let mut response = if matches!(purpose, Purpose::Player) {
        let value = random()?;
        let code = &value[..20];
        oidc.save(key("player", code, ""), Flow::Player(grant), PLAYER_TIME)?;
        let shown = format!(
            "{}-{}-{}-{}",
            &code[..5],
            &code[5..10],
            &code[10..15],
            &code[15..]
        );
        page(
            StatusCode::OK,
            "Enter this code in your Ferrex player within two minutes. Use it only on your own device. Never share it.",
            &shown,
        )
    } else {
        let tokens = state
            .auth_service()
            .sign_in(SignIn::OpenId(grant))
            .await
            .map_err(map_auth_error)?;
        let tokens = noted(state, &from, tokens).await;
        let cookies = cookies::signed_in(https, &tokens);
        (cookies, Redirect::to("/")).into_response()
    };
    set_cookie(&mut response, provider, "", 0)?;
    Ok(response)
}

/// Only fixed messages and server-generated hexadecimal codes go here.
/// Even a server without a packaged console can authorize a native player.
fn page(status: StatusCode, words: &'static str, code: &str) -> Response {
    const STYLE: &str = include_str!("oidc/sign-in.css");
    let title = if code.is_empty() {
        "Couldn’t sign in"
    } else {
        "Player sign-in code"
    };
    let body = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title} · Ferrex</title><style>{STYLE}</style></head>
<body><main><strong>Ferrex</strong><h1>{title}</h1><code>{code}</code><p>{words}</p>
<a href="/">Return to Ferrex</a></main></body></html>"#
    );
    let mut page = (status, Html(body)).into_response();
    // Permit just this stylesheet, with no script or remote resources.
    let digest = STANDARD.encode(Sha256::digest(STYLE.as_bytes()));
    let policy = format!(
        "default-src 'none'; style-src 'sha256-{digest}'; frame-ancestors 'none'; base-uri 'none'"
    );
    if let Ok(value) = HeaderValue::from_str(&policy) {
        page.headers_mut().insert("content-security-policy", value);
    }
    page
}
