use crate::handlers::users::map_auth_facade_error;
use axum::{
    Extension, Json,
    body::Bytes,
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use chrono::{Duration, Utc};
use ferrex_core::{
    api::types::ApiResponse,
    database::repositories::people::note_sign_in,
    domain::{
        server_changes::Author,
        users::{
            auth::domain::{
                services::{AuthenticationError, SignIn, TokenBundle},
                value_objects::SessionScope as CoreSessionScope,
            },
            user::{AuthError, AuthToken, LoginRequest, User},
        },
    },
};
use ferrex_flatbuffers::conversions::auth as fb_auth;
use serde::Deserialize;
use std::net::SocketAddr;
use tracing::warn;

#[derive(Debug, Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

use crate::infra::{
    app_state::AppState,
    author::author_at,
    content_negotiation::{AcceptedFormat, json_or_flatbuffers},
    errors::{AppError, AppResult},
    fb_request_parsing::parse_json_or_flatbuffers,
};

/// Public self-registration is closed. A configured provider can create
/// viewers only through its verified callback when provisioning is enabled.
pub async fn register() -> AppResult<Json<ApiResponse<AuthToken>>> {
    Err(AppError::forbidden(
        "Accounts must be created by a server administrator",
    ))
}

/// The other end of the connection that a request came over.
pub(super) type Peer = Option<Extension<ConnectInfo<SocketAddr>>>;

/// Who sends this and from where. Nobody is signed in yet.
pub(super) fn whoever(
    state: &AppState,
    headers: &HeaderMap,
    peer: Peer,
) -> Author {
    let peer = peer.map(|Extension(ConnectInfo(peer))| peer.ip());
    author_at(state, headers, peer)
}

/// Notes who signed in or goes on, so that people recognise it among those
/// who are signed in. A device has a name of its own.
pub(super) async fn noted(
    state: &AppState,
    from: &Author,
    tokens: TokenBundle,
) -> TokenBundle {
    if tokens.device_session_id.is_none() {
        let pool = state.postgres();
        let pool = pool.pool();
        let (session, agent) =
            (tokens.session_record_id, from.agent.as_deref());
        let noted = note_sign_in(pool, session, from.address, agent).await;
        // Whoever knows the password gets in all the same.
        if let Err(error) = noted {
            warn!(%error, "it is not noted where somebody signed in from");
        }
    }
    tokens
}

pub async fn login(
    State(state): State<AppState>,
    AcceptedFormat(response_format): AcceptedFormat,
    peer: Peer,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Response> {
    #[derive(Deserialize)]
    struct Credentials {
        #[serde(flatten)]
        login: LoginRequest,
        two_factor_code: Option<String>,
    }
    let request: Credentials =
        parse_json_or_flatbuffers(&headers, body, |bytes| {
            fb_auth::parse_login_request(bytes).map(|request| Credentials {
                login: LoginRequest {
                    username: request.username,
                    password: request.password,
                    device_name: request.device_name,
                },
                two_factor_code: headers
                    .get("x-ferrex-otp")
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned),
            })
        })?;

    let from = whoever(&state, &headers, peer);
    let tokens = enter(
        &state,
        &from,
        &request.login.username,
        &request.login.password,
        request.two_factor_code.as_deref(),
    )
    .await?;
    let auth_token = bundle_to_auth_token(tokens);

    Ok(json_or_flatbuffers(
        response_format,
        ApiResponse::success(auth_token.clone()),
        || fb_auth::serialize_auth_token(&auth_token_to_fb(&auth_token)),
    ))
}

/// Signs in with a password.
pub(super) async fn enter(
    state: &AppState,
    from: &Author,
    username: &str,
    password: &str,
    code: Option<&str>,
) -> AppResult<TokenBundle> {
    let auth = state.auth_service();
    let tokens = auth
        .sign_in(SignIn::Password {
            username,
            password,
            code,
        })
        .await;
    Ok(noted(state, from, tokens.map_err(map_auth_error)?).await)
}

pub async fn refresh(
    State(state): State<AppState>,
    AcceptedFormat(response_format): AcceptedFormat,
    peer: Peer,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Response> {
    let from = whoever(&state, &headers, peer);
    let request: RefreshRequest =
        parse_json_or_flatbuffers(&headers, body, |bytes| {
            fb_auth::parse_refresh_request(bytes).map(|request| {
                RefreshRequest {
                    refresh_token: request.refresh_token,
                }
            })
        })?;

    let tokens = go_on(&state, &from, &request.refresh_token).await?;
    let auth_token = bundle_to_auth_token(tokens);

    Ok(json_or_flatbuffers(
        response_format,
        ApiResponse::success(auth_token.clone()),
        || fb_auth::serialize_auth_token(&auth_token_to_fb(&auth_token)),
    ))
}

/// Goes on with a sign-in whose token has run out.
pub(super) async fn go_on(
    state: &AppState,
    from: &Author,
    refresh_token: &str,
) -> AppResult<TokenBundle> {
    let security_settings = state
        .unit_of_work()
        .security_settings
        .get_settings()
        .await
        .map_err(|e| {
            AppError::internal_logged("Failed to load security settings", e)
        })?;
    let trust_policy = &security_settings.device_trust_policy;
    let tokens = state
        .auth_service()
        .refresh_session_with_policy(
            refresh_token,
            trust_policy.pin_max_attempts,
            Duration::minutes(i64::from(trust_policy.pin_lockout_minutes)),
            Duration::days(i64::from(trust_policy.trust_duration_days)),
        )
        .await
        .map_err(map_auth_error)?;
    Ok(noted(state, from, tokens).await)
}

pub async fn logout(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(auth): Extension<super::middleware::ValidatedAuthSessionContext>,
) -> Result<StatusCode, AppError> {
    state
        .auth_facade()
        .logout_device(user.id, auth.session_id)
        .await
        .map_err(map_auth_facade_error)?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn logout_everywhere(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Result<StatusCode, AppError> {
    state
        .auth_facade()
        .revoke_all_user_sessions(user.id)
        .await
        .map_err(map_auth_facade_error)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn get_current_user(
    AcceptedFormat(response_format): AcceptedFormat,
    Extension(user): Extension<User>,
) -> AppResult<Response> {
    Ok(json_or_flatbuffers(
        response_format,
        ApiResponse::success(user.clone()),
        || fb_auth::serialize_user_profile(&user_to_fb_profile(&user)),
    ))
}

fn auth_token_to_fb(token: &AuthToken) -> fb_auth::AuthToken<'_> {
    fb_auth::AuthToken {
        access_token: &token.access_token,
        refresh_token: &token.refresh_token,
        expires_in: token.expires_in,
        session_id: token.session_id,
        device_session_id: token.device_session_id,
        user_id: token.user_id,
        scope: session_scope_to_fb(token.scope),
    }
}

fn user_to_fb_profile(user: &User) -> fb_auth::UserProfile<'_> {
    fb_auth::UserProfile {
        id: user.id,
        username: &user.username,
        display_name: &user.display_name,
        avatar_url: user.avatar_url.as_deref(),
        email: user.email.as_deref(),
        created_at: user.created_at,
        updated_at: user.updated_at,
        last_login: user.last_login,
        is_active: user.is_active,
    }
}

fn session_scope_to_fb(scope: CoreSessionScope) -> fb_auth::SessionScope {
    match scope {
        CoreSessionScope::Full => fb_auth::SessionScope::Full,
        CoreSessionScope::Playback => fb_auth::SessionScope::Playback,
    }
}

fn bundle_to_auth_token(bundle: TokenBundle) -> AuthToken {
    let expires_in = bundle
        .session_token
        .expires_at()
        .signed_duration_since(Utc::now())
        .num_seconds()
        .max(0) as u32;

    AuthToken {
        access_token: bundle.session_token.as_str().to_string(),
        refresh_token: bundle.refresh_token.as_str().to_string(),
        expires_in,
        session_id: Some(bundle.session_record_id),
        device_session_id: bundle.device_session_id,
        user_id: Some(bundle.user_id),
        scope: bundle.scope,
    }
}

pub(super) fn map_auth_error(err: AuthenticationError) -> AppError {
    match err {
        AuthenticationError::SecondFactorRequired => AppError::new(
            axum::http::StatusCode::PRECONDITION_REQUIRED,
            "Enter an authenticator or recovery code",
        ),
        AuthenticationError::InvalidCredentials
        | AuthenticationError::InvalidPin => {
            AppError::unauthorized(AuthError::InvalidCredentials.to_string())
        }
        AuthenticationError::TooManyFailedAttempts => AppError::rate_limited(
            "Too many failed authentication attempts".to_string(),
        ),
        AuthenticationError::SessionExpired => {
            AppError::unauthorized(AuthError::TokenInvalid.to_string())
        }
        AuthenticationError::DeviceNotFound
        | AuthenticationError::DeviceNotTrusted => AppError::forbidden(
            "Device not eligible for authentication".to_string(),
        ),
        AuthenticationError::UserNotFound => {
            AppError::not_found("User not found".to_string())
        }
        AuthenticationError::DatabaseError(e) => {
            AppError::internal_logged("Authentication failed", e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_errors_do_not_expose_driver_text() {
        let mapped = map_auth_error(AuthenticationError::DatabaseError(
            anyhow::anyhow!(
                "pool timed out while waiting for an open connection"
            ),
        ));
        assert_eq!(mapped.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(mapped.message, "Authentication failed");
    }
}
