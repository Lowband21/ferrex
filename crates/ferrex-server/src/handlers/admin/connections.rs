//! Other programs that work with the server.

use crate::infra::{
    app_state::AppState,
    author::unrecorded,
    config::store::Author,
    connections::{
        self,
        keys::{Use, administrators},
    },
    errors::AppResult,
};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use chrono::{DateTime, SecondsFormat, Utc};
use ferrex_console::connections::{
    Connections, Key, Target, Trial, Used, WantedKey, WantedTarget,
};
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
    let view = Connections {
        file: all.path().display().to_string(),
        keys,
        targets: targets(all),
    };
    Ok(Json(ApiResponse::success(view)))
}

fn targets(all: &connections::Connections) -> Vec<Target> {
    let now = all.now();
    let mut targets: Vec<Target> = now
        .targets
        .iter()
        .map(|(id, target)| {
            let (delivery, waiting) = all.delivery(id);
            Target {
                id: id.clone(),
                name: target.name.clone(),
                by: target.by,
                address: target.shown_address(),
                user: target.user.clone(),
                has_password: !target.password.is_empty(),
                from: target.from.clone(),
                to: target.to.clone(),
                wants: target.wants.iter().copied().collect(),
                arrived_at: delivery.arrived_at.map(said),
                waiting,
                problem: delivery.trouble.map(|trouble| trouble.why),
            }
        })
        .collect();
    targets.sort_by_key(|target| target.name.to_lowercase());
    targets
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

/// Adds a place that messages go to.
pub async fn add_target(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<server_changes::Author>,
    Json(wanted): Json<WantedTarget>,
) -> Answer {
    let (name, by) = (wanted.name.trim().to_owned(), wanted.by);
    let id = state.connections().add_target(wanted)?;
    info!(
        id,
        name,
        ?by,
        who = user.display_name,
        "messages go somewhere new"
    );
    let words = format!("Added {name}, a place for messages");
    let place = About::connection(&id, &name);
    let change = Change::new("connection.create", place, words)
        .after(json!({ "through": by.title() }));
    record(&state, &author, change).await?;
    read(State(state)).await
}

/// Changes one.
pub async fn change_target(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<server_changes::Author>,
    Path(id): Path<String>,
    Json(wanted): Json<WantedTarget>,
) -> Answer {
    let name = wanted.name.trim().to_owned();
    state.connections().change_target(&id, wanted)?;
    info!(id, who = user.display_name, "changed where messages go");
    let words = format!("Changed {name}, a place for messages");
    let place = About::connection(&id, &name);
    let change = Change::new("connection.update", place, words);
    record(&state, &author, change).await?;
    read(State(state)).await
}

/// Removes one.
pub async fn remove_target(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<server_changes::Author>,
    Path(id): Path<String>,
) -> Answer {
    let target = state.connections().remove_target(&id)?;
    let name = target.name;
    info!(
        id,
        name,
        who = user.display_name,
        "no messages go there any more"
    );
    let words = format!("Deleted {name}, a place for messages");
    let place = About::connection(&id, &name);
    let change = Change::new("connection.delete", place, words);
    record(&state, &author, change).await?;
    read(State(state)).await
}

/// Sends a message, and says exactly why if it does not arrive.
pub async fn try_target(
    State(state): State<AppState>,
    Json(trial): Json<Trial>,
) -> Answer {
    let Trial { id, target } = trial;
    state
        .connections()
        .try_target(id.as_deref(), target)
        .await?;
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
