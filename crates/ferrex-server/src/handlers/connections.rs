//! Connections uses ordinary catalog access. An explicit About read can
//! request the public person's ID from the server's metadata provider.
//! No title choices, accounts, library contents or history go with it.
use crate::infra::{app_state::AppState, demo_mode, errors::AppResult};
use axum::{
    Extension, Json,
    extract::{Query, State},
};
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

/// The same verified snapshot opens the desktop, TV and phone players.
/// Keep index work off that response path and leave personal data (history,
/// interests and collection membership) to explicit Connections requests.
pub(crate) fn prepare(state: &AppState, corpus: AuthorizedCorpus) {
    if corpus.library_ids().is_empty() || check_scope(state, &corpus).is_err() {
        return;
    }
    let repository = state.media_connections.clone();
    tokio::spawn(async move {
        let started = std::time::Instant::now();
        match repository.prepare(&corpus).await {
            Ok(true) => tracing::debug!(
                elapsed_ms = started.elapsed().as_millis(),
                "Connections index ready"
            ),
            Ok(false) => {}
            Err(_) => tracing::warn!(
                "Could not prepare the Connections index. The next request will retry."
            ),
        }
    });
}

/// Opt in outside the request body so older servers can ignore the hint
/// without rejecting a signed-in player's ordinary title request.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct ConnectionOptions {
    pub related: bool,
}

pub async fn explore(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(scope): Extension<SessionScope>,
    Query(options): Query<ConnectionOptions>,
    Json(request): Json<ConnectionRequest>,
) -> AppResult<Json<ApiResponse<ConnectionResponse>>> {
    check_scope(&state, &corpus)?;
    let following = request.view == ConnectionView::Following;
    let metadata = (!demo_mode::is_demo_mode(&state))
        .then(|| state.discovery_tmdb())
        .flatten();
    let mut response = state
        .media_connections
        .explore_with_metadata(
            &corpus,
            request,
            metadata.as_deref(),
            options.related,
        )
        .await?;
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
