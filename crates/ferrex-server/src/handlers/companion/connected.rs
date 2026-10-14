//! Connected status/selection routes. No receiver execution is enabled here.
use super::{
    AppState, CompanionError, User, ValidatedAuthSessionContext, actor, repo,
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    routing::{get, post, put},
};
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use ferrex_core::api::{ApiResponse, types::companion::connected::*};
use uuid::Uuid;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/companion/connected/capabilities",
            get(capabilities),
        )
        .route(
            "/api/v1/companion/connected/receivers/{incarnation}/state",
            put(publish),
        )
        .route("/api/v1/companion/connected/grants", post(connect))
        .route(
            "/api/v1/companion/connected/grants/{grant_id}/state",
            get(read_state),
        )
        .route(
            "/api/v1/companion/connected/receivers/{incarnation}/local-events",
            post(local_event),
        )
        .layer(DefaultBodyLimit::max(64 * 1024))
}
#[derive(Debug)]
struct Error(CompanionError, bool);
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, code, uncertain) = match self.0 {
            CompanionError::Invalid(code) => {
                (StatusCode::BAD_REQUEST, code, false)
            }
            CompanionError::Conflict(code) => {
                (StatusCode::CONFLICT, code, false)
            }
            CompanionError::Unauthorized => {
                (StatusCode::UNAUTHORIZED, "authentication_required", false)
            }
            CompanionError::Ineligible => {
                (StatusCode::FORBIDDEN, "access_denied", false)
            }
            CompanionError::NotFound => {
                (StatusCode::NOT_FOUND, "not_found", false)
            }
            CompanionError::Capacity => {
                (StatusCode::TOO_MANY_REQUESTS, "capacity_exceeded", false)
            }
            error => {
                tracing::error!(error=?error, "connected companion storage failure");
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "storage_unavailable",
                    self.1,
                )
            }
        };
        (status, Json(serde_json::json!({"error": {"code": code, "delivery": if uncertain { "uncertain" } else { "rejected" }}}))).into_response()
    }
}
type Result<T> = std::result::Result<Json<ApiResponse<T>>, Error>;
fn response<T: serde::Serialize>(
    result: std::result::Result<T, CompanionError>,
    mutation: bool,
) -> Result<T> {
    result
        .map(|value| Json(ApiResponse::success(value)))
        .map_err(|e| Error(e, mutation))
}
async fn capabilities(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
) -> Result<ConnectedServiceCapabilities> {
    response(repo(&s).connected_capabilities(actor(u, c)).await, false)
}
async fn publish(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(incarnation): Path<Uuid>,
    Json(snapshot): Json<ReceiverSnapshot>,
) -> Result<ReceiverSnapshot> {
    response(
        repo(&s)
            .publish_connected_state(actor(u, c), incarnation, snapshot)
            .await,
        true,
    )
}
async fn connect(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Json(request): Json<ConnectSelection>,
) -> Result<ConnectedGrant> {
    response(repo(&s).connect_selection(actor(u, c), request).await, true)
}
async fn read_state(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(grant_id): Path<Uuid>,
) -> Result<Option<ReceiverSnapshot>> {
    response(
        repo(&s).read_connected_state(actor(u, c), grant_id).await,
        false,
    )
}

async fn local_event(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(incarnation): Path<Uuid>,
    Json(request): Json<
        ferrex_core::api::types::companion::operations::LocalSupersession,
    >,
) -> Result<i64> {
    response(
        repo(&s)
            .local_supersession(actor(u, c), incarnation, request)
            .await,
        true,
    )
}
