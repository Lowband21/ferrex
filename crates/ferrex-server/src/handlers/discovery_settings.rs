//! Admin-only durable server Discovery routing, with bounded read-only admission checks.
use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
    settings,
};
use axum::{
    Extension, Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
};
use ferrex_core::{
    api::types::{ApiResponse, discovery_settings::*},
    application::intelligence_runtime::IntelligenceRunManager,
    domain::{
        intelligence::IntelligenceProviderError, server_changes::Author,
        users::user::User,
    },
    infra::intelligence::QwenDiscovery,
};
use ferrex_settings::catalog::discovery::MODEL;

fn provider_error(error: IntelligenceProviderError) -> AppError {
    use IntelligenceProviderError::*;
    let (status, message) = match error {
        InvalidRequest { .. }
        | ModelUnavailable { .. }
        | ProviderRejectedOptions { .. } => (
            StatusCode::BAD_REQUEST,
            "The model/provider is unavailable or does not support Discovery's required tools, structured output and bounded pricing.",
        ),
        NotConfigured { .. } => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Hosted Discovery is disabled or its server credential and budget configuration are unavailable.",
        ),
        Timeout { .. } => (
            StatusCode::GATEWAY_TIMEOUT,
            "Model capability validation timed out. The previous setting remains active.",
        ),
        RateLimited { .. } => (
            StatusCode::TOO_MANY_REQUESTS,
            "Model capability validation is rate limited. Try again later.",
        ),
        Unavailable { .. } => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Model capabilities could not be checked. The previous setting remains active.",
        ),
        _ => (
            StatusCode::BAD_GATEWAY,
            "Model capability validation failed. Check the server's provider configuration.",
        ),
    };
    AppError::new(status, message)
}
/// What was chosen, unless the workstation's own model answers everything.
fn chosen(state: &AppState) -> Option<DiscoveryModelOverride> {
    if QwenDiscovery::configured() {
        return None;
    }
    settings::discovery_model(&state.settings())
}

fn answer(
    state: &AppState,
    effective: DiscoveryEffectiveModels,
) -> Json<ApiResponse<DiscoveryModelSettingsResponse>> {
    let store = state.settings_store();
    let last = store.history(Some(MODEL.name())).into_iter().next();
    Json(ApiResponse::success(DiscoveryModelSettingsResponse {
        version: 1,
        revision: i64::try_from(store.revision()).unwrap_or(i64::MAX),
        enabled: state.discovery_runtime().is_some(),
        model_override: chosen(state),
        effective,
        updated_at: last.map(|entry| entry.at),
    }))
}

pub async fn get_model_settings(
    State(state): State<AppState>,
    Extension(_admin): Extension<User>,
) -> AppResult<Json<ApiResponse<DiscoveryModelSettingsResponse>>> {
    let effective = match state.discovery_runtime() {
        Some(runtime) => runtime.discovery_effective_models(),
        None => IntelligenceRunManager::discovery_environment_models(),
    };
    Ok(answer(&state, effective.map_err(provider_error)?))
}

pub async fn update_model_settings(
    State(state): State<AppState>,
    Extension(admin): Extension<User>,
    Extension(author): Extension<Author>,
    request: Result<Json<DiscoveryModelSettingsUpdate>, JsonRejection>,
) -> AppResult<Json<ApiResponse<DiscoveryModelSettingsResponse>>> {
    if QwenDiscovery::configured() {
        return Err(AppError::conflict(
            "Discovery is pinned to the workstation Qwen4 service.",
        ));
    }
    let Json(request)=request.map_err(|rejection| AppError::new(rejection.status(),"Invalid Discovery settings request. Supply a revision and an explicit override object or null."))?;
    request.validate().map_err(AppError::bad_request)?;
    let _guard = state.discovery_model_settings_lock.lock().await;
    let seen = u64::try_from(request.expected_revision).unwrap_or_default();
    if state.settings_store().revision() != seen {
        return Err(AppError::conflict(
            "Discovery settings changed. Reload before saving.",
        ));
    }
    let runtime = state.discovery_runtime().ok_or_else(|| {
        AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "Hosted Discovery is disabled.",
        )
    })?;
    let wanted = request.model_override.as_ref();
    let prepared = runtime
        .prepare_discovery_model_settings(wanted)
        .map_err(provider_error)?;
    prepared.validate().await.map_err(provider_error)?;
    let effective = prepared.effective().map_err(provider_error)?;
    let changes = settings::discovery_changes(wanted);
    settings::change(&state, Some(seen), &changes, &admin, &author).await??;
    Ok(answer(&state, effective))
}
