//! Looking at what works in the background, and having it done again.

use crate::infra::{
    app_state::AppState,
    author::recorded,
    day,
    errors::{AppError, AppResult},
    jobs::{self, Then},
    regular::Task,
};
use axum::{
    Extension, Json,
    extract::{Path, State},
};
use ferrex_console::{
    day::Day,
    jobs::{Jobs, Which},
};
use ferrex_core::{
    api::types::ApiResponse,
    domain::{
        content_access::AuthorizedCorpus,
        server_changes::{Author, Change, Target},
        users::user::User,
    },
    types::LibraryId,
};
use tracing::info;

type Answer = AppResult<Json<ApiResponse<Jobs>>>;

/// Everything that is going on.
pub async fn read(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Answer {
    let jobs = jobs::read(&state, user.id).await.map_err(|error| {
        AppError::internal_logged("The jobs cannot be read", error)
    })?;
    Ok(Json(ApiResponse::success(jobs)))
}

/// What the server did in the last 24 hours.
pub async fn last_day(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> AppResult<Json<ApiResponse<Day>>> {
    let day = day::read(&state, user.id).await.map_err(|error| {
        AppError::internal_logged("The last day cannot be read", error)
    })?;
    Ok(Json(ApiResponse::success(day)))
}

/// Has a group of failed work done once more.
pub async fn try_again(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(which): Json<Which>,
) -> Answer {
    let then = Then::TryAgain;
    deal_with(state, user, author, corpus, which, then).await
}

/// Forgets a group of failed work.
pub async fn forget(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(which): Json<Which>,
) -> Answer {
    deal_with(state, user, author, corpus, which, Then::Forget).await
}

async fn deal_with(
    state: AppState,
    user: User,
    author: Author,
    corpus: AuthorizedCorpus,
    which: Which,
    then: Then,
) -> Answer {
    let gone = || AppError::not_found("None of them is there any more");
    let library = which.library.parse().map_err(|_| gone())?;
    if !corpus.permits_library(LibraryId(library)) {
        return Err(gone());
    }
    let postgres = state.postgres();
    let count = jobs::deal_with(postgres.pool(), &which, then, &author).await;
    let count = count.map_err(|error| {
        AppError::internal_logged("The jobs cannot be changed", error)
    })?;
    if count == 0 {
        return Err(gone());
    }
    let (what, by) = (jobs::say(&which), &user.display_name);
    match then {
        Then::TryAgain => info!(count, by, "trying again. {what}"),
        Then::Forget => info!(count, by, "forgot failed work. {what}"),
    }
    read(State(state), Extension(user)).await
}

/// Does one of the regular tasks now.
pub async fn run(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Path(task): Path<String>,
) -> Answer {
    let task = Task::named(&task)
        .ok_or_else(|| AppError::not_found("There is no such task"))?;
    let (name, title) = (task.name(), task.title());
    let summary = format!("Had the task {title} done");
    let change = Change::new("task.run", Target::task(name, title), summary);
    let run = recorded(&state, &author, [change], async {
        let running = AppError::conflict("It is running already");
        state.regular().run(task).then_some(()).ok_or(running)
    });
    run.await??;
    info!(?task, by = user.display_name, "doing a regular task now");
    read(State(state), Extension(user)).await
}
