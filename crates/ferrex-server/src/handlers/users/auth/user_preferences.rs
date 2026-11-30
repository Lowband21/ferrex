use crate::handlers::users::UserService;
use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
};
use axum::{Extension, Json, extract::State};
use ferrex_core::api::types::playback_defaults::SubtitleMode;
use ferrex_core::domain::users::auth::domain::value_objects::SessionScope;
use ferrex_core::{api::types::ApiResponse, domain::users::user::User};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Request to update user preferences
#[derive(Debug, Deserialize)]
pub struct UpdatePreferencesRequest {
    pub auto_login_enabled: Option<bool>,
    pub subtitle_mode: Option<SubtitleMode>,
}

/// Response with updated preferences
#[derive(Debug, Serialize)]
pub struct PreferencesResponse {
    pub auto_login_enabled: bool,
    pub subtitle_mode: SubtitleMode,
}

/// Update user preferences
pub async fn update_preferences(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(_device_id): Extension<Option<Uuid>>,
    Extension(scope): Extension<SessionScope>,
    Json(request): Json<UpdatePreferencesRequest>,
) -> AppResult<Json<ApiResponse<PreferencesResponse>>> {
    // PIN viewers can change playback behavior, but account/device security
    // still needs a password session. Reject mixed writes before changing anything.
    if scope != SessionScope::Full
        && (request.auto_login_enabled.is_some()
            || request.subtitle_mode.is_none())
    {
        return Err(AppError::forbidden(
            "A password sign-in is required to change account preferences",
        ));
    }
    let mut subtitle_mode =
        user.preferences.subtitle_preferences.effective_mode();
    if let Some(mode) = request.subtitle_mode {
        UserService::new(&state)
            .set_subtitle_mode(user.id, mode)
            .await?;
        subtitle_mode = mode;
    }
    let mut auto_login_enabled = user.preferences.auto_login_enabled;
    // Write only the preference, on the row as it is now: the middleware's
    // copy of the user may predate a concurrent deactivation or profile edit.
    if let Some(enabled) = request.auto_login_enabled {
        UserService::new(&state)
            .set_auto_login_enabled(user.id, enabled)
            .await?;
        auto_login_enabled = enabled;
    }

    Ok(Json(ApiResponse::success(PreferencesResponse {
        auto_login_enabled,
        subtitle_mode,
    })))
}

/// Get user preferences
pub async fn get_preferences(
    State(_state): State<AppState>,
    Extension(user): Extension<User>,
) -> AppResult<Json<ApiResponse<PreferencesResponse>>> {
    Ok(Json(ApiResponse::success(PreferencesResponse {
        auto_login_enabled: user.preferences.auto_login_enabled,
        subtitle_mode: user.preferences.subtitle_preferences.effective_mode(),
    })))
}
