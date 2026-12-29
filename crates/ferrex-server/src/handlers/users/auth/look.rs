//! How the apps of an account look.
//!
//! Somebody chooses it in the desktop app. The apps for phones and
//! televisions follow it.

use crate::{
    handlers::users::UserService,
    infra::{
        app_state::AppState,
        errors::{AppError, AppResult},
    },
};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::header::{CACHE_CONTROL, CONTENT_TYPE},
    response::{IntoResponse, Response},
};
use ferrex_core::{api::types::ApiResponse, domain::users::user::User};
use ferrex_design::look::{AccountLook, Choice, Look};
use serde_json::Value;

pub async fn get_look(
    Extension(user): Extension<User>,
) -> Json<ApiResponse<AccountLook>> {
    Json(ApiResponse::success(read(user.preferences.look).into()))
}

/// Answers with the one that was chosen last. It can be another one.
pub async fn set_look(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(choice): Json<Choice>,
) -> AppResult<Json<ApiResponse<AccountLook>>> {
    let look =
        serde_json::to_value(choice.chosen.valid()).map_err(|error| {
            AppError::internal_logged("The look could not be saved", error)
        })?;
    let kept = UserService::new(&state)
        .set_look(user.id, look, choice.seconds_ago)
        .await?;
    Ok(Json(ApiResponse::success(read(Some(kept)).into())))
}

/// The picture behind the pages, under the name that came with the look.
pub async fn get_picture(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(name): Path<String>,
) -> AppResult<Response> {
    let look = read(user.preferences.look).unwrap_or_default();
    if look.picture() != name {
        return Err(AppError::not_found("The look has another picture now"));
    }
    let painter = state.context().painter();
    let picture = painter.picture(user.id, look).await.map_err(|error| {
        AppError::internal_logged("The picture could not be painted", error)
    })?;
    let headers = [
        (CONTENT_TYPE, "image/png"),
        (CACHE_CONTROL, "private, max-age=31536000, immutable"),
    ];
    Ok((headers, picture).into_response())
}

/// Nothing if nobody has chosen one, or if only a newer version can read it.
fn read(kept: Option<Value>) -> Option<Look> {
    serde_json::from_value(kept?).map(Look::valid).ok()
}
