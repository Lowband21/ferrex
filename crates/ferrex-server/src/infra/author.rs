//! Where a request comes from.

use std::net::IpAddr;

use axum::http::{HeaderMap, header::USER_AGENT};
use ferrex_core::domain::server_changes::Author;

use crate::infra::app_state::AppState;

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
