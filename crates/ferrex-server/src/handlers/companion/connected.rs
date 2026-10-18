//! Connected status/selection routes. No receiver execution is enabled here.
use super::{
    AppState, CompanionError, User, ValidatedAuthSessionContext, actor, repo,
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    routing::{get, post, put},
};
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use ferrex_core::api::{ApiResponse, types::companion::connected::*};
use uuid::Uuid;

#[path = "connected_queue.rs"]
mod queue;
#[path = "connected_retirement.rs"]
mod retirement;

#[path = "connected_selected.rs"]
mod selected;
#[path = "connected_transfer.rs"]
mod transfer;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .merge(queue::routes())
        .merge(retirement::routes())
        .merge(selected::routes())
        .merge(transfer::routes())
        .route(
            "/api/v1/companion/connected/capabilities",
            get(capabilities),
        )
        .route(
            "/api/v1/companion/connected/receivers/{incarnation}/state",
            put(publish),
        )
        .route(
            "/api/v1/companion/connected/receivers/{incarnation}/enrollment",
            get(enrollment),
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
        .route("/api/v1/companion/connected/commands", post(submit_command))
        .route(
            "/api/v1/companion/connected/commands/{id}",
            get(command_receipt),
        )
        .route(
            "/api/v1/companion/connected/commands/{id}/recovery",
            get(recover_command),
        )
        .route(
            "/api/v1/companion/connected/receivers/{incarnation}/commands",
            get(command_events),
        )
        .route(
            "/api/v1/companion/connected/commands/{id}/delivered",
            post(command_delivered),
        )
        .route(
            "/api/v1/companion/connected/commands/{id}/authorize",
            post(authorize_command),
        )
        .route(
            "/api/v1/companion/connected/commands/{id}/observed",
            post(observe_command),
        )
        .route(
            "/api/v1/companion/connected/commands/{id}/failure",
            post(fail_command),
        )
        .route(
            "/api/v1/companion/connected/commands/{id}/cancel",
            post(cancel_command),
        )
        .layer(DefaultBodyLimit::max(64 * 1024))
}
#[derive(Debug)]
struct Error(CompanionError, bool, &'static str);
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
                tracing::error!(operation = self.2, error=?error, "connected companion storage failure");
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
async fn recover_command(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Query(request): Query<ReadRetiredCommandFacts>,
) -> Result<RetiredCommandFacts> {
    response(
        repo(&s)
            .read_retired_connected_command_facts(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        false,
        "recover_command",
    )
}
fn response<T: serde::Serialize>(
    result: std::result::Result<T, CompanionError>,
    mutation: bool,
    operation: &'static str,
) -> Result<T> {
    result
        .map(|value| Json(ApiResponse::success(value)))
        .map_err(|e| Error(e, mutation, operation))
}
async fn capabilities(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
) -> Result<ConnectedServiceCapabilities> {
    response(
        repo(&s).connected_capabilities(actor(u, c)).await,
        false,
        "capabilities",
    )
}
async fn publish(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(incarnation): Path<Uuid>,
    Json(snapshot): Json<ReceiverSnapshot>,
) -> Result<ReceiverSnapshot> {
    let account = u.id;
    let result = repo(&s)
        .publish_connected_state(actor(u, c), incarnation, snapshot)
        .await;
    if let Ok(snapshot) = &result {
        s.companion_live()
            .durable_snapshot(account, incarnation, snapshot);
    }
    response(result, true, "publish")
}
async fn connect(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Json(request): Json<ConnectSelection>,
) -> Result<ConnectedGrant> {
    response(
        repo(&s).connect_selection(actor(u, c), request).await,
        true,
        "connect",
    )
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
        "read_state",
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
        "local_event",
    )
}

async fn submit_command(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Json(request): Json<SubmitCommand>,
) -> Result<CommandReceipt> {
    response(
        repo(&s)
            .submit_connected_command(actor(u, c), &corpus, request)
            .await,
        true,
        "submit_command",
    )
}
async fn command_receipt(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
) -> Result<CommandReceipt> {
    response(
        repo(&s).connected_command_receipt(actor(u, c), id).await,
        false,
        "command_receipt",
    )
}
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    #[serde(default)]
    after: u64,
}
async fn command_events(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(incarnation): Path<Uuid>,
    Query(cursor): Query<Cursor>,
) -> Result<CommandEventPage> {
    response(
        repo(&s)
            .connected_command_events(actor(u, c), incarnation, cursor.after)
            .await,
        false,
        "command_events",
    )
}
async fn command_delivered(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
    Json(request): Json<AcknowledgeDelivery>,
) -> Result<CommandReceipt> {
    response(
        repo(&s)
            .connected_command_delivered(actor(u, c), id, request)
            .await,
        true,
        "command_delivered",
    )
}
async fn authorize_command(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<AuthorizeCommand>,
) -> Result<ExecutionPermit> {
    response(
        repo(&s)
            .authorize_connected_command(actor(u, c), &corpus, id, request)
            .await,
        true,
        "authorize_command",
    )
}
async fn observe_command(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<ObservedCommand>,
) -> Result<CommandReceipt> {
    response(
        repo(&s)
            .observe_connected_command(actor(u, c), &corpus, id, request)
            .await,
        true,
        "observe_command",
    )
}
async fn fail_command(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
    Json(request): Json<ReportFailure>,
) -> Result<CommandReceipt> {
    response(
        repo(&s)
            .fail_connected_command(actor(u, c), id, request)
            .await,
        true,
        "fail_command",
    )
}
async fn cancel_command(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
    Json(request): Json<CancelCommand>,
) -> Result<CommandReceipt> {
    response(
        repo(&s)
            .cancel_connected_command(actor(u, c), id, request)
            .await,
        true,
        "cancel_command",
    )
}

async fn enrollment(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(incarnation): Path<Uuid>,
) -> Result<ReceiverEnrollment> {
    response(
        repo(&s)
            .connected_receiver_enrollment(actor(u, c), incarnation)
            .await,
        false,
        "enrollment",
    )
}
