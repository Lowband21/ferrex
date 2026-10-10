//! Authenticated C1 routes. No companion endpoint can issue a playback command.
use crate::{
    handlers::users::auth::middleware::ValidatedAuthSessionContext,
    infra::{app_state::AppState, errors::AppError},
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    routing::{delete, get, post},
};
use ferrex_core::{
    api::{ApiResponse, types::companion::*},
    database::repositories::companion::{
        CompanionError, PostgresCompanionRepository,
    },
    domain::{companion::CompanionActor, users::user::User},
};
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/companion/capabilities", get(capabilities))
        .route("/api/v1/companion/receivers", post(register))
        .route("/api/v1/companion/receivers/current", get(current_receiver))
        .route(
            "/api/v1/companion/registrations/{request_id}",
            get(registration),
        )
        .route(
            "/api/v1/companion/receivers/{incarnation}/heartbeat",
            post(heartbeat),
        )
        .route(
            "/api/v1/companion/receivers/{incarnation}",
            delete(withdraw),
        )
        .route("/api/v1/companion/targets", get(targets))
        .route("/api/v1/companion/grants", post(select))
        .route(
            "/api/v1/companion/grants/{grant_id}",
            get(read_grant).put(renew).delete(revoke),
        )
        .layer(DefaultBodyLimit::max(16 * 1024))
}
fn repo(state: &AppState) -> PostgresCompanionRepository {
    PostgresCompanionRepository::new(state.postgres().pool().clone())
}
fn actor(user: User, context: ValidatedAuthSessionContext) -> CompanionActor {
    CompanionActor {
        owner_id: user.id,
        auth_session_id: context.session_id,
    }
}
fn error(e: CompanionError) -> AppError {
    match e {
        CompanionError::Invalid(reason) => AppError::bad_request(reason),
        CompanionError::Unauthorized => {
            AppError::unauthorized("session_unavailable")
        }
        CompanionError::Ineligible => {
            AppError::forbidden("device_registration_required_or_ineligible")
        }
        CompanionError::NotFound => AppError::not_found("not_found"),
        CompanionError::Conflict(reason) => AppError::conflict(reason),
        CompanionError::Capacity => AppError::rate_limited("capacity_exceeded"),
        CompanionError::Storage(_) | CompanionError::Encoding(_) => {
            tracing::error!(error = ?e, "companion storage failure");
            AppError::internal("companion_storage_unavailable")
        }
    }
}
type Response<T> = Result<Json<ApiResponse<T>>, AppError>;
fn response<T: serde::Serialize>(r: Result<T, CompanionError>) -> Response<T> {
    r.map(|v| Json(ApiResponse::success(v))).map_err(error)
}

async fn capabilities(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
) -> Response<CompanionCapabilities> {
    response(repo(&s).capabilities(actor(u, c)).await)
}
async fn register(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Json(r): Json<RegisterReceiver>,
) -> Response<ReceiverPresence> {
    response(repo(&s).register(actor(u, c), r).await)
}
async fn registration(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
) -> Response<ReceiverPresence> {
    response(repo(&s).registration(actor(u, c), id).await)
}
async fn heartbeat(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
    Json(r): Json<ReceiverHeartbeat>,
) -> Response<ReceiverPresence> {
    response(repo(&s).heartbeat(actor(u, c), id, r.sequence).await)
}
async fn withdraw(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
) -> Response<()> {
    response(repo(&s).withdraw(actor(u, c), id).await)
}
async fn targets(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
) -> Response<Vec<ReceiverPresence>> {
    response(repo(&s).targets(actor(u, c)).await)
}
async fn select(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Json(r): Json<SelectTarget>,
) -> Response<SelectionGrant> {
    response(repo(&s).select(actor(u, c), r).await)
}
async fn read_grant(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
) -> Response<SelectionGrant> {
    response(repo(&s).read_grant(actor(u, c), id).await)
}
async fn renew(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
    Json(r): Json<RenewSelection>,
) -> Response<SelectionGrant> {
    response(repo(&s).renew(actor(u, c), id, r).await)
}
async fn revoke(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
) -> Response<()> {
    response(repo(&s).revoke(actor(u, c), id).await)
}

async fn current_receiver(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
) -> Response<Option<ReceiverPresence>> {
    response(repo(&s).current_receiver(actor(u, c)).await)
}
