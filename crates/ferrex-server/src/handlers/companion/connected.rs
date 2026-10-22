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

#[path = "connected_reliable.rs"]
mod reliable;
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
        .merge(reliable::routes())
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
        .layer(axum::middleware::from_fn(native_observation_compatibility))
}
#[derive(Debug)]
struct Error(CompanionError, bool, &'static str);
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let blocker = match &self.0 {
            CompanionError::PlaybackBlocked { blocker, .. } => {
                Some(blocker.clone())
            }
            _ => None,
        };
        let (status, code, uncertain) = match self.0 {
            CompanionError::Invalid(code) => {
                (StatusCode::BAD_REQUEST, code, false)
            }
            CompanionError::PlaybackBlocked { code, .. } => {
                (StatusCode::CONFLICT, code, false)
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
        let mut error = serde_json::json!({"code": code, "delivery": if uncertain { "uncertain" } else { "rejected" }});
        if let Some(blocker) = blocker {
            error["blocker"] = serde_json::to_value(blocker).unwrap();
        }
        (status, Json(serde_json::json!({"error": error}))).into_response()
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
#[derive(Debug, Default, serde::Deserialize)]
struct ReliableNegotiation {
    passive_quiescence_version: Option<u16>,
    reliable_transfer_version: Option<u16>,
    playback_session_version: Option<u16>,
}
#[derive(Debug, Default, Clone, Copy, serde::Deserialize)]
struct NativeObservationNegotiation {
    native_observation_version: Option<u16>,
}
async fn capabilities(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Query(negotiation): Query<ReliableNegotiation>,
    Extension(native): Extension<NativeObservationNegotiation>,
) -> Result<ConnectedServiceCapabilities> {
    if negotiation
        .passive_quiescence_version
        .is_some_and(|version| version != PASSIVE_QUIESCENCE_VERSION)
        || negotiation
            .reliable_transfer_version
            .is_some_and(|v| v != RELIABLE_TRANSFER_VERSION)
        || negotiation
            .playback_session_version
            .is_some_and(|v| v != PLAYBACK_SESSION_VERSION)
    {
        return response(
            Err(CompanionError::Conflict("unsupported_protocol")),
            false,
            "capabilities",
        );
    }
    let result = repo(&s).connected_capabilities(actor(u, c)).await.map(
        |mut capabilities| {
            capabilities.reliable_transfer_version = negotiation
                .reliable_transfer_version
                .filter(|_| capabilities.transfer);
            capabilities.playback_session_version =
                negotiation.playback_session_version;
            capabilities.passive_quiescence_version = negotiation
                .passive_quiescence_version
                .filter(|_| capabilities.transfer);
            capabilities.native_observation_version =
                native.native_observation_version;
            capabilities
        },
    );
    response(result, false, "capabilities")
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
    Query(negotiation): Query<ReliableNegotiation>,
    Json(request): Json<SubmitCommand>,
) -> Result<CommandReceipt> {
    response(
        repo(&s)
            .submit_connected_command_negotiated(
                actor(u, c),
                &corpus,
                request,
                negotiation.reliable_transfer_version,
            )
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

/// Legacy clients strictly decode nested snapshots, including operation history.
/// Negotiate the additive field once at the connected HTTP boundary rather than
/// manufacturing a second family of state/receipt DTOs.
async fn native_observation_compatibility(
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let Query(native) =
        match Query::<NativeObservationNegotiation>::try_from_uri(request.uri())
        {
            Ok(native) => native,
            Err(rejection) => return rejection.into_response(),
        };
    if native
        .native_observation_version
        .is_some_and(|version| version != NATIVE_OBSERVATION_VERSION)
    {
        return Error(
            CompanionError::Conflict("unsupported_protocol"),
            false,
            "native_observation.negotiation",
        )
        .into_response();
    }
    let modern = native.native_observation_version.is_some();
    request.extensions_mut().insert(native);
    if modern {
        // Consume this cross-route protocol option before strict endpoint Query
        // extractors run. Keep other query bytes (including cursor/locator
        // encoding and duplicates) untouched for their original validators.
        let remaining = request
            .uri()
            .query()
            .unwrap_or_default()
            .split('&')
            .filter(|part| {
                !url::form_urlencoded::parse(part.as_bytes())
                    .any(|(key, _)| key == "native_observation_version")
            })
            .collect::<Vec<_>>()
            .join("&");
        let path_and_query = if remaining.is_empty() {
            request.uri().path().to_owned()
        } else {
            format!("{}?{remaining}", request.uri().path())
        };
        let mut parts = request.uri().clone().into_parts();
        let Ok(path_and_query) = path_and_query.parse() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        parts.path_and_query = Some(path_and_query);
        let Ok(uri) = axum::http::Uri::from_parts(parts) else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        *request.uri_mut() = uri;
    }
    let response = next.run(request).await;
    if modern
        || !response
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .is_some_and(|value| {
                value.as_bytes().starts_with(b"application/json")
            })
    {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 8 * 1024 * 1024).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&bytes)
    else {
        return Response::from_parts(parts, axum::body::Body::from(bytes));
    };
    fn legacy(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(object) => {
                object.remove("native_observation_revision");
                for value in object.values_mut() {
                    legacy(value);
                }
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    legacy(value);
                }
            }
            _ => {}
        }
    }
    legacy(&mut value);
    let Ok(bytes) = serde_json::to_vec(&value) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    parts.headers.remove(axum::http::header::CONTENT_LENGTH);
    Response::from_parts(parts, axum::body::Body::from(bytes))
}

#[cfg(test)]
mod native_compatibility_tests {
    use super::*;
    use tower::ServiceExt;

    #[tokio::test]
    async fn legacy_nested_operation_queue_and_transfer_snapshots_stay_decodable()
     {
        let document = serde_json::json!({"data": {
            "operation": {"snapshot": {"state": "paused", "native_observation_revision": 9}},
            "queue": [{"runtime": {"state": "playing", "native_observation_revision": 10}}],
            "transfer": {"source": {"snapshot": {"native_observation_revision": 11}}}
        }});
        let app = Router::new()
            .route(
                "/",
                get({
                    let document = document.clone();
                    move || async move { Json(document) }
                }),
            )
            .layer(axum::middleware::from_fn(native_observation_compatibility));
        for modern in [false, true] {
            let uri = if modern {
                "/?native_observation_version=1"
            } else {
                "/"
            };
            let response = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(uri)
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
                .await
                .unwrap();
            let decoded: serde_json::Value =
                serde_json::from_slice(&bytes).unwrap();
            if modern {
                assert_eq!(decoded, document);
            } else {
                assert_eq!(
                    decoded["data"]["operation"]["snapshot"],
                    serde_json::json!({"state":"paused"})
                );
                assert_eq!(
                    decoded["data"]["queue"][0]["runtime"],
                    serde_json::json!({"state":"playing"})
                );
                assert_eq!(
                    decoded["data"]["transfer"]["source"]["snapshot"],
                    serde_json::json!({})
                );
            }
        }
    }
}
