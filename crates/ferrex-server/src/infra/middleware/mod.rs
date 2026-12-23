pub mod compression;
pub mod csrf;
pub mod hsts;
/// Middleware modules for the Ferrex media server
///
/// This module contains all middleware implementations including:
/// - HTTPS enforcement and TLS security
/// - HSTS (HTTP Strict Transport Security) headers
/// - Request/response logging
/// - Rate limiting
/// - Security headers
pub mod https;
pub mod rate_limit;

pub use compression::{
    PLAYLIST_TYPE, api_compression_layer, playlist_compression_layer,
};
pub use csrf::{
    CsrfLayer, CsrfMiddleware, ValidateCsrf, create_csrf_cookie,
    extract_csrf_from_cookies, generate_token, hash_token,
};
pub use hsts::{HstsConfig, HstsLayer, HstsMiddleware};
pub use https::{
    HttpsEnforcementLayer, HttpsEnforcementMiddleware, HttpsRedirectLayer,
    HttpsRedirectMiddleware,
};
pub use rate_limit::{RateLimiterConfig, create_rate_limiter};
