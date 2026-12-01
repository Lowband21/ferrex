//! Shared HTTP application for the conventional listener and encrypted direct ingress.
use crate::{
    infra::{app_state::AppState, config::HstsSettings},
    routes,
};
use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode},
    response::{Json, Response},
    routing::get,
};
use ferrex_core::database::repository_ports::media_files::MediaFileFilter;
use serde_json::{Value, json};
use tower_http::{
    cors::{AllowHeaders, AllowMethods, AllowOrigin, CorsLayer},
    trace::TraceLayer,
};
use tracing::info;
use uuid::Uuid;

fn build_hsts_header(settings: &HstsSettings) -> Option<HeaderValue> {
    let mut directives = vec![format!("max-age={}", settings.max_age)];
    if settings.include_subdomains {
        directives.push("includeSubDomains".to_string());
    }
    if settings.preload {
        directives.push("preload".to_string());
    }

    let header = directives.join("; ");
    HeaderValue::from_str(&header).ok()
}

pub fn create_app(state: AppState, https_terminates_here: bool) -> Router {
    // Create versioned API routes
    let versioned_api = routes::create_api_router(state.clone());

    // Global rate limiting layer using MatchedPath classification
    let rate_limit_layer = {
        use crate::infra::middleware::create_rate_limiter;
        use axum::extract::MatchedPath;
        use axum::http::header::{HeaderName, HeaderValue, RETRY_AFTER};
        use ferrex_core::api::routes::v1;
        use std::time::{SystemTime, UNIX_EPOCH};

        let config = state.config_handle();

        match (config.rate_limiter.as_ref(), config.redis.as_ref()) {
            (Some(settings), Some(redis)) => {
                let configured_limits = settings.config.endpoint_limits.clone();
                match create_rate_limiter(&redis.url, settings.config.clone()) {
                    Ok(limiter) => {
                        let limiter = limiter.clone();
                        Some(axum::middleware::from_fn(move |req: Request<Body>, next: axum::middleware::Next| {
                            let limiter = limiter.clone();
                            let configured_limits = configured_limits.clone();
                            async move {
                                let matched = req
                                    .extensions()
                                    .get::<MatchedPath>()
                                    .map(|m: &MatchedPath| m.as_str().to_string());
                                let limits = configured_limits.clone();
                                let rule_opt = matched.as_deref().and_then(|p| {
                                    if p == v1::auth::LOGIN || p == v1::auth::device::LOGIN { Some(limits.login) } else if p == v1::auth::REGISTER { Some(limits.register) } else if p == v1::auth::REFRESH { Some(limits.token_refresh) } else if p == v1::auth::device::PIN_LOGIN || p == v1::auth::device::PIN_CHALLENGE { Some(limits.pin_auth) } else if p == v1::setup::CLAIM_START { Some(limits.setup_start) } else if p == v1::setup::CLAIM_CONFIRM { Some(limits.setup_confirm) } else if p == v1::setup::CREATE_ADMIN { Some(limits.setup_create_admin) } else { None }
                                });

                                let Some(rule) = rule_opt else { return Ok::<_, StatusCode>(next.run(req).await); };

                                let key = request_rate_key(&req);

                                match limiter.check_and_update(&key, &rule).await {
                                    Ok(decision) if decision.allowed => {
                                        let mut response = next.run(req).await;
                                        let headers = response.headers_mut();
                                        headers.insert(HeaderName::from_static("x-ratelimit-limit"), HeaderValue::from_str(&decision.limit.to_string()).unwrap_or(HeaderValue::from_static("0")));
                                        headers.insert(HeaderName::from_static("x-ratelimit-remaining"), HeaderValue::from_str(&decision.limit.saturating_sub(decision.current_count).to_string()).unwrap_or(HeaderValue::from_static("0")));
                                        let reset = SystemTime::now().checked_add(decision.reset_after).unwrap_or(SystemTime::now()).duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
                                        headers.insert(HeaderName::from_static("x-ratelimit-reset"), HeaderValue::from_str(&reset.to_string()).unwrap_or(HeaderValue::from_static("0")));
                                        Ok::<_, StatusCode>(response)
                                    }
                                    Ok(_) => {
                                        let response = Response::builder().status(StatusCode::TOO_MANY_REQUESTS).body(Body::empty()).unwrap();
                                        Ok::<_, StatusCode>(response)
                                    }
                                    Err(ferrex_core::domain::users::auth::rate_limit::RateLimitError::RateLimitExceeded { retry_after, .. }) => {
                                        let response = Response::builder()
                                            .status(StatusCode::TOO_MANY_REQUESTS)
                                            .header(RETRY_AFTER, HeaderValue::from_str(&retry_after.as_secs().to_string()).unwrap_or(HeaderValue::from_static("60")))
                                            .body(Body::empty())
                                            .unwrap();
                                        Ok::<_, StatusCode>(response)
                                    }
                                    Err(_) => Ok::<_, StatusCode>(next.run(req).await),
                                }
                            }
                        }))
                    }
                    Err(_) => None,
                }
            }
            _ => None,
        }
    };

    // Build CORS layer (permissive in dev, allow-list in prod)
    let cors_layer = if state.config().dev_mode {
        CorsLayer::permissive()
    } else {
        let origins: Vec<axum::http::HeaderValue> = state
            .config()
            .cors
            .allowed_origins
            .iter()
            .filter_map(|s| axum::http::HeaderValue::from_str(s).ok())
            .collect();
        let allow_origin = if origins.is_empty() {
            AllowOrigin::any()
        } else {
            AllowOrigin::list(origins)
        };

        let methods: Vec<Method> = state
            .config()
            .cors
            .allowed_methods
            .iter()
            .map(|m| {
                Method::from_bytes(m.as_bytes())
                    .expect("CORS methods validated during config load")
            })
            .collect();
        let allow_methods = AllowMethods::list(methods);

        let headers: Vec<axum::http::HeaderName> = state
            .config()
            .cors
            .allowed_headers
            .iter()
            .map(|h| {
                axum::http::HeaderName::from_bytes(h.as_bytes())
                    .expect("CORS headers validated during config load")
            })
            .collect();
        let allow_headers = AllowHeaders::list(headers);

        let mut layer = CorsLayer::new()
            .allow_origin(allow_origin)
            .allow_methods(allow_methods)
            .allow_headers(allow_headers);

        if state.config().cors.allow_credentials {
            layer = layer.allow_credentials(true);
        }

        layer
    };

    let hsts_header_value = build_hsts_header(&state.config().security.hsts);
    let trust_proxy_for_hsts = state.config().security.trust_proxy_headers;
    let hsts_layer = axum::middleware::from_fn(
        move |req: Request<Body>, next: axum::middleware::Next| {
            let header_value = hsts_header_value.clone();
            async move {
                use axum::http::header;

                // The rustls listener is the only one when TLS terminates
                // here, and HTTP/1.1 origin-form URIs carry no scheme.
                let is_https = if https_terminates_here {
                    true
                } else if trust_proxy_for_hsts {
                    req.headers()
                        .get("x-forwarded-proto")
                        .and_then(|v| v.to_str().ok())
                        .map(|v| v.eq_ignore_ascii_case("https"))
                        .unwrap_or(false)
                } else {
                    req.uri()
                        .scheme()
                        .map(|s| s.as_str().eq_ignore_ascii_case("https"))
                        .unwrap_or(false)
                };

                let mut response: Response<Body> = next.run(req).await;
                if is_https && let Some(value) = &header_value {
                    response.headers_mut().insert(
                        header::STRICT_TRANSPORT_SECURITY,
                        value.clone(),
                    );
                }

                Ok::<Response<Body>, std::convert::Infallible>(response)
            }
        },
    );

    // Public routes
    let mut app = Router::new()
        .route("/ping", get(ping_handler))
        .route("/health", get(health_handler))
        // Add versioned API routes
        .merge(versioned_api)
        // Add middleware layers in correct order (outer to inner):
        // 1. CORS (outermost)
        .layer(cors_layer)
        // 2. Tracing
        .layer(TraceLayer::new_for_http())
        // 3. HSTS header for HTTPS responses only
        .layer(hsts_layer)
        // 3. HTTPS enforcement (redirects before processing) when requested
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            move |State(app_state): State<AppState>,
                  req: Request<Body>,
                  next: axum::middleware::Next| async move {
                use axum::http::header;
                use std::convert::Infallible;

                let enforce_https = app_state.config().security.enforce_https && !app_state.config().dev_mode;

                if !enforce_https || https_terminates_here {
                    return Ok::<_, Infallible>(next.run(req).await);
                }

                // Check if request is HTTPS
                let trust_proxy = app_state.config().security.trust_proxy_headers;

                let is_https = if trust_proxy {
                    req.headers()
                        .get("x-forwarded-proto")
                        .and_then(|v| v.to_str().ok())
                        .map(|v| v.eq_ignore_ascii_case("https"))
                        .unwrap_or(false)
                } else {
                    req.uri()
                        .scheme()
                        .map(|s| s.as_str().eq_ignore_ascii_case("https"))
                        .unwrap_or(false)
                };

                if !is_https {
                    // Build HTTPS URL
                    let uri = req.uri();
                    let host = req
                        .headers()
                        .get(header::HOST)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("localhost");

                    let https_url = format!(
                        "https://{}{}{}",
                        host,
                        uri.path(),
                        uri.query().map(|q| format!("?{}", q)).unwrap_or_default()
                    );

                    return Ok::<_, Infallible>(
                        Response::builder()
                            .status(StatusCode::MOVED_PERMANENTLY)
                            .header(header::LOCATION, https_url)
                            .body(Body::empty())
                            .unwrap(),
                    );
                }

                // Pass through HTTPS requests
                Ok::<_, Infallible>(next.run(req).await)
            },
        ))
        // 4. Rate limiting (before auth to protect auth endpoints)
        ;

    if let Some(layer) = rate_limit_layer {
        app = app.layer(layer);
    }

    app.with_state(state)
}

