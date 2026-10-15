//! Authenticated receiver presence and connected playback.
use crate::{
    handlers::users::auth::middleware::ValidatedAuthSessionContext,
    infra::{app_state::AppState, errors::AppError},
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    routing::{delete, get, post},
};
use ferrex_core::api::types::companion::operations::*;
use ferrex_core::{
    api::{ApiResponse, types::companion::*},
    database::repositories::companion::{
        CompanionError, PostgresCompanionRepository,
    },
    domain::{companion::CompanionActor, users::user::User},
};
use uuid::Uuid;

mod connected;

pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(connected::routes())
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
        .route(
            "/api/v1/companion/operations/capabilities",
            get(operation_capabilities),
        )
        .route(
            "/api/v1/companion/receivers/{incarnation}/protocol",
            post(protocol),
        )
        .route("/api/v1/companion/grants/pause", post(pause_grant))
        .route(
            "/api/v1/companion/grants/{grant_id}/channel-context",
            get(channel_context),
        )
        .route("/api/v1/companion/operations", post(submit_pause))
        .route("/api/v1/companion/operations/{id}", get(pause_receipt))
        .route(
            "/api/v1/companion/receivers/{incarnation}/operations",
            get(pause_events),
        )
        .route(
            "/api/v1/companion/operations/{id}/delivered",
            post(delivered),
        )
        .route(
            "/api/v1/companion/operations/{id}/authorize",
            post(authorize),
        )
        .route(
            "/api/v1/companion/operations/{id}/observations",
            post(observed),
        )
        .route("/api/v1/companion/operations/{id}/cancel", post(cancel))
        .route("/api/v1/companion/operations/{id}/failure", post(failure))
        .route(
            "/api/v1/companion/receivers/{incarnation}/local-events",
            post(local_event),
        )
        .layer(DefaultBodyLimit::max(16 * 1024))
}
fn repo(state: &AppState) -> PostgresCompanionRepository {
    use ferrex_core::api::types::companion::connected::ActionKind;
    PostgresCompanionRepository::new(state.postgres().pool().clone())
        .with_connected_controls(&[
            ActionKind::Play,
            ActionKind::Pause,
            ActionKind::Seek,
            ActionKind::SetVolume,
            ActionKind::SetMuted,
            ActionKind::SelectAudio,
            ActionKind::SelectSubtitle,
        ])
        .expect("the fixed native pure-control list is supported")
        .with_connected_channel_controls()
        .with_connected_idle_starts()
        .with_connected_ordinary_replacements()
        .with_connected_channel_starts()
        .with_connected_channel_replacements()
        .with_connected_queue()
        .with_connected_transfers()
        .with_connected_next_episode()
        .with_connected_channel_next()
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
        CompanionError::Storage(_)
        | CompanionError::Encoding(_)
        | CompanionError::Channel(_) => {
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

async fn protocol(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
    Json(r): Json<ReceiverProtocol>,
) -> Response<PauseServiceCapabilities> {
    response(repo(&s).negotiate_pause(actor(u, c), id, r).await)
}

async fn pause_grant(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Json(r): Json<PauseGrantRequest>,
) -> Response<SelectionGrant> {
    response(repo(&s).pause_grant(actor(u, c), r).await)
}

async fn submit_pause(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Json(r): Json<SubmitPause>,
) -> Response<PauseReceipt> {
    response(repo(&s).submit_pause(actor(u, c), r).await)
}

async fn delivered(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
    Json(r): Json<DeliveryAck>,
) -> Response<PauseReceipt> {
    response(repo(&s).pause_delivered(actor(u, c), id, r).await)
}

async fn authorize(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
    Json(r): Json<AuthorizePause>,
) -> Response<PauseAuthorization> {
    response(repo(&s).authorize_pause(actor(u, c), id, r).await)
}

async fn observed(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
    Json(r): Json<ObservedPause>,
) -> Response<PauseReceipt> {
    response(repo(&s).observed_pause(actor(u, c), id, r).await)
}

async fn failure(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
    Json(r): Json<PauseFailure>,
) -> Response<PauseReceipt> {
    response(
        repo(&s)
            .pause_failed_before_effect(actor(u, c), id, r)
            .await,
    )
}

async fn local_event(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
    Json(r): Json<LocalSupersession>,
) -> Response<i64> {
    response(repo(&s).local_supersession(actor(u, c), id, r).await)
}

async fn channel_context(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
) -> Response<PauseContext> {
    response(repo(&s).selected_channel_context(actor(u, c), id).await)
}

async fn pause_receipt(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
) -> Response<PauseReceipt> {
    response(repo(&s).pause_receipt(actor(u, c), id).await)
}

async fn cancel(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
) -> Response<PauseReceipt> {
    response(repo(&s).cancel_pause(actor(u, c), id).await)
}

async fn operation_capabilities(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
) -> Response<PauseServiceCapabilities> {
    repo(&s).capabilities(actor(u, c)).await.map_err(error)?;
    response(Ok(PostgresCompanionRepository::pause_service_capabilities()))
}
#[derive(serde::Deserialize)]
struct EventCursor {
    #[serde(default)]
    after_sequence: i64,
}
async fn pause_events(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
    Query(cursor): Query<EventCursor>,
) -> Response<PauseEventPage> {
    response(
        repo(&s)
            .pause_events(actor(u, c), id, cursor.after_sequence)
            .await,
    )
}
