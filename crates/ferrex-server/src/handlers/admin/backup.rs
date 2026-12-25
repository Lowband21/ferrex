//! Making, keeping and restoring backups.

use crate::infra::{
    app_state::AppState,
    author::{recorded, unrecorded},
    backup,
    config::store,
    errors::{AppError, AppResult},
    lifecycle::{start_again, stream_body},
};
use axum::{
    Extension, Json,
    body::Body,
    extract::{Path, State},
    http::{
        StatusCode,
        header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE},
    },
    response::{IntoResponse, Response},
};
use ferrex_console::backup::{Backups, Why};
use ferrex_core::{
    api::types::ApiResponse,
    domain::{
        server_changes::{Author, Change, Target},
        users::user::User,
    },
};
use futures::TryStreamExt;
use std::{fs, io};
use tokio::io::AsyncWriteExt;
use tracing::{error, info};

type Answer = Json<ApiResponse<Backups>>;

/// All backups and what is going on with them.
pub async fn read(State(state): State<AppState>) -> AppResult<Answer> {
    let store = state.settings_store().clone();
    let backups = state.backups().clone();
    // Another disk can take a while to wake up.
    let view = tokio::task::spawn_blocking(move || backups.view(&store));
    let view = view.await.map_err(|e| AppError::internal(e.to_string()))?;
    Ok(Json(ApiResponse::success(view)))
}

/// Starts to make one. Ask again to see how far it is.
pub async fn make(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
) -> AppResult<Response> {
    if state.backups().is_busy() {
        return Err(AppError::conflict("A backup is already being made"));
    }
    let change =
        Change::new("backup.create", Target::server(), "Started a backup");
    author.record(state.postgres().pool(), change).await?;
    info!(by = user.display_name, "making a backup");
    let making = state.clone();
    tokio::spawn(async move {
        let made = backup::make_and_tell(&making, Why::Asked).await;
        if let Err(error) = made {
            error!("the backup failed: {error:#}");
        }
    });
    let answer = read(State(state)).await?;
    Ok((StatusCode::ACCEPTED, answer).into_response())
}

/// Hands one over, to keep it somewhere else.
pub async fn download(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Path(name): Path<String>,
) -> AppResult<Response> {
    let file = existing(&state, &name)?;
    let file = tokio::fs::File::open(file).await.map_err(files)?;
    let bytes = file.metadata().await.map_err(files)?.len();
    // It changes nothing here, but a copy of everything leaves the server.
    let change = about("backup.download", "Downloaded", &name);
    author.record(state.postgres().pool(), change).await?;
    let headers = [
        (CONTENT_TYPE, "application/x-tar".to_owned()),
        (CONTENT_LENGTH, bytes.to_string()),
        (
            CONTENT_DISPOSITION,
            format!("attachment; filename=\"{name}\""),
        ),
    ];
    let stop = state.context().shutdown_token();
    Ok((headers, stream_body(file, stop)).into_response())
}

/// Takes one from somewhere else.
pub async fn upload(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    body: Body,
) -> AppResult<Answer> {
    let store = state.settings_store().clone();
    let folder = backup::Places::of(&store).folder;
    fs::create_dir_all(&folder).map_err(files)?;
    let new = tempfile::Builder::new()
        .prefix(backup::UPLOADING)
        .tempfile_in(folder)
        .map_err(files)?;
    let mut file = tokio::fs::File::from_std(new.reopen().map_err(files)?);
    let mut pieces = body.into_data_stream();
    while let Some(piece) = pieces.try_next().await.map_err(|error| {
        AppError::bad_request(format!("The upload broke off: {error}"))
    })? {
        file.write_all(&piece).await.map_err(files)?;
    }
    file.sync_all().await.map_err(files)?;
    let taken =
        tokio::task::spawn_blocking(move || backup::take_in(&store, new));
    let name = taken
        .await
        .map_err(|error| AppError::internal(error.to_string()))?
        .map_err(|error| unusable(&error))?;
    let change = about("backup.upload", "Brought in", &name);
    let postgres = state.postgres();
    author
        .record(postgres.pool(), change)
        .await
        .map_err(unrecorded)?;
    read(State(state)).await
}

/// Removes one for good.
pub async fn remove(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Path(name): Path<String>,
) -> AppResult<Answer> {
    let file = existing(&state, &name)?;
    let change = about("backup.delete", "Deleted", &name);
    let gone = recorded(&state, &author, [change], || fs::remove_file(file));
    gone.await?.map_err(files)?;
    info!(name, by = user.display_name, "removed a backup");
    read(State(state)).await
}

/// Puts the server back to how it was then. It starts anew for that, so this
/// is the last answer for a while.
pub async fn restore(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Path(name): Path<String>,
) -> AppResult<Response> {
    existing(&state, &name)?;
    let by = store::Author {
        id: Some(user.id),
        name: user.display_name,
    };
    let change = about("backup.restore", "Began to restore", &name);
    let next = recorded(&state, &author, [change], || {
        backup::restore_next(state.settings_store(), &name, by)
    });
    next.await?.map_err(|error| unusable(&error))?;
    start_again(&state.context().shutdown_token());
    let answer = read(State(state)).await?;
    Ok((StatusCode::ACCEPTED, answer).into_response())
}

/// For the record of changes.
fn about(action: &'static str, words: &str, name: &str) -> Change {
    let summary = format!("{words} the backup {name}");
    Change::new(action, Target::backup(name), summary)
}

fn existing(state: &AppState, name: &str) -> AppResult<std::path::PathBuf> {
    backup::file(state.settings_store(), name)
        .ok_or_else(|| AppError::not_found("There is no such backup"))
}

fn unusable(error: &anyhow::Error) -> AppError {
    AppError::new(StatusCode::UNPROCESSABLE_ENTITY, format!("{error:#}"))
}

fn files(error: io::Error) -> AppError {
    let message = format!("The backup folder cannot be used: {error}");
    AppError::new(StatusCode::INSUFFICIENT_STORAGE, message)
}
