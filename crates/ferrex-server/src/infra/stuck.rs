//! A server that cannot start, and that no restart would help.
//!
//! Whatever watches the server would start it again and again, and the reason
//! would drown in the log. So the server stays, says the reason once, and
//! shows it to whoever opens its address.

use axum::{Router, http::StatusCode, response::Html};
use std::{convert::Infallible, future::pending};
use tokio::net::TcpListener;
use tracing::{error, warn};

/// Shows the reason until somebody stops the server.
pub async fn stay(host: &str, port: u16, why: &str) -> Infallible {
    error!("{why}");
    let page = page(why);
    let answer =
        move || async { (StatusCode::SERVICE_UNAVAILABLE, Html(page)) };
    let shown = async {
        let listener = TcpListener::bind((host, port)).await?;
        axum::serve(listener, Router::new().fallback(answer)).await
    };
    if let Err(error) = shown.await {
        warn!(%error, "the reason is only in the log, not at the server's address");
    }
    pending().await
}

fn page(why: &str) -> String {
    let why = why.replace('&', "&amp;").replace('<', "&lt;");
    format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\">\
         <title>Ferrex cannot start</title>\
         <body style=\"max-width:40em;margin:4em auto;padding:0 1em;\
         font:16px/1.5 system-ui,sans-serif\">\
         <h1>Ferrex cannot start</h1><p>{why}"
    )
}
