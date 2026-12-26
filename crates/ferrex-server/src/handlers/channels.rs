//! Authenticated channel transport; owner identity never comes from a payload.
mod selection_activity;
pub use selection_activity::{
    activity, independent_selections, selection_preview,
};
mod standard_desktop;
use crate::infra::{app_state::AppState, errors::AppError};
use axum::response::{IntoResponse, Response};
use axum::{
    Extension, Json,
    extract::{Path, Query, State},
};
use ferrex_core::error::MediaError;
use ferrex_core::{
    api::{ApiResponse, types::channels::*},
    database::repositories::{
        channels::PostgresChannelRepository, lab::LabRepository,
    },
    domain::users::user::User,
};
use serde_json::{Value, json};
pub use standard_desktop::{home_summaries, standard_desktop_capabilities};
use uuid::Uuid;
fn repo(state: &AppState) -> PostgresChannelRepository {
    PostgresChannelRepository::new(state.postgres().pool().clone())
}
pub async fn build(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(request): Json<builder::ChannelBuildRequest>,
) -> Result<Json<ApiResponse<builder::ChannelBuildResponse>>, AppError> {
    use axum::http::StatusCode;
    use ferrex_core::application::intelligence_runtime::channel_builder::ChannelBuildError;

    let unavailable = || {
        AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "Channel builder unavailable",
        )
    };
    let runtime = state.discovery_runtime().ok_or_else(unavailable)?;
    let response =
        runtime
            .build_channel(user.id, &request)
            .await
            .map_err(|error| match error {
                ChannelBuildError::InvalidRequest => {
                    AppError::bad_request("Check the channel idea and answers")
                }
                ChannelBuildError::Unavailable => unavailable(),
                ChannelBuildError::Busy => {
                    AppError::rate_limited("Discovery is busy")
                }
                ChannelBuildError::Timeout => AppError::new(
                    StatusCode::GATEWAY_TIMEOUT,
                    "Channel builder timed out",
                ),
                ChannelBuildError::InvalidSuggestion => AppError::new(
                    StatusCode::BAD_GATEWAY,
                    "Could not interpret the channel idea",
                ),
            })?;
    Ok(Json(ApiResponse::success(response)))
}

pub async fn capabilities(
    State(state): State<AppState>,
) -> Json<ApiResponse<ChannelCapabilities>> {
    Json(ApiResponse::success(ChannelCapabilities {
        builder_version: state
            .discovery_runtime()
            .filter(|runtime| runtime.channel_builder_available())
            .map(|_| builder::CHANNEL_BUILDER_VERSION),
        ..authoring_capabilities()
    }))
}

