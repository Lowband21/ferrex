//! Admin-only durable server Discovery routing, with bounded read-only admission checks.
use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
};
use axum::{
    Extension, Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
};
use ferrex_core::{
    api::types::{ApiResponse, discovery_settings::*},
    application::intelligence_runtime::IntelligenceRunManager,
    database::repositories::discovery_settings::DiscoveryModelSettingsRepository,
    domain::{intelligence::IntelligenceProviderError, users::user::User},
};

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
fn repository(state: &AppState) -> DiscoveryModelSettingsRepository {
    DiscoveryModelSettingsRepository::new(state.postgres().pool().clone())
}
pub async fn get_model_settings(
    State(state): State<AppState>,
    Extension(_admin): Extension<User>,
) -> AppResult<Json<ApiResponse<DiscoveryModelSettingsResponse>>> {
    let _guard = state.discovery_model_settings_lock.lock().await;
    let mut stored = repository(&state).get().await?;
    if ferrex_core::infra::intelligence::QwenDiscovery::configured() {
        stored.model_override = None;
    }
    let runtime = state.discovery_runtime();
    let effective = match &stored.model_override {
        Some(value) => DiscoveryEffectiveModels {
            planning: value.clone(),
            selection: value.clone(),
            research: value.clone(),
        },
        None => IntelligenceRunManager::discovery_environment_models()
            .map_err(provider_error)?,
    };
    if let Some(runtime) = &runtime {
        // Readback also reconciles a durable commit whose acknowledgement was lost.
        // It publishes the retained value, never retries the original SQL mutation.
        if runtime
            .discovery_effective_models()
            .map_err(provider_error)?
            != effective
        {
            let prepared = runtime
                .prepare_discovery_model_settings(
                    stored.model_override.as_ref(),
                )
                .map_err(provider_error)?;
            runtime.apply_discovery_model_settings(prepared);
        }
    }
    Ok(Json(ApiResponse::success(DiscoveryModelSettingsResponse {
        version: 1,
        revision: stored.revision,
        enabled: runtime.is_some(),
        model_override: stored.model_override,
        effective,
        updated_at: stored.updated_at,
    })))
}
pub async fn update_model_settings(
    State(state): State<AppState>,
    Extension(admin): Extension<User>,
    request: Result<Json<DiscoveryModelSettingsUpdate>, JsonRejection>,
) -> AppResult<Json<ApiResponse<DiscoveryModelSettingsResponse>>> {
    if ferrex_core::infra::intelligence::QwenDiscovery::configured() {
        return Err(AppError::conflict(
            "Discovery is pinned to the workstation Qwen4 service.",
        ));
    }
    let Json(request)=request.map_err(|rejection| AppError::new(rejection.status(),"Invalid Discovery settings request. Supply a revision and an explicit override object or null."))?;
    request.validate().map_err(AppError::bad_request)?;
    let _guard = state.discovery_model_settings_lock.lock().await;
    let repository = repository(&state);
    let before = repository.get().await?;
    if before.revision != request.expected_revision {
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
    let prepared = runtime
        .prepare_discovery_model_settings(request.model_override.as_ref())
        .map_err(provider_error)?;
    prepared.validate().await.map_err(provider_error)?;
    let effective = prepared.effective().map_err(provider_error)?;
    let stored = repository
        .compare_and_set(
            request.expected_revision,
            request.model_override.as_ref(),
            admin.id,
        )
        .await?;
    // No fallible work or await between positive commit and routing publication.
    runtime.apply_discovery_model_settings(prepared);
    Ok(Json(ApiResponse::success(DiscoveryModelSettingsResponse {
        version: 1,
        revision: stored.revision,
        enabled: true,
        model_override: stored.model_override,
        effective,
        updated_at: stored.updated_at,
    })))
}
