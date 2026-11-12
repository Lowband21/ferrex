//! API response logs without query strings, credentials or media identifiers.
use axum::{
    extract::{MatchedPath, Request},
    middleware::Next,
    response::Response,
};
use std::time::Instant;

pub(crate) async fn log_api_response(request: Request, next: Next) -> Response {
    let started = Instant::now();
    let method = request.method().clone();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("<unmatched>", MatchedPath::as_str)
        .to_owned();
    let path = request.uri().path();
    let command = method != axum::http::Method::GET
        && (path.starts_with("/api/v1/channels")
            || path == "/api/v1/channel-mode/commands"
            || path.starts_with("/api/v1/watch/"));
    let response = next.run(request).await;
    if command || !response.status().is_success() {
        tracing::info!(target: "ferrex_server::api_response",
            method = %method, route, status = response.status().as_u16(),
            latency_ms = started.elapsed().as_secs_f64() * 1000.0,
            "API response");
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io,
        sync::{Arc, Mutex},
    };
    use tower::ServiceExt;
    use tracing::instrument::WithSubscriber;
    #[derive(Clone)]
    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl io::Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[tokio::test]
    async fn logs_route_templates_failures_and_successful_commands_without_secrets()
     {
        let captured = Capture(Arc::new(Mutex::new(Vec::new())));
        let writer = captured.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .without_time()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        async {
            let app = axum::Router::new()
                .route(
                    "/api/v1/media/{id}",
                    axum::routing::get(|| async {
                        axum::http::StatusCode::NOT_FOUND
                    }),
                )
                .route(
                    "/api/v1/channel-mode/commands",
                    axum::routing::post(|| async {
                        axum::http::StatusCode::OK
                    }),
                )
                .route(
                    "/api/v1/watch/viewings/{viewing}/observations",
                    axum::routing::post(|| async {
                        axum::http::StatusCode::OK
                    }),
                )
                .route(
                    "/api/v1/quiet",
                    axum::routing::get(|| async { axum::http::StatusCode::OK }),
                )
                .layer(axum::middleware::from_fn(log_api_response));
            for (method, path) in [
                ("GET", "/api/v1/media/private-id?access_token=secret"),
                ("POST", "/api/v1/channel-mode/commands"),
                ("POST", "/api/v1/watch/viewings/private-id/observations"),
                ("GET", "/api/v1/quiet"),
            ] {
                let response = app
                    .clone()
                    .oneshot(
                        axum::http::Request::builder()
                            .method(method)
                            .uri(path)
                            .body(axum::body::Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert!(
                    response.status() == axum::http::StatusCode::OK
                        || response.status()
                            == axum::http::StatusCode::NOT_FOUND
                );
            }
        }
        .with_subscriber(subscriber)
        .await;
        let text =
            String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
        assert_eq!(text.lines().count(), 3, "{text}");
        assert!(text.contains("/api/v1/media/{id}"), "{text}");
        assert!(
            text.contains("/api/v1/watch/viewings/{viewing}/observations"),
            "{text}"
        );
        for required in ["method=", "status=404", "latency_ms="] {
            assert!(text.contains(required), "{text}");
        }
        assert!(
            !text.contains("private-id")
                && !text.contains("secret")
                && !text.contains("access_token")
                && !text.contains("/quiet"),
            "{text}"
        );
    }
}
