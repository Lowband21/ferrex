//! Self-service account security. These routes sit behind the ordinary
//! full-session middleware, including its browser CSRF and PIN restrictions.
use super::{
    handlers::map_auth_error, middleware::ValidatedAuthSessionContext, oidc,
};
use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, HeaderValue},
    middleware::{self, Next},
    response::Response,
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ferrex_console::browser;
use ferrex_core::{
    api::types::ApiResponse,
    domain::{
        server_changes::Author,
        users::{
            auth::domain::services::{SecurityActor, SecurityChange},
            user::User,
        },
    },
};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(browser::SECURITY, get(status).post(change))
        .route(browser::ENROLL, post(enroll))
        .route(browser::OIDC_LINK, post(oidc::link))
        .layer(DefaultBodyLimit::max(8 * 1024))
        .layer(middleware::from_fn(private))
}

pub(super) async fn private(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    for (name, value) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-frame-options", "DENY"),
        ("x-content-type-options", "nosniff"),
        (
            "content-security-policy",
            "default-src 'none'; frame-ancestors 'none'; base-uri 'none'",
        ),
    ] {
        response
            .headers_mut()
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    }
    response
}

pub(super) fn actor(
    user: &User,
    session: ValidatedAuthSessionContext,
) -> SecurityActor {
    SecurityActor {
        account: user.id,
        session: session.session_id,
    }
}

type Answer = AppResult<Json<ApiResponse<Value>>>;

async fn status(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(session): Extension<ValidatedAuthSessionContext>,
    headers: HeaderMap,
) -> Answer {
    let actor = actor(&user, session);
    let status = state
        .auth_service()
        .account_security(actor)
        .await
        .map_err(map_auth_error)?;
    let pending = state.oidc.pending_link(&headers, actor);
    Ok(Json(ApiResponse::success(json!({
        "username": user.username, "account": status,
        "pending_link": pending, "provider": state.oidc.info(),
    }))))
}

async fn enroll(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(session): Extension<ValidatedAuthSessionContext>,
) -> Answer {
    let (secret, ticket) = state
        .auth_service()
        .start_authenticator(actor(&user, session))
        .await
        .map_err(map_auth_error)?;
    let label: String =
        url::form_urlencoded::byte_serialize(user.username.as_bytes())
            .collect();
    let uri = format!(
        "otpauth://totp/Ferrex:{label}?secret={secret}&issuer=Ferrex&algorithm=SHA1&digits=6&period=30"
    );
    // The seed never leaves the server for a QR rendering service.
    let qr = qrcode::QrCode::new(uri.as_bytes())
        .map_err(|_| AppError::internal("Cannot make enrollment code"))?;
    let svg = qr
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(240, 240)
        .build();
    Ok(Json(ApiResponse::success(json!({
        "secret": secret, "ticket": ticket, "otpauth_uri": uri,
        "qr": format!("data:image/svg+xml;base64,{}", STANDARD.encode(svg)),
    }))))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Enable,
    Disable,
    ReplaceCodes,
    Link,
    Unlink,
}

#[derive(Deserialize)]
struct RequestBody {
    action: Action,
    password: String,
    two_factor_code: Option<String>,
    ticket: Option<String>,
}

async fn change(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(session): Extension<ValidatedAuthSessionContext>,
    Extension(author): Extension<Author>,
    headers: HeaderMap,
    Json(request): Json<RequestBody>,
) -> Answer {
    let actor = actor(&user, session);
    let code = request.two_factor_code.as_deref();
    let identity;
    let change = match request.action {
        Action::Enable => SecurityChange::Enable {
            ticket: request
                .ticket
                .as_deref()
                .ok_or_else(|| AppError::bad_request("Start setup first"))?,
            first_code: code.ok_or_else(|| {
                AppError::bad_request("Enter the code from your authenticator")
            })?,
        },
        Action::Disable => SecurityChange::Disable,
        Action::ReplaceCodes => SecurityChange::ReplaceCodes,
        Action::Unlink => SecurityChange::Unlink,
        Action::Link => {
            identity = state.oidc.take_link(&headers, actor)?;
            SecurityChange::Link {
                issuer: &identity.issuer,
                subject: &identity.subject,
            }
        }
    };
    let signed_out = matches!(
        change,
        SecurityChange::Enable { .. }
            | SecurityChange::Disable
            | SecurityChange::Unlink
    );
    let codes = state
        .auth_service()
        .change_security(actor, &author, &request.password, code, change)
        .await
        .map_err(map_auth_error)?;
    Ok(Json(ApiResponse::success(
        json!({ "recovery_codes": codes, "signed_out": signed_out }),
    )))
}