// These scheduler features are also used when deriving desktop presets
// and checking selection support, independently of model availability.
fn authoring_capabilities() -> ChannelCapabilities {
    ChannelCapabilities {
        receipt_only_version: Some(1),
        item_navigation_version: Some(1),
        retained_resume_version: Some(1),
        directory_version: Some(CHANNEL_DIRECTORY_VERSION),
        proposal_authoring: true,
        collection_source: Some(CollectionSourceCapability::default()),
        // Server implementation support; account readiness is checked by writes.
        personal_channels: Some(PersonalChannelsCapability {
            version: PERSONAL_CHANNELS_VERSION,
            definition_schema_version: PERSONAL_CHANNEL_SCHEMA_VERSION,
            session_schema_version: PERSONAL_CHANNEL_SCHEMA_VERSION,
            source_orders: vec![
                SourceOrder::Ordered,
                SourceOrder::ShuffledRounds,
            ],
            turn_lengths: vec![
                "one_item".into(),
                "episode_count".into(),
                "approximate_time".into(),
            ],
            collection_processing: vec![
                CollectionProcessing::AfterEpisode,
                CollectionProcessing::AfterTurn,
                CollectionProcessing::AfterSeries,
            ],
            progress_policies: vec![
                ChannelProgressPolicy::Ordinary,
                ChannelProgressPolicy::Independent,
            ],
            independent_start: vec![
                IndependentStart::FromOrdinary,
                IndependentStart::Beginning,
            ],
            caught_up: vec![CaughtUpBehavior::Wait, CaughtUpBehavior::Repeat],
            follow: true,
            identified_ordinary_viewings: true,
            manual_watch_commands: true,
            bulk_watch_commands: true,
            undo: true,
            max_sources: PERSONAL_MAX_SOURCES as u16,
            max_turn_items: PERSONAL_MAX_TURN_ITEMS as u16,
            max_forecast_items: PERSONAL_MAX_FORECAST_ITEMS as u16,
            refresh_after_ms: PERSONAL_REFRESH_AFTER_MS,
        }),
        takeover_supported: true,
        ..ChannelCapabilities::default()
    }
}
fn validate_negotiation(
    n: ChannelNegotiation,
) -> Result<(), ChannelTransportError> {
    if n.personal_channels_version
        .is_some_and(|v| v != PERSONAL_CHANNELS_VERSION)
    {
        return Err(
            AppError::conflict("channel_personal_upgrade_required").into()
        );
    }
    if n.collection_source_version
        .is_some_and(|v| v != COLLECTION_SOURCE_VERSION)
    {
        return Err(
            AppError::conflict("channel_source_upgrade_required").into()
        );
    }
    Ok(())
}
fn wire(
    value: impl serde::Serialize,
) -> Result<Json<ApiResponse<Value>>, ChannelTransportError> {
    Ok(Json(ApiResponse::success(
        serde_json::to_value(value)
            .map_err(|e| AppError::internal(e.to_string()))?,
    )))
}
#[derive(Debug)]
pub(crate) struct ChannelTransportError(pub AppError);
impl From<AppError> for ChannelTransportError {
    fn from(e: AppError) -> Self {
        Self(e)
    }
}
impl From<MediaError> for ChannelTransportError {
    fn from(e: MediaError) -> Self {
        Self(e.into())
    }
}
impl IntoResponse for ChannelTransportError {
    fn into_response(self) -> Response {
        let e = self.0;
        let code = channel_error_code(&e.message, e.status.as_u16());
        let rejected = e.status.is_client_error()
            || matches!(code, "channel_retry" | "watch_retry");
        (e.status, Json(json!({"error":{"code":code,"message":e.message,"status":e.status.as_u16(),"delivery":if rejected {"rejected"}else{"uncertain"}}}))).into_response()
    }
}
// Finite reducers predate coded errors; keep their useful messages while
// giving each playback precondition the same stable code as personal channels.
fn channel_error_code(message: &str, status: u16) -> &str {
    match message {
        "channel_command_id_reused" | "watch_command_id_reused" => {
            "command_id_reused"
        }
        "channel mode revision changed; reload before retrying" => {
            "channel_mode_revision_changed"
        }
        "channel session revision changed; reload before retrying" => {
            "channel_session_revision_changed"
        }
        "stale channel playback ticket" => "channel_stale_ticket",
        "channels are active on another device; takeover is not supported" => {
            "channel_playback_owned_by_another_device"
        }
        "duplicate or out-of-order channel observation" => {
            "channel_duplicate_observation"
        }
        "engine generation changed without an acknowledged ticket" => {
            "channel_engine_generation_changed"
        }
        "no confirmed observation is accepted from a failed load" => {
            "channel_load_not_confirmed"
        }
        "channel is exhausted; start again explicitly"
        | "channel has no playable upcoming entries" => "channel_exhausted",
        "channel definition changed; review the updated lineup before starting" => {
            "channel_definition_changed"
        }
        "use switch to preserve the active channel cursor" => {
            "channel_switch_required"
        }
        "archived channels cannot start" => "channel_archived",
        "advance observation has a different ticket" => {
            "channel_ticket_mismatch"
        }
        "EOF requires confirmed final observation" => {
            "channel_eof_observation_required"
        }
        "invalid confirmed playback duration or position" => {
            "channel_observation_bounds"
        }
        "command already committed but playback state has advanced; reload current mode" => {
            "channel_receipt_reconcile_required"
        }
        _ if message.starts_with("channel_")
            || message.starts_with("watch_") =>
        {
            message
        }
        _ => match status {
            400 => "channel_request_invalid",
            401 => "channel_authentication_required",
            403 => "channel_access_denied",
            404 => "channel_target_unavailable",
            409 => "channel_reconcile_required",
            429 => "channel_rate_limited",
            _ => "channel_request_uncertain",
        },
    }
}

