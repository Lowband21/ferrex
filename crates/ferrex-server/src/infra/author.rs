//! Who makes a change and from where, and how it gets on record.

use std::net::IpAddr;

use axum::{
    extract::Request,
    http::{HeaderMap, header::USER_AGENT},
    middleware::Next,
    response::{IntoResponse, Response},
};
use ferrex_core::{
    domain::server_changes::{Author, Change},
    error::MediaError,
};
use tracing::{Instrument, error};

use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
};

/// Whoever sent a request, for the record of changes. Nobody is named yet.
pub fn author_at(
    state: &AppState,
    headers: &HeaderMap,
    peer: Option<IpAddr>,
) -> Author {
    let trusted_proxy = state.config().security.trust_proxy_headers;
    let agent = headers.get(USER_AGENT);
    let agent = agent.and_then(|agent| agent.to_str().ok());
    Author {
        agent: agent.map(|agent| agent.chars().take(200).collect()),
        address: address_behind(peer, headers, trusted_proxy),
        ..Author::default()
    }
}

/// The address of the visitor behind a connection from `peer`.
///
/// The last address in the header is the one a trusted proxy added itself.
/// Those before it are what the visitor claims.
pub fn address_behind(
    peer: Option<IpAddr>,
    headers: &HeaderMap,
    trusted_proxy: bool,
) -> Option<IpAddr> {
    let forwarded = trusted_proxy.then(|| last_forwarded(headers)).flatten();
    Some(forwarded.or(peer)?.to_canonical())
}

fn last_forwarded(headers: &HeaderMap) -> Option<IpAddr> {
    let last = headers.get_all("x-forwarded-for").iter().next_back()?;
    last.to_str().ok()?.rsplit(',').next()?.trim().parse().ok()
}

/// Carries out what somebody orders to its end, even if they go away before
/// the answer. Otherwise it could be done without getting on record.
pub async fn to_the_end(request: Request, next: Next) -> Response {
    if request.method().is_safe() {
        return next.run(request).await;
    }
    let order = tokio::spawn(next.run(request).in_current_span());
    order.await.unwrap_or_else(|error| {
        let words = "This broke off. The server's log says why.";
        AppError::internal_logged(words, error).into_response()
    })
}

/// Makes a change outside the database. It is recorded first, but that only
/// counts once it is made. So nothing changes that cannot be recorded.
pub async fn recorded<T, E>(
    state: &AppState,
    author: &Author,
    changes: impl IntoIterator<Item = Change>,
    make: impl Future<Output = Result<T, E>>,
) -> AppResult<Result<T, E>> {
    let postgres = state.postgres();
    let mut tx = postgres.pool().begin().await.map_err(MediaError::from)?;
    for change in changes {
        author.record(&mut *tx, change).await?;
    }
    let made = make.await;
    if made.is_ok() {
        tx.commit().await.map_err(|error| {
            error!(%error, "a change was not recorded");
            unrecorded(error.into())
        })?;
    }
    Ok(made)
}

/// For something that had to be done before it could be recorded.
pub const UNRECORDED: &str =
    "This was done, but it could not be recorded. The server's log says why.";

/// Answers with [`UNRECORDED`]. The reason is in the log already.
pub fn unrecorded(_: MediaError) -> AppError {
    AppError::internal(UNRECORDED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, body::Body, http, middleware::from_fn, routing::post};
    use tokio::sync::mpsc;
    use tower::ServiceExt;

    #[tokio::test]
    async fn an_order_is_carried_out_even_if_nobody_waits_for_it() {
        let (tell, mut told) = mpsc::unbounded_channel();
        let order = move || async move {
            tell.send("begun").unwrap();
            tokio::task::yield_now().await;
            tell.send("done").unwrap();
        };
        let app = Router::new()
            .route("/", post(order))
            .route_layer(from_fn(to_the_end));
        let request = http::Request::post("/").body(Body::empty()).unwrap();
        let asks = tokio::spawn(app.oneshot(request));
        assert_eq!(told.recv().await, Some("begun"));
        asks.abort();
        let _ = asks.await;
        assert_eq!(told.recv().await, Some("done"));
    }
}
