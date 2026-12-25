//! Another program on the network, as far as a test needs it. It answers as
//! it is told and remembers what it was asked.

use axum::{
    Router,
    body::Bytes,
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use serde_json::Value;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::net::TcpListener;

/// One request that it got.
#[derive(Debug, Clone)]
pub struct Asked {
    /// With everything after the question mark.
    pub path: String,
    pub headers: HeaderMap,
    pub body: Value,
}

impl Asked {
    pub fn header(&self, name: &str) -> &str {
        let value = self.headers.get(name);
        value.map_or("", |value| value.to_str().unwrap())
    }
}

type Answers = dyn Fn(&Asked) -> (StatusCode, String) + Send + Sync;

#[derive(Clone)]
pub struct Fake {
    pub address: String,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Fake {
    /// Starts one that works out each answer from the request.
    pub async fn answering(
        answers: impl Fn(&Asked) -> (StatusCode, String) + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let known = Arc::clone(&asked);
        let answers: Arc<Answers> = Arc::new(answers);
        let hear = move |uri: Uri, headers: HeaderMap, body: Bytes| {
            let asked = Asked {
                path: uri.to_string(),
                headers,
                body: serde_json::from_slice(&body).unwrap_or_default(),
            };
            let (status, text) = answers(&asked);
            known.lock().unwrap().push(asked);
            async move { answer(status, text) }
        };
        let router = Router::new().fallback(hear);
        tokio::spawn(async move { axum::serve(listener, router).await });
        Self { address, asked }
    }

    /// Starts one that always says the same.
    pub async fn saying(status: u16, text: &str) -> Self {
        let status = StatusCode::from_u16(status).unwrap();
        let text = text.to_owned();
        Self::answering(move |_| (status, text.clone())).await
    }

    /// Everything that it was asked so far.
    pub fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }

    /// Waits until it was asked so many times, but not for ever.
    pub async fn wait_for(&self, count: usize) -> Vec<Asked> {
        for _ in 0..200 {
            if self.asked().len() >= count {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.asked()
    }
}

fn answer(status: StatusCode, text: String) -> Response {
    let json = text.starts_with(['{', '[']);
    let kind = if json {
        "application/json"
    } else {
        "text/html"
    };
    (status, [("content-type", kind)], text).into_response()
}
