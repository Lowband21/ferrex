//! DNS/socket adaptation for the pure shared connection descriptor.
use crate::ConnectionDescriptor;
use anyhow::ensure;
use iroh::{EndpointAddr, EndpointId, RelayUrl, TransportAddr};
use std::{str::FromStr, time::Duration};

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

pub(crate) async fn resolve(
    descriptor: &ConnectionDescriptor,
) -> anyhow::Result<EndpointAddr> {
    descriptor.validate()?;
    let id = EndpointId::from_str(&descriptor.endpoint_key)?;
    let mut addresses = Vec::new();
    for address in &descriptor.addresses {
        let resolved = tokio::time::timeout(
            Duration::from_secs(3),
            tokio::net::lookup_host(address.as_str()),
        )
        .await;
        if let Ok(Ok(resolved)) = resolved {
            for addr in resolved.take(16) {
                if addr.port() != 0
                    && !addr.ip().is_unspecified()
                    && !addr.ip().is_multicast()
                    && !addresses.contains(&addr)
                {
                    addresses.push(addr);
                }
            }
        }
    }
    let relay = relay(descriptor)?;
    ensure!(
        !addresses.is_empty() || relay.is_some(),
        "no direct address resolved"
    );
    // A relay reaches the server for connection setup only; route.rs keeps
    // application streams off it.
    Ok(EndpointAddr::from_parts(
        id,
        addresses
            .into_iter()
            .map(TransportAddr::Ip)
            .chain(relay.map(TransportAddr::Relay)),
    ))
}
