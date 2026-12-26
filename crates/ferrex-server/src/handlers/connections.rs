//! Connections uses ordinary catalog access. Neither endpoint starts a
//! Discovery run or sends a viewer's choices to a metadata provider.
use crate::infra::{app_state::AppState, demo_mode, errors::AppResult};
use axum::{Extension, Json, extract::State};
use ferrex_core::{
    api::{
        ApiResponse,
        types::connections::{
            ConnectionRequest, ConnectionResponse, ConnectionView,
            InterestUpdate,
        },
    },
    domain::{
        content_access::AuthorizedCorpus,
        users::auth::domain::value_objects::SessionScope,
    },
    error::MediaError,
};

fn check_scope(
    state: &AppState,
    corpus: &AuthorizedCorpus,
) -> Result<(), MediaError> {
    if demo_mode::is_demo_mode(state)
        && corpus
            .library_ids()
            .iter()
            .any(|id| !demo_mode::is_demo_library(id))
    {
        return Err(MediaError::NotFound(
            "Connections unavailable in this demo".into(),
        ));
    }
    Ok(())
}

pub async fn explore(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(scope): Extension<SessionScope>,
    Json(request): Json<ConnectionRequest>,
) -> AppResult<Json<ApiResponse<ConnectionResponse>>> {
    check_scope(&state, &corpus)?;
    let following = request.view == ConnectionView::Following;
    let mut response =
        state.media_connections.explore(&corpus, request).await?;
    if scope != SessionScope::Full {
        for group in &mut response.groups {
            group.interest = None;
        }
        if following && response.groups.is_empty() {
            response.notice =
                Some("Sign in with full access to follow a reason.".into());
        }
    }
    Ok(Json(ApiResponse::success(response)))
}

pub async fn interest(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<InterestUpdate>,
) -> AppResult<Json<ApiResponse<InterestUpdate>>> {
    check_scope(&state, &corpus)?;
    state
        .media_connections
        .set_interest(&corpus, &request)
        .await?;
    Ok(Json(ApiResponse::success(request)))
}