pub(crate) async fn directory(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(query): Query<ChannelDirectoryQueryV1>,
) -> Result<Json<ApiResponse<ChannelDirectoryV1>>, ChannelTransportError> {
    if query.version != CHANNEL_DIRECTORY_VERSION {
        return Err(
            AppError::conflict("channel_directory_upgrade_required").into()
        );
    }
    validate_negotiation(ChannelNegotiation {
        personal_channels_version: Some(query.personal_channels_version),
        collection_source_version: Some(query.collection_source_version),
    })?;
    Ok(Json(ApiResponse::success(
        repo(&state).directory(user.id).await?,
    )))
}

/// Access belongs to the authenticated read. The stored definition, its
/// revision and the wire format of receipts do not change with a grant.
#[derive(serde::Serialize)]
struct ChannelRead<T> {
    #[serde(flatten)]
    definition: T,
    access: ChannelAccess,
}
#[derive(serde::Serialize)]
#[serde(tag = "kind", content = "definition", rename_all = "snake_case")]
enum NegotiatedRead {
    Finite(ChannelRead<ChannelDefinition>),
    Personal(ChannelRead<PersonalChannelDefinitionV2>),
}
fn channel_id(row: &ChannelDocument) -> Uuid {
    match row {
        ChannelDocument::Finite(d) => d.id,
        ChannelDocument::Personal(d) => d.id,
    }
}
fn with_access(row: ChannelDocument, access: ChannelAccess) -> NegotiatedRead {
    match row {
        ChannelDocument::Finite(definition) => {
            NegotiatedRead::Finite(ChannelRead { definition, access })
        }
        ChannelDocument::Personal(definition) => {
            NegotiatedRead::Personal(ChannelRead { definition, access })
        }
    }
}

