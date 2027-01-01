//! Live TV uses the ordinary authenticated content surface. A media decoder
//! gets only the expiring presentation token bound to this viewer and login.
use crate::{
    handlers::users::auth::middleware::ValidatedAuthSessionContext,
    infra::{
        app_state::AppState,
        broadcast::Service,
        errors::{AppError, AppResult},
    },
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::Utc;
use ferrex_core::{
    api::types::{ApiResponse, broadcast::*},
    domain::{
        content_access::AuthorizedCorpus,
        users::auth::domain::value_objects::SessionScope,
        users::rbac::{
            UserPermissions,
            permissions::{LIBRARIES_UPDATE, MEDIA_STREAM},
        },
    },
};
use serde::Deserialize;
use uuid::Uuid;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/live/guide", get(guide))
        .route("/api/v1/live/recordings", get(recordings).post(command))
        .route("/api/v1/live/screens", post(tune))
        .route("/api/v1/live/screens/{id}", post(renew).delete(close))
        .layer(DefaultBodyLimit::max(32 * 1024))
}

fn check(permissions: &UserPermissions) -> AppResult<()> {
    if !permissions.allows(MEDIA_STREAM) {
        return Err(AppError::forbidden("This account cannot play video"));
    }
    Ok(())
}

async fn service(
    state: &AppState,
) -> AppResult<tokio::sync::RwLockReadGuard<'_, Service>> {
    state.broadcast.get().await.ok_or_else(|| {
        AppError::not_found("Live TV is not configured on this server")
    })
}

async fn guide(
    Extension(scope): Extension<SessionScope>,
    State(state): State<AppState>,
    Extension(perms): Extension<UserPermissions>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Query(query): Query<GuideQuery>,
) -> AppResult<Json<ApiResponse<Guide>>> {
    check(&perms)?;
    let now = Utc::now().timestamp();
    let mut guide = match state.broadcast.get().await {
        Some(live) => live.guide(&corpus, query, now).await?,
        None => Guide {
            version: 1,
            now,
            start: now,
            end: now + 14400,
            total: 0,
            initializing: false,
            recordings_available: false,
            read_only: false,
            checks_airing: true,
            channels: vec![],
            sources: vec![],
        },
    };
    // Source grants describe the account. A viewing-only session cannot
    // use its recording or preference grants until a full login.
    if scope != SessionScope::Full {
        guide.read_only = true;
        for source in &mut guide.sources {
            source.can_record = false;
        }
    }
    Ok(Json(ApiResponse::success(guide)))
}

async fn recordings(
    Extension(scope): Extension<SessionScope>,
    State(state): State<AppState>,
    Extension(perms): Extension<UserPermissions>,
    Extension(corpus): Extension<AuthorizedCorpus>,
) -> AppResult<Json<ApiResponse<Recorder>>> {
    check(&perms)?;
    let mut body = service(&state)
        .await?
        .recorder(
            &corpus,
            Utc::now().timestamp(),
            perms.allows(LIBRARIES_UPDATE),
        )
        .await?;
    if scope != SessionScope::Full {
        body.read_only = true;
        body.destinations.clear();
        body.choices.clear();
    }
    Ok(Json(ApiResponse::success(body)))
}

async fn command(
    State(state): State<AppState>,
    Extension(perms): Extension<UserPermissions>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<Command>,
) -> AppResult<Json<ApiResponse<Recorder>>> {
    check(&perms)?;
    let now = Utc::now().timestamp();
    let live = service(&state).await?;
    let may_update = perms.allows(LIBRARIES_UPDATE);
    let saved_rule = live.command(&corpus, request, now, may_update).await?;
    let mut response = live.recorder(&corpus, now, may_update).await?;
    response.saved_rule = saved_rule;
    Ok(Json(ApiResponse::success(response)))
}

async fn grant(
    state: &AppState,
    headers: &HeaderMap,
    auth: ValidatedAuthSessionContext,
    owner: Uuid,
    id: Uuid,
) -> AppResult<String> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .ok_or_else(|| AppError::unauthorized("Sign in to watch TV"))?;
    state
        .auth_service()
        .issue_playback_credential(owner, auth.session_id, token, id)
        .await
        .map(|grant| grant.value)
        .map_err(|_| AppError::unauthorized("Refresh your session to watch TV"))
}

#[derive(Default, Deserialize)]
struct Delivery {
    /// Only this screen needs a compatible presentation. The tuner and
    /// recordings retain the administrator's source-wide capture mode.
    #[serde(default)]
    compatible: bool,
}

async fn tune(
    State(state): State<AppState>,
    Query(delivery): Query<Delivery>,
    Extension(perms): Extension<UserPermissions>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(auth): Extension<ValidatedAuthSessionContext>,
    headers: HeaderMap,
    Json(target): Json<Tune>,
) -> AppResult<Response> {
    check(&perms)?;
    let live = service(&state).await?;
    let id = Uuid::new_v4();
    let credential =
        grant(&state, &headers, auth, corpus.account_id(), id).await?;
    let screen = match target {
        Tune::Channel { .. } => {
            live.open(&corpus, id, target, credential, delivery.compatible)
                .await?
        }
        Tune::Recording { recording } => {
            live.open_recording(
                &corpus,
                id,
                recording,
                credential,
                delivery.compatible,
            )
            .await?
        }
    };
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(ApiResponse::success(screen)),
    )
        .into_response())
}

#[derive(Deserialize)]
struct Observation {
    position_ms: Option<u64>,
}

async fn renew(
    Extension(scope): Extension<SessionScope>,
    Query(observation): Query<Observation>,
    State(state): State<AppState>,
    Extension(perms): Extension<UserPermissions>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(auth): Extension<ValidatedAuthSessionContext>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<Reception>>> {
    check(&perms)?;
    let live = service(&state).await?;
    live.check_screen(&corpus, id)?;
    let credential =
        grant(&state, &headers, auth, corpus.account_id(), id).await?;
    let mut reception = live.renew(&corpus, id, credential).await?;
    if scope != SessionScope::Full
        && let Some(air) = &mut reception.air
    {
        air.can_record = false;
    }
    live.observe_position(&corpus, id, observation.position_ms);
    Ok(Json(ApiResponse::success(reception)))
}

async fn close(
    Query(observation): Query<Observation>,
    Extension(perms): Extension<UserPermissions>,
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let live = service(&state).await?;
    if perms.allows(MEDIA_STREAM) {
        live.observe_position(&corpus, id, observation.position_ms);
    }
    live.close(corpus.account_id(), id);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub(crate) struct Ticket {
    key: Uuid,
    cursor: Option<u64>,
}

pub(crate) async fn delivery(
    State(state): State<AppState>,
    Path((id, name)): Path<(Uuid, String)>,
    Query(ticket): Query<Ticket>,
) -> AppResult<Response> {
    service(&state)
        .await?
        .deliver(&state, id, ticket.key, &name, ticket.cursor)
        .await
}
