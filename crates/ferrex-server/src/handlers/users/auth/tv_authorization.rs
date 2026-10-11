//! T1 uses the socket peer, never forwarded address headers.
use super::{device_handlers::*, middleware::ValidatedAuthSessionContext};
use crate::infra::app_state::AppState;
use axum::{
    Extension, Json, Router,
    extract::Request,
    extract::{ConnectInfo, DefaultBodyLimit, Path, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::Duration;
use ferrex_core::{
    api::{
        routes::v1::auth::tv,
        types::{ApiResponse, tv_authorization::*},
    },
    domain::users::{
        auth::{
            device::DeviceInfo,
            domain::services::{
                AuthEventContext, TvActor, TvAuthError, TvRedemption,
            },
        },
        user::User,
    },
};
use serde::Serialize;
use std::net::{IpAddr, SocketAddr};
use uuid::Uuid;

pub fn public_routes() -> Router<AppState> {
    Router::new()
        .route(tv::CAPABILITIES, get(capabilities))
        .route(tv::REQUESTS, post(create))
        .route(tv::STATUS, post(poll))
        .route(tv::REDEEM, post(redeem))
        .route(tv::CANCEL, post(cancel))
        .route(tv::ABANDON, post(abandon))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn(private_response))
}
pub fn protected_routes() -> Router<AppState> {
    Router::new()
        .route(tv::REVIEW, post(review))
        .route(tv::DECISION, post(decide).get(decision_status))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn(private_response))
}
async fn private_response(request: Request, next: Next) -> Response {
    let mut r = next.run(request).await;
    r.headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
    r.headers_mut()
        .insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    r
}
fn peer(
    p: Option<Extension<ConnectInfo<SocketAddr>>>,
) -> Result<IpAddr, TvAuthError> {
    let ip = p.ok_or(TvAuthError::Unavailable)?.0.0.ip();
    Ok(match ip {
        IpAddr::V6(v) => v.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        _ => ip,
    })
}
fn actor(u: User, c: ValidatedAuthSessionContext) -> TvActor {
    TvActor {
        user_id: u.id,
        session_id: c.session_id,
    }
}
fn response<T: Serialize>(r: Result<T, TvAuthError>) -> Response {
    match r {
        Ok(v) => Json(ApiResponse::success(v)).into_response(),
        Err(e) => {
            let code = match e {
                TvAuthError::Invalid => StatusCode::BAD_REQUEST,
                TvAuthError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
                TvAuthError::NotFound => StatusCode::NOT_FOUND,
                TvAuthError::Conflict => StatusCode::CONFLICT,
                TvAuthError::Forbidden => StatusCode::FORBIDDEN,
                TvAuthError::Limited(_) => StatusCode::TOO_MANY_REQUESTS,
            };
            let mut r = (
                code,
                Json(
                    serde_json::json!({"success":false,"error":e.to_string()}),
                ),
            )
                .into_response();
            if let TvAuthError::Limited(seconds) = e {
                r.headers_mut().insert(
                    "retry-after",
                    HeaderValue::from_str(&seconds.to_string())
                        .expect("decimal seconds"),
                );
            }
            r
        }
    }
}
async fn capabilities(State(s): State<AppState>) -> Response {
    response(s.auth_service().tv_capabilities().await)
}
async fn create(
    State(s): State<AppState>,
    p: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(r): Json<TvCreate>,
) -> Response {
    response(
        async {
            let ip = peer(p)?;
            if headers.get("user-agent").and_then(|v| v.to_str().ok())
                != Some(r.device.user_agent.as_str())
            {
                return Err(TvAuthError::Invalid);
            }
            let d = &r.device;
            let info = DeviceInfo {
                device_id: d.device_id,
                device_name: d.device_name.clone(),
                platform: d.platform.clone(),
                app_version: d.app_version.clone(),
                hardware_id: d.hardware_id.clone(),
            };
            let fp = generate_device_fingerprint(&info, &headers)
                .map_err(|_| TvAuthError::Invalid)?;
            s.auth_service().tv_create(ip, r, fp).await
        }
        .await,
    )
}
async fn poll(
    State(s): State<AppState>,
    p: Option<Extension<ConnectInfo<SocketAddr>>>,
    Path(id): Path<Uuid>,
    Json(r): Json<TvPoll>,
) -> Response {
    response(async { s.auth_service().tv_poll(peer(p)?, id, r).await }.await)
}
async fn review(
    State(s): State<AppState>,
    p: Option<Extension<ConnectInfo<SocketAddr>>>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Json(r): Json<TvReviewRequest>,
) -> Response {
    response(
        async {
            s.auth_service()
                .tv_review(peer(p)?, actor(u, c), &r.code)
                .await
        }
        .await,
    )
}
async fn decide(
    State(s): State<AppState>,
    p: Option<Extension<ConnectInfo<SocketAddr>>>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
    Json(r): Json<TvDecision>,
) -> Response {
    response(
        async {
            s.auth_service()
                .tv_decide(peer(p)?, actor(u, c), id, r)
                .await
        }
        .await,
    )
}
async fn decision_status(
    State(s): State<AppState>,
    p: Option<Extension<ConnectInfo<SocketAddr>>>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
) -> Response {
    response(
        async {
            s.auth_service()
                .tv_decision_status(peer(p)?, actor(u, c), id)
                .await
        }
        .await,
    )
}
#[derive(Serialize)]
struct Redemption {
    status: TvStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    credentials: Option<DeviceAuthToken>,
}
async fn redeem(
    State(s): State<AppState>,
    p: Option<Extension<ConnectInfo<SocketAddr>>>,
    Path(id): Path<Uuid>,
    Json(r): Json<TvAction>,
) -> Response {
    response(
        async {
            let ip = peer(p)?;
            let settings = load_security_settings(&s)
                .await
                .map_err(|_| TvAuthError::Unavailable)?;
            let context = AuthEventContext {
                ip_address: Some(ip.to_string()),
                ..Default::default()
            };
            let result = s
                .auth_service()
                .tv_redeem(
                    ip,
                    id,
                    r,
                    Duration::days(i64::from(
                        settings.device_trust_policy.trust_duration_days,
                    )),
                    context,
                )
                .await?;
            Ok(match result {
                TvRedemption::Consumed(status) => Redemption {
                    status,
                    credentials: None,
                },
                TvRedemption::Delivered {
                    status,
                    bundle,
                    device,
                } => Redemption {
                    status,
                    credentials: Some(bundle_to_device_auth_token(
                        bundle,
                        Some(device_session_to_device_registration(&device)),
                        !device.has_pin(),
                        &settings,
                    )),
                },
            })
        }
        .await,
    )
}
async fn cancel(
    State(s): State<AppState>,
    p: Option<Extension<ConnectInfo<SocketAddr>>>,
    Path(id): Path<Uuid>,
    Json(r): Json<TvAction>,
) -> Response {
    response(async { s.auth_service().tv_cancel(peer(p)?, id, r).await }.await)
}
async fn abandon(
    State(s): State<AppState>,
    p: Option<Extension<ConnectInfo<SocketAddr>>>,
    Path(id): Path<Uuid>,
    Json(r): Json<TvAction>,
) -> Response {
    response(async { s.auth_service().tv_abandon(peer(p)?, id, r).await }.await)
}
