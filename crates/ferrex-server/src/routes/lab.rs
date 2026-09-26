//! Same-origin browser shell and private authoring API.
use crate::{
    handlers::{lab, users::auth},
    infra::app_state::AppState,
};
use axum::{
    Router,
    http::{HeaderValue, header},
    middleware,
    response::{Html, IntoResponse},
    routing::{get, post},
};
pub fn router(state: AppState) -> Router<AppState> {
    let admin = Router::new()
        .route(
            "/api/v1/lab/snapshots",
            get(lab::snapshots).post(lab::capture_snapshot),
        )
        .route("/api/v1/lab/snapshots/{id}", get(lab::snapshot))
        .route_layer(middleware::from_fn(auth::middleware::admin_middleware));
    let private = Router::new()
        .merge(admin)
        .route("/api/v1/lab/capabilities", get(lab::capabilities))
        .route("/api/v1/lab/candidates", post(lab::create_candidates))
        .route("/api/v1/lab/candidates/{id}", get(lab::candidates))
        .route(
            "/api/v1/channel-recipes",
            get(lab::recipes).post(lab::create_recipe),
        )
        .route(
            "/api/v1/channel-recipes/{id}",
            get(lab::recipe).put(lab::update_recipe),
        )
        .route(
            "/api/v1/channel-proposals",
            get(lab::proposals).post(lab::create_proposal),
        )
        .route("/api/v1/channel-proposals/{id}", get(lab::proposal))
        .route(
            "/api/v1/channel-proposals/{id}/fork",
            post(lab::fork_proposal),
        )
        .route(
            "/api/v1/channel-proposals/{id}/cancel",
            post(lab::cancel_proposal),
        )
        .route(
            "/api/v1/channel-feedback",
            get(lab::feedback_list).post(lab::feedback),
        )
        .route_layer(middleware::from_fn_with_state(
            state,
            auth::middleware::auth_middleware,
        ));
    Router::new()
        .merge(private)
        .route("/lab", get(shell))
        .route("/lab/", get(shell))
        .route("/lab/lab.js", get(script))
        .route("/lab/lab.css", get(style))
}
async fn shell() -> impl IntoResponse {
    (
        [
            (
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(
                    "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
                ),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        Html(include_str!("../../lab/index.html")),
    )
}
async fn script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../lab/lab.js"),
    )
}
async fn style() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../../lab/lab.css"),
    )
}