/// The release version the landing queue assigned, set by the package wrapper; the crate
/// version for builds outside the release tooling.
fn release_version() -> String {
    std::env::var("FERREX_VERSION")
        .ok()
        .filter(|version| !version.is_empty() && version != "unversioned")
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// The exact commit, set by the package wrapper at run time so the binary stays the same
/// across landings; "unknown" in development builds.
fn release_revision() -> String {
    std::env::var("FERREX_BUILD_REVISION")
        .ok()
        .filter(|revision| !revision.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

async fn ping_handler() -> Result<Json<Value>, StatusCode> {
    info!("Ping endpoint called");
    Ok(Json(json!({
        "status": "ok",
        "message": "Rusty Media Server is running",
        "timestamp": chrono::Utc::now().to_rfc3339(),
        "version": release_version()
    })))
}

async fn health_handler(
    State(state): State<AppState>,
) -> Result<Json<Value>, StatusCode> {
    let mut health_status = json!({
        "status": "healthy",
        "timestamp": chrono::Utc::now().to_rfc3339(),
        "version": release_version(),
        "revision": release_revision(),
        "checks": {}
    });

    // Check database connectivity
    let mut is_unhealthy = false;

    match state
        .unit_of_work()
        .media_files_read
        .stats(MediaFileFilter::default())
        .await
    {
        Ok(stats) => {
            health_status["checks"]["database"] = json!({
                "status": "healthy",
                "total_files": stats.total_files,
                "total_size": stats.total_size
            });
        }
        Err(e) => {
            health_status["checks"]["database"] = json!({
                "status": "unhealthy",
                "error": e.to_string()
            });
            is_unhealthy = true;
        }
    }

    // Check cache if available
    if state.cache_enabled() {
        health_status["checks"]["cache"] = json!({
            "status": "healthy",
            "type": "redis"
        });
    }

    // Check disk space for cache directories
    health_status["checks"]["cache_directories"] = json!({
        "status": "healthy",
        "image_cache": state.config().image_cache_dir().exists(),
        "thumbnail_cache": state.config().thumbnail_cache_dir().exists(),
        "transcode_cache": state.config().transcode_cache_dir().exists()
    });

    if is_unhealthy {
        health_status["status"] = json!("unhealthy");
        Err(StatusCode::SERVICE_UNAVAILABLE)
    } else {
        Ok(Json(health_status))
    }
}

fn request_rate_key(
    req: &Request<Body>,
) -> ferrex_core::domain::users::auth::rate_limit::RateLimitKey {
    use axum::extract::ConnectInfo;
    use ferrex_core::domain::users::auth::rate_limit::RateLimitKey;
    use std::net::SocketAddr;
    // Direct peers are cryptographically authenticated but can generate new
    // keys freely. Rate-limit their observed IP, ignoring self-asserted device
    // IDs and forwarding headers, so either rotation cannot bypass the limit.
    if req
        .extensions()
        .get::<crate::infra::direct_connect::DirectPeer>()
        .is_some()
    {
        return req
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(addr)| {
                RateLimitKey::IpAddress(addr.ip().to_string())
            })
            .unwrap_or_else(|| RateLimitKey::Custom("direct-unknown".into()));
    }
    if let Some(device) = req
        .headers()
        .get("X-Device-ID")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| Uuid::parse_str(s).ok())
    {
        return RateLimitKey::DeviceId(device);
    }
    if let Some(ConnectInfo(addr)) =
        req.extensions().get::<ConnectInfo<SocketAddr>>()
    {
        return RateLimitKey::IpAddress(addr.ip().to_string());
    }
    if let Some(forwarded) = req
        .headers()
        .get("X-Forwarded-For")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
    {
        return RateLimitKey::IpAddress(forwarded.trim().to_string());
    }
    RateLimitKey::Custom("unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_rate_limit_cannot_be_changed_by_device_or_forwarding_headers() {
        use axum::extract::ConnectInfo;
        use ferrex_core::domain::users::auth::rate_limit::RateLimitKey;
        let mut request = Request::builder()
            .header("X-Device-ID", Uuid::new_v4().to_string())
            .header("X-Forwarded-For", "192.0.2.55")
            .body(Body::empty())
            .unwrap();
        request.extensions_mut().insert(
            crate::infra::direct_connect::DirectPeer {
                endpoint_key: "peer".into(),
            },
        );
        request.extensions_mut().insert(ConnectInfo(
            "198.51.100.11:33111"
                .parse::<std::net::SocketAddr>()
                .unwrap(),
        ));
        assert_eq!(
            request_rate_key(&request),
            RateLimitKey::IpAddress("198.51.100.11".into())
        );
    }
}
