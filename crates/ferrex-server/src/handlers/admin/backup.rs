//! Making, keeping and restoring backups.

use crate::infra::{
    app_state::AppState,
    author::{recorded, unrecorded},
    backup::{
        self, Places, missed,
        nothing::{self, Refused},
    },
    config::store,
    demo_mode,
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
use ferrex_console::backup::{Backups, StartedFromNothing, Why};
use ferrex_core::{
    api::types::ApiResponse,
    domain::{
        server_changes::{Author, Change, Target},
        users::user::User,
    },
};
use futures::TryStreamExt;
use std::{fs, io};
use tokio::{io::AsyncWriteExt, task::spawn_blocking};
use tracing::{error, info, warn};

type Answer = Json<ApiResponse<Backups>>;

/// All backups and what is going on with them.
pub async fn read(State(state): State<AppState>) -> AppResult<Answer> {
    let store = state.settings_store().clone();
    let backups = state.backups().clone();
    // Another disk can take a while to wake up.
    let view = spawn_blocking(move || backups.view(&store));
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
    let folder = Places::of(&store).folder;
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
    let taken = spawn_blocking(move || backup::take_in(&store, new));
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
    let places = Places::of(state.settings_store());
    let change = about("backup.delete", "Deleted", &name);
    let gone = recorded(&state, &author, [change], async {
        let gone = spawn_blocking(move || {
            fs::remove_file(file)?;
            // Nobody misses one that was removed on purpose.
            missed::remember(&places);
            io::Result::Ok(())
        });
        gone.await?
    });
    gone.await?.map_err(files)?;
    info!(name, by = user.display_name, "removed a backup");
    read(State(state)).await
}

/// Goes on with what is there now, without the backups that are missing.
pub async fn go_on(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
) -> AppResult<Answer> {
    let home = state.settings_store().home().to_owned();
    // If nothing is missing any more, there is nothing to do.
    if let Some(name) = missed::name(&home) {
        let change = about("backup.give_up", "Went on without", &name);
        let done = recorded(&state, &author, [change], async {
            spawn_blocking(move || missed::give_up(&home)).await?
        });
        done.await?.map_err(|error| {
            let what = "The server cannot write to its own folder";
            AppError::internal_logged(what, error)
        })?;
        info!(name, by = user.display_name, "went on without a backup");
        state.needs().soon();
    }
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
    let server = state.clone();
    let next = recorded(&state, &author, [change], async {
        let next = spawn_blocking(move || {
            let chosen = &server.config().auth;
            backup::restore_next(server.settings_store(), chosen, &name, by)
        });
        next.await?
    });
    next.await?.map_err(|error| unusable(&error))?;
    start_again(&state).await;
    let answer = read(State(state)).await?;
    Ok((StatusCode::ACCEPTED, answer).into_response())
}

/// For the record of changes.
fn about(action: &'static str, words: &str, name: &str) -> Change {
    let summary = format!("{words} the backup {name}");
    Change::new(action, Target::backup(name), summary)
}

/// Deletes every account, every library and everything that anybody did. The
/// server starts anew after that, and waits for its first administrator.
pub async fn start_from_nothing(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
) -> AppResult<Json<ApiResponse<StartedFromNothing>>> {
    let gone = delete_all(&state, &user, author).await?;
    let backup::Made { name, holds } = gone;
    let message = format!(
        "Every account and library is gone, and {name} has them. The \
         settings stay, because they belong to this machine. The server \
         starts again and asks for its first administrator."
    );
    let gone = StartedFromNothing {
        backup: name,
        had: holds,
    };
    let mut answer = ApiResponse::success(gone);
    answer.message = Some(message);
    Ok(Json(answer))
}

/// What an older app asks for with another address is the same.
pub(super) async fn delete_all(
    state: &AppState,
    user: &User,
    author: Author,
) -> AppResult<backup::Made> {
    may_reset(state, user).await?;
    if demo_mode::is_demo_mode(state) {
        return Err(AppError::conflict("The demo has a reset of its own"));
    }
    info!(by = user.display_name, "starting from nothing");
    let gone = nothing::start_from_nothing(state, author).await;
    gone.map_err(|refused| {
        let status = match &refused {
            Refused::Busy | Refused::Files(_) => StatusCode::CONFLICT,
            Refused::NoBackup(_) => StatusCode::INSUFFICIENT_STORAGE,
            Refused::Database(_) | Refused::Broken(_) => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        warn!("{refused}");
        AppError::new(status, refused.to_string())
    })
}

/// An administrator can give somebody else the right to do this. They have to
/// see every library for it, since all of them go.
pub(super) async fn may_reset(state: &AppState, user: &User) -> AppResult<()> {
    let unknown =
        |error| AppError::internal_logged("Cannot look up your rights", error);
    let work = state.unit_of_work();
    let rights = work.rbac.get_user_permissions(user.id).await;
    let rights = rights.map_err(unknown)?;
    let sees_all = work.content_access.can_read_all_libraries(user.id).await;
    let given = rights.has_permission("server:reset_database")
        && sees_all.map_err(unknown)?;
    if given || rights.has_role("admin") {
        return Ok(());
    }
    Err(AppError::forbidden("You may not delete everything here"))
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
