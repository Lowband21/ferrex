//! Local, deterministic peer for native-shell integration checks. No production data.
//! Run with an output-file argument; that file receives the public connection link.
use axum::{
    Router,
    body::Body,
    extract::WebSocketUpgrade,
    http::{HeaderMap, Response, StatusCode},
    response::IntoResponse,
    routing::get,
};
use ferrex_connect::{
    ConnectionDescriptor, SecretKey, TransportAddr, direct_endpoint,
};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use uuid::Uuid;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let output = std::env::args().nth(1).expect("public link output file");
    let endpoint = direct_endpoint(
        SecretKey::from_bytes(&[42; 32]),
        "127.0.0.1:0".parse()?,
        false,
        None,
    )
    .await?;
    let address = endpoint
        .addr()
        .addrs
        .into_iter()
        .find_map(|a| match a {
            TransportAddr::Ip(ip) => Some(ip),
            _ => None,
        })
        .expect("bound UDP address");
    let descriptor = ConnectionDescriptor {
        version: 1,
        server_id: Uuid::parse_str("11111111-2222-4333-8444-555555555555")?,
        endpoint_key: endpoint.id().to_string(),
        addresses: vec![address.to_string()],
        directory_url: None,
        relay_url: None,
    };
    let identity = serde_json::json!({"version":1,"server_id":descriptor.server_id,"endpoint_key":descriptor.endpoint_key});
    let app = Router::new()
        .route("/.well-known/ferrex-connect", get(move || {
            let identity = identity.clone(); async move { axum::Json(identity) }
        }))
        .route("/api/v1/setup/status", get(|| async {
            axum::Json(serde_json::json!({"status":"success","data":{"has_admin":true,"needs_setup":false}}))
        }))
        .route("/api/v1/users/me", get(|headers: HeaderMap| async move {
            if !authorized(&headers) { return StatusCode::UNAUTHORIZED.into_response(); }
            axum::Json(serde_json::json!({"status":"success","data":{"id":"fixture-account","username":"fixture"}})).into_response()
        }))
        .route("/api/v1/stream/fixture", get(bytes))
        .route("/api/v1/images/fixture", get(|headers: HeaderMap| async move {
            if !authorized(&headers) { return StatusCode::UNAUTHORIZED.into_response(); }
            ([("content-type", "image/png"), ("cache-control", "public, max-age=3600")], "fixture-image-bytes").into_response()
        }))
        .route("/api/v1/remote", get(socket))
        .route("/api/v1/companion/live", get(socket));
    std::fs::write(output, descriptor.to_link()?)?;
    while let Some(incoming) = endpoint.accept().await {
        let app = app.clone();
        tokio::spawn(async move {
            let Ok(connection) = incoming.await else {
                return;
            };
            while let Ok((send, recv)) = connection.accept_bi().await {
                let app = app.clone();
                tokio::spawn(async move {
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(
                            TokioIo::new(tokio::io::join(recv, send)),
                            TowerToHyperService::new(app),
                        )
                        .with_upgrades()
                        .await;
                });
            }
        });
    }
    Ok(())
}

fn authorized(headers: &HeaderMap) -> bool {
    headers.get("authorization").and_then(|h| h.to_str().ok())
        == Some("Bearer fixture")
}
async fn bytes(headers: HeaderMap) -> Response<Body> {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if headers.get("range").and_then(|h| h.to_str().ok()) == Some("bytes=4-7") {
        Response::builder()
            .status(206)
            .header("content-range", "bytes 4-7/16")
            .header("accept-ranges", "bytes")
            .body(Body::from("4567"))
            .unwrap()
    } else {
        Response::builder()
            .header("accept-ranges", "bytes")
            .body(Body::from("0123456789abcdef"))
            .unwrap()
    }
}
async fn socket(
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response<Body> {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    upgrade
        .on_upgrade(|mut socket| async move {
            while socket.recv().await.is_some() {}
        })
        .into_response()
}
