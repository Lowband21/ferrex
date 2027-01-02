//! DNS/socket adaptation for the pure shared connection descriptor.
use crate::ConnectionDescriptor;
use anyhow::ensure;
use futures_util::{StreamExt, stream::FuturesUnordered};
use iroh::{EndpointAddr, EndpointId, RelayUrl, TransportAddr};
use std::{future::Future, net::SocketAddr, str::FromStr, time::Duration};

/// The relay named by a descriptor, used to build the client endpoint.
pub(crate) fn relay(
    descriptor: &ConnectionDescriptor,
) -> anyhow::Result<Option<RelayUrl>> {
    descriptor
        .relay_url
        .as_deref()
        .map(|url| Ok(RelayUrl::from_str(url)?))
        .transpose()
}

/// Whether `ip` is the IPv4 broadcast address, plain or IPv4-mapped in IPv6:
/// a name resolving to it names no one server, so the hint is dropped.
fn is_broadcast(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => v4.is_broadcast(),
        std::net::IpAddr::V6(v6) => v6.to_ipv4_mapped().is_some_and(|v4| v4.is_broadcast()),
    }
}

/// Resolve owner and directory hints together (at most eight of each).
/// A directory record contains only public addresses. It must not hide a
/// working LAN route when a device returns home before the record expires.
pub(crate) async fn connect<T, F: Future<Output = anyhow::Result<T>>>(
    saved: &ConnectionDescriptor,
    descriptor: &ConnectionDescriptor,
    dial: impl FnMut(EndpointAddr) -> F,
) -> anyhow::Result<T> {
    descriptor.validate()?;
    saved.validate()?;
    ensure!(
        saved.server_id == descriptor.server_id
            && saved.endpoint_key == descriptor.endpoint_key
            && saved.relay_url == descriptor.relay_url,
        "address update changed the pinned connection"
    );
    let id = EndpointId::from_str(&descriptor.endpoint_key)?;
    let address = EndpointAddr::from_parts(
        id,
        relay(descriptor)?.map(TransportAddr::Relay),
    );
    let hints = descriptor
        .addresses
        .iter()
        .chain(
            saved
                .addresses
                .iter()
                .filter(|addr| !descriptor.addresses.contains(addr)),
        )
        .map(|address| async move {
            let resolved = tokio::time::timeout(
                Duration::from_secs(3),
                tokio::net::lookup_host(address.as_str()),
            )
            .await;
            let Ok(Ok(resolved)) = resolved else {
                return Vec::new();
            };
            resolved
                .take(16)
                .filter(|addr| {
                    addr.port() != 0
                        && !addr.ip().is_unspecified()
                        && !addr.ip().is_multicast()
                        && !is_broadcast(addr.ip())
                })
                .collect()
        })
        .collect();
    connect_hints(address, hints, dial).await
}

// Start the short batching window when the first usable new hint arrives.
// A literal from the directory can be ready before a local DNS answer.
async fn next_batch(
    address: &mut EndpointAddr,
    hints: &mut FuturesUnordered<impl Future<Output = Vec<SocketAddr>>>,
    previous: usize,
) -> anyhow::Result<()> {
    while address.addrs.len() == previous {
        let Some(batch) = hints.next().await else {
            anyhow::bail!("no direct address resolved");
        };
        address
            .addrs
            .extend(batch.into_iter().map(TransportAddr::Ip));
    }
    let collect = async {
        while let Some(batch) = hints.next().await {
            address
                .addrs
                .extend(batch.into_iter().map(TransportAddr::Ip));
        }
    };
    let _ = tokio::time::timeout(Duration::from_millis(75), collect).await;
    Ok(())
}

async fn connect_hints<T, F: Future<Output = anyhow::Result<T>>>(
    mut address: EndpointAddr,
    mut hints: FuturesUnordered<impl Future<Output = Vec<SocketAddr>>>,
    mut dial: impl FnMut(EndpointAddr) -> F,
) -> anyhow::Result<T> {
    next_batch(&mut address, &mut hints, 0).await?;
    if hints.is_empty() {
        return dial(address).await;
    }
    // Start a second batch without waiting for a broken resolver. One
    // final batch covers any stragglers. Never redial for a duplicate.
    let initial = dial(address.clone());
    let late = async {
        let count = address.addrs.len();
        next_batch(&mut address, &mut hints, count).await?;
        if hints.is_empty() {
            return dial(address).await;
        }
        let next = dial(address.clone());
        let remaining = async {
            let count = address.addrs.len();
            while let Some(batch) = hints.next().await {
                address
                    .addrs
                    .extend(batch.into_iter().map(TransportAddr::Ip));
            }
            ensure!(address.addrs.len() > count, "no new addresses resolved");
            dial(address).await
        };
        crate::discovery::race_routes(next, remaining).await
    };
    crate::discovery::race_routes(initial, late).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_stalled_lookup_cannot_hold_a_working_hint_hostage() {
        let peer = iroh::SecretKey::generate().public();
        let ready = "127.0.0.1:33111".parse().unwrap();
        let hints = [false, true]
            .into_iter()
            .map(|works| async move {
                if !works {
                    std::future::pending::<()>().await;
                }
                vec![ready]
            })
            .collect();
        let result = connect_hints(
            EndpointAddr::new(peer),
            hints,
            |address| async move {
                assert_eq!(address.id, peer);
                assert_eq!(address.ip_addrs().next(), Some(&ready));
                Ok(())
            },
        );
        tokio::time::timeout(Duration::from_secs(1), result)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn a_late_answer_can_rescue_a_stale_first_candidate() {
        let address = EndpointAddr::new(iroh::SecretKey::generate().public())
            .with_ip_addr("127.0.0.1:1".parse().unwrap());
        let fresh = "127.0.0.1:2".parse().unwrap();
        let started = &tokio::sync::Notify::new();
        // A third, stalled name must not pin the LAN answer behind it.
        let hints = [false, true]
            .into_iter()
            .map(|works| async move {
                if !works {
                    std::future::pending::<()>().await;
                }
                started.notified().await;
                vec![fresh]
            })
            .collect();
        let result = connect_hints(address, hints, |target| async move {
            if !target.addrs.contains(&TransportAddr::Ip(fresh)) {
                started.notify_one();
                std::future::pending::<()>().await;
            }
            Ok(())
        });
        tokio::time::timeout(Duration::from_secs(1), result)
            .await
            .unwrap()
            .unwrap();
    }
}
