//! Everybody with an account, in one answer.

use crate::infra::{app_state::AppState, errors::AppResult};
use axum::{Extension, Json, extract::State};
use chrono::{DateTime, SecondsFormat, Utc};
use ferrex_console::people::{Account, Device, Library, People, Role};
use ferrex_core::{
    api::types::ApiResponse, database::repositories::people as stored,
    domain::users::user::User,
};

/// Accounts with their roles, what they see and their devices.
pub async fn everybody(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> AppResult<Json<ApiResponse<People>>> {
    let pool = state.postgres().pool().clone();
    let mut devices = stored::devices(&pool).await?;
    let accounts = stored::accounts(&pool).await?;
    let accounts = accounts.into_iter().map(|one| {
        let theirs = devices.extract_if(.., |device| device.account == one.id);
        let devices = theirs.map(|device| Device {
            id: device.id,
            name: device.name,
            platform: device.platform,
            version: device.version,
            seen_at: written(device.seen_at),
        });
        Account {
            you: one.id == user.id,
            id: one.id,
            username: one.username,
            name: one.name,
            active: one.active,
            created_at: written(one.created_at),
            seen_at: one.seen_at.map(written),
            roles: one.roles,
            libraries: (!one.everything).then_some(one.libraries),
            devices: devices.collect(),
        }
    });
    let accounts = accounts.collect();
    let roles = stored::roles(&pool).await?.into_iter().map(|one| Role {
        id: one.id,
        name: one.name,
        help: one.help,
    });
    let libraries = stored::libraries(&pool, user.id).await?;
    let libraries = libraries.into_iter().map(|one| Library {
        id: one.id,
        name: one.name,
    });
    Ok(Json(ApiResponse::success(People {
        accounts,
        roles: roles.collect(),
        libraries: libraries.collect(),
    })))
}

fn written(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}