pub async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(n): Query<ChannelNegotiation>,
) -> Result<Json<ApiResponse<Value>>, ChannelTransportError> {
    validate_negotiation(n)?;
    let repo = repo(&state);
    if n.personal_channels_version.is_some() {
        let rows = repo.list_negotiated(user.id, n).await?;
        let ids = rows.iter().map(channel_id).collect::<Vec<_>>();
        let access = repo.access_for(user.id, &ids).await?;
        wire(
            rows.into_iter()
                .filter_map(|row| {
                    access.get(&channel_id(&row)).map(|a| with_access(row, *a))
                })
                .collect::<Vec<_>>(),
        )
    } else {
        let rows = repo
            .list_qualified(user.id, n.collection_source_version)
            .await?;
        let ids = rows.iter().map(|d| d.id).collect::<Vec<_>>();
        let access = repo.access_for(user.id, &ids).await?;
        wire(
            rows.into_iter()
                .filter_map(|definition| {
                    access.get(&definition.id).map(|a| ChannelRead {
                        definition,
                        access: *a,
                    })
                })
                .collect::<Vec<_>>(),
        )
    }
}
pub async fn get(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(n): Query<ChannelNegotiation>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<Value>>, ChannelTransportError> {
    validate_negotiation(n)?;
    let repo = repo(&state);
    let row = if repo.is_personal_channel(user.id, id).await? {
        ChannelDocument::Personal(repo.personal_get(user.id, id, n).await?)
    } else {
        ChannelDocument::Finite(
            repo.get_qualified(user.id, id, n.collection_source_version)
                .await?,
        )
    };
    let access = repo
        .access_for(user.id, &[id])
        .await?
        .remove(&id)
        .ok_or_else(|| AppError::not_found("Channel unavailable"))?;
    match with_access(row, access) {
        NegotiatedRead::Finite(definition)
            if n.personal_channels_version.is_none() =>
        {
            wire(definition)
        }
        value => wire(value),
    }
}
pub async fn preview(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(request): Json<ChannelPreviewRequest>,
) -> Result<Json<ApiResponse<ChannelPreview>>, AppError> {
    let repository = repo(&state);
    let preview = if let ChannelSource::Proposal { proposal_id } =
        &request.source
    {
        let accepted = LabRepository::new(state.postgres().pool().clone())
            .accepted_selection(user.id, *proposal_id)
            .await?;
        let policy: ChannelPolicy =
            serde_json::from_value(accepted.policy.clone()).map_err(|_| {
                AppError::bad_request(
                    "Proposal policy is unsupported by channels",
                )
            })?;
        if request.library_id != accepted.library_id
            || !request.additional_library_ids.is_empty()
            || request.policy != policy
        {
            return Err(AppError::bad_request(
                "Channel library and policy must match the accepted proposal",
            ));
        }
        // Bind the immutable proposal/recipe/candidate/snapshot hashes as well
        // as provider provenance into the durable preview and its content hash.
        let provenance = serde_json::to_value(&accepted)
            .map_err(|error| AppError::internal(error.to_string()))?;
        repository
            .preview_resolved(
                user.id,
                request,
                accepted.media_ids,
                accepted.locked_media_ids,
                Some(provenance),
            )
            .await?
    } else {
        repository.preview(user.id, request).await?
    };
    Ok(Json(ApiResponse::success(preview)))
}
pub async fn save(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(n): Query<ChannelNegotiation>,
    Json(request): Json<SaveChannelRequest>,
) -> Result<Json<ApiResponse<Value>>, ChannelTransportError> {
    validate_negotiation(n)?;
    let repo = repo(&state);
    if repo
        .is_personal_preview(user.id, request.preview_id, request.command_id)
        .await?
    {
        wire(ChannelDocument::Personal(
            repo.save_personal(user.id, request, n).await?,
        ))
    } else {
        let definition = repo
            .save_qualified(user.id, request, n.collection_source_version)
            .await?;
        if n.personal_channels_version.is_some() {
            wire(ChannelDocument::Finite(definition))
        } else {
            wire(definition)
        }
    }
}
pub async fn update(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(n): Query<ChannelNegotiation>,
    Path(id): Path<Uuid>,
    Json(request): Json<UpdateChannelRequest>,
) -> Result<Json<ApiResponse<Value>>, ChannelTransportError> {
    validate_negotiation(n)?;
    let repo = repo(&state);
    if repo.is_personal_channel(user.id, id).await? {
        wire(ChannelDocument::Personal(
            repo.update_personal(user.id, id, request, n).await?,
        ))
    } else {
        let definition = repo
            .update_qualified(user.id, id, request, n.collection_source_version)
            .await?;
        if n.personal_channels_version.is_some() {
            wire(ChannelDocument::Finite(definition))
        } else {
            wire(definition)
        }
    }
}
pub async fn archive(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(n): Query<ChannelNegotiation>,
    Path(id): Path<Uuid>,
    Json(request): Json<ArchiveChannelRequest>,
) -> Result<Json<ApiResponse<Value>>, ChannelTransportError> {
    validate_negotiation(n)?;
    let repo = repo(&state);
    if repo.is_personal_channel(user.id, id).await? {
        wire(repo.archive_personal(user.id, id, request, n).await?)
    } else if n.collection_source_version.is_some() {
        wire(
            repo.archive_qualified(
                user.id,
                id,
                request,
                n.collection_source_version,
            )
            .await?,
        )
    } else {
        wire(repo.archive(user.id, id, request).await?)
    }
}
pub async fn mode(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(n): Query<ChannelNegotiation>,
) -> Result<Json<ApiResponse<Value>>, ChannelTransportError> {
    validate_negotiation(n)?;
    let repo = repo(&state);
    if n.personal_channels_version.is_some() {
        wire(repo.mode_negotiated(user.id, n).await?)
    } else {
        wire(repo.mode(user.id).await?)
    }
}
pub async fn session(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(n): Query<ChannelNegotiation>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<Value>>, ChannelTransportError> {
    validate_negotiation(n)?;
    let repo = repo(&state);
    if repo.is_personal_channel(user.id, id).await? {
        wire(ChannelSessionDocument::Personal(
            repo.personal_session(user.id, id, n).await?,
        ))
    } else {
        let session = repo.session(user.id, id).await?;
        if n.personal_channels_version.is_some() {
            wire(ChannelSessionDocument::Finite(session))
        } else {
            wire(session)
        }
    }
}
/// Resolve the client ID from the authenticated registration, never a payload.
pub(crate) async fn authenticated_client_device(
    state: &AppState,
    user: &User,
    device_session_id: Option<Uuid>,
) -> Result<Uuid, ChannelTransportError> {
    let id = device_session_id.ok_or_else(|| {
        AppError::bad_request("channel_registered_device_required")
    })?;
    let device = state
        .auth_facade()
        .get_device_by_id(id)
        .await
        .map_err(crate::handlers::users::map_auth_facade_error)?;
    if device.user_id() != user.id {
        return Err(
            AppError::forbidden("device belongs to another user").into()
        );
    }
    device
        .metadata()
        .get("device_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| {
            AppError::bad_request("channel_registered_device_required").into()
        })
}
fn has_viewing_binding(value: &Value) -> bool {
    match value {
        Value::Object(o) => {
            o.contains_key("viewing_binding")
                || o.values().any(has_viewing_binding)
        }
        Value::Array(a) => a.iter().any(has_viewing_binding),
        _ => false,
    }
}
/// Transport-only option: never serialize it into ChannelNegotiation or the
/// original request's canonical identity. Unknown fields remain rejected.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChannelCommandQuery {
    personal_channels_version: Option<u16>,
    collection_source_version: Option<u16>,
    receipt_only_version: Option<u16>,
}
pub async fn command(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(query): Query<ChannelCommandQuery>,
    Extension(device_session_id): Extension<Option<Uuid>>,
    Json(value): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ChannelTransportError> {
    let n = ChannelNegotiation {
        personal_channels_version: query.personal_channels_version,
        collection_source_version: query.collection_source_version,
    };
    validate_negotiation(n)?;
    if query.receipt_only_version.is_some_and(|v| v != 1) {
        return Err(AppError::conflict(
            "channel_receipt_only_upgrade_required",
        )
        .into());
    }
    let repo = repo(&state);
    let device =
        authenticated_client_device(&state, &user, device_session_id).await?;
    if query.receipt_only_version == Some(1) {
        let response = repo
            .command_receipt_only_authorized(user.id, device, value, n)
            .await
            .map_err(|error| match error {
                MediaError::Conflict(code)
                    if code == "channel_receipt_device_mismatch" =>
                {
                    ChannelTransportError(AppError::forbidden(code))
                }
                error => error.into(),
            })?;
        return wire(response);
    }
    let target = value
        .pointer("/command/channel_id")
        .or_else(|| value.pointer("/command/ticket/channel_id"))
        .or_else(|| value.pointer("/command/observation/ticket/channel_id"))
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok());
    let mut personal = repo.command_targets_personal(user.id, target).await?;
    if !personal {
        if let Some(id) = value
            .get("command_id")
            .and_then(Value::as_str)
            .and_then(|v| Uuid::parse_str(v).ok())
        {
            personal = repo.has_personal_command_receipt(user.id, id).await?;
        }
    }
    if personal && n.personal_channels_version != Some(1) {
        return Err(
            AppError::conflict("channel_personal_upgrade_required").into()
        );
    }
    if has_viewing_binding(&value)
        && (!personal || n.personal_channels_version != Some(1))
    {
        return Err(
            AppError::conflict("channel_personal_binding_required").into()
        );
    }
    if personal {
        let request: PersonalChannelCommandRequest =
            serde_json::from_value(value)
                .map_err(|e| AppError::bad_request(e.to_string()))?;
        if request.device_id != device {
            return Err(AppError::forbidden("channel command device does not match the authenticated device").into());
        }
        let response = repo.personal_command(user.id, request, n).await?;
        wire(NegotiatedChannelCommandResponse {
            mode: response.mode,
            session: response.session.map(ChannelSessionDocument::Personal),
            directive: response
                .directive
                .map(ChannelPlaybackDirective::Personal),
            receipt: response.receipt,
        })
    } else {
        let request: ChannelCommandRequest = serde_json::from_value(value)
            .map_err(|e| AppError::bad_request(e.to_string()))?;
        if request.device_id != device {
            return Err(AppError::forbidden("channel command device does not match the authenticated device").into());
        }
        let command_id = request.command_id;
        let response = repo
            .command_qualified(user.id, request, n.collection_source_version)
            .await?;
        if n.personal_channels_version.is_some() {
            wire(NegotiatedChannelCommandResponse {
                receipt: ChannelCommandReceipt {
                    command_id,
                    mode_revision: response.mode.revision,
                    session_revision: response
                        .session
                        .as_ref()
                        .map(|s| s.revision),
                    replayed: false,
                    directive_current: true,
                },
                mode: response.mode,
                session: response.session.map(ChannelSessionDocument::Finite),
                directive: response
                    .directive
                    .map(ChannelPlaybackDirective::Finite),
            })
        } else {
            wire(response)
        }
    }
}
pub async fn personal_preview(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(n): Query<ChannelNegotiation>,
    Json(request): Json<PersonalChannelPreviewRequest>,
) -> Result<Json<ApiResponse<PersonalChannelPreviewV2>>, ChannelTransportError>
{
    validate_negotiation(n)?;
    Ok(Json(ApiResponse::success(
        repo(&state).personal_preview(user.id, request, n).await?,
    )))
}
pub async fn forecast(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(query): Query<ChannelForecastQuery>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<ChannelForecastV2>>, ChannelTransportError> {
    Ok(Json(ApiResponse::success(
        repo(&state).personal_forecast(user.id, id, query).await?,
    )))
}
pub async fn follow(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(n): Query<ChannelNegotiation>,
    Json(request): Json<FollowChannelRequest>,
) -> Result<Json<ApiResponse<FollowChannelResponse>>, ChannelTransportError> {
    validate_negotiation(n)?;
    Ok(Json(ApiResponse::success(
        repo(&state).follow_series(user.id, request, n).await?,
    )))
}
pub async fn following(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(n): Query<ChannelNegotiation>,
) -> Result<Json<ApiResponse<FollowingResponse>>, ChannelTransportError> {
    validate_negotiation(n)?;
    Ok(Json(ApiResponse::success(
        repo(&state).following(user.id, n).await?,
    )))
}
pub async fn collection_preview(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(negotiation): Query<CollectionSourceNegotiation>,
    Json(request): Json<CollectionChannelPreviewRequest>,
) -> Result<Json<ApiResponse<ChannelPreview>>, AppError> {
    Ok(Json(ApiResponse::success(
        repo(&state)
            .collection_preview(
                user.id,
                request,
                negotiation.collection_source_version,
            )
            .await?,
    )))
}

#[cfg(test)]
mod command_error_tests {
    use super::*;
    #[tokio::test]
    async fn stable_command_error_envelopes_preserve_delivery_certainty() {
        let fixtures: Vec<Value> = serde_json::from_str(include_str!(
            "../../tests/fixtures/channels/command-errors.json"
        ))
        .unwrap();
        for expected in fixtures {
            let status = axum::http::StatusCode::from_u16(
                expected["error"]["status"].as_u64().unwrap() as u16,
            )
            .unwrap();
            let response = ChannelTransportError(AppError::new(
                status,
                expected["error"]["message"].as_str().unwrap(),
            ))
            .into_response();
            assert_eq!(response.status(), status);
            let bytes = axum::body::to_bytes(response.into_body(), 8192)
                .await
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap(),
                expected
            );
        }
        for code in ["channel_retry", "watch_retry"] {
            let response = ChannelTransportError::from(
                MediaError::RetryableTransaction(code),
            )
            .into_response();
            assert_eq!(
                response.status(),
                axum::http::StatusCode::SERVICE_UNAVAILABLE
            );
            let bytes = axum::body::to_bytes(response.into_body(), 8192)
                .await
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap()["error"]["delivery"],
                "rejected"
            );
        }
    }
}
