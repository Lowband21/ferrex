//! API router composition for Ferrex server.
//!
//! Routes are versioned so clients can pin to stable API namespaces while the
//! server keeps startup code focused on composing the top-level router.

/// Thin recommendation Lab surface.
pub mod lab;
/// Version 1 HTTP API routes.
pub mod v1;

use crate::infra::app_state::AppState;
use axum::{
    Router,
    http::{HeaderName, HeaderValue},
    response::Response,
};

/// Names the run of the server that answered. An app without a remote link
/// learns of a restart from it.
const BOOT: HeaderName = HeaderName::from_static("x-ferrex-boot");

/// Create the main API router with all versions.
pub fn create_api_router(state: AppState) -> Router<AppState> {
    let boot = state.context().remote().boot().to_string();
    let boot = HeaderValue::from_str(&boot).expect("a UUID fits in a header");
    v1::create_v1_router(state.clone())
        .merge(lab::router(state))
        .layer(axum::middleware::from_fn(
            crate::infra::request_log::log_api_response,
        ))
        .layer(axum::middleware::map_response(
            move |mut response: Response| {
                response.headers_mut().insert(BOOT, boot.clone());
                std::future::ready(response)
            },
        ))
}
