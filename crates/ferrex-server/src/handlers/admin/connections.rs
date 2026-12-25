//! Other programs that work with the server.

use crate::infra::{
    app_state::AppState,
    author::unrecorded,
    config::store::Author,
    connections::keys::{Use, administrators},
    errors::AppResult,
};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use chrono::{DateTime, SecondsFormat, Utc};
use ferrex_console::connections::{Connections, Key, Used, WantedKey};
use ferrex_core::{
    api::types::ApiResponse,
    domain::{
        server_changes::{self, Change, Target as About},
        users::user::User,
    },
};
use serde_json::json;
use tracing::info;

type Answer = AppResult<Json<ApiResponse<Connections>>>;

/// Everything that is connected. Nothing secret is part of it.
pub async fn read(State(state): State<AppState>) -> Answer {
    let all = state.connections();
    let postgres = state.postgres();
    let administrators = administrators(postgres.pool()).await?;
    let mut keys: Vec<Key> = all
        .now()
        .keys
        .iter()
        .map(|(id, key)| Key {
            id: id.clone(),
            name: key.name.clone(),
            may: key.may,
            made_at: key.made_at.map(said),
            made_by: key.made_by.as_ref().map(|by| by.name.clone()),
            used: all.last_use(id).map(used),
            problem: key.problem(&administrators),
        })
        .collect();
    keys.sort_by_key(|key| key.name.to_lowercase());
    let file = all.path().display().to_string();
    Ok(Json(ApiResponse::success(Connections { file, keys })))
}

fn used(how: Use) -> Used {
    Used {
        at: said(how.at),
        from: how.from.map(|from| from.to_string()),
        by: how.by,
    }
}

fn said(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Makes a key for another program. The answer has it for the only time.
pub async fn make_key(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<server_changes::Author>,
    Json(wanted): Json<WantedKey>,
) -> AppResult<Response> {
    let by = Author {
        id: Some(user.id),
        name: user.display_name.clone(),
    };
    let made = state.connections().make_key(&wanted, by)?;
    info!(id = made.id, may = ?wanted.may, by = user.display_name, "made a key");
    let name = wanted.name.trim();
    let words = format!("Made the key {name}");
    let key = About::key(&made.id, name);
    let change = Change::new("connection.make_key", key, words)
        .after(json!({ "opens": wanted.may.title() }));
    record(&state, &author, change).await?;
    Ok((StatusCode::CREATED, Json(ApiResponse::success(made))).into_response())
}

/// Revokes a key.
pub async fn revoke_key(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<server_changes::Author>,
    Path(id): Path<String>,
) -> Answer {
    let key = state.connections().revoke_key(&id)?;
    info!(id, name = key.name, by = user.display_name, "revoked a key");
    let words = format!("Revoked the key {}", key.name);
    let key = About::key(&id, &key.name);
    let change = Change::new("connection.revoke_key", key, words);
    record(&state, &author, change).await?;
    read(State(state)).await
}

/// Puts on record what is done already. These changes are made in a file and
/// in other programs, so no transaction can hold them back.
async fn record(
    state: &AppState,
    author: &server_changes::Author,
    change: Change,
) -> AppResult<()> {
    let recorded = author.record(state.postgres().pool(), change).await;
    recorded.map_err(unrecorded)
}
