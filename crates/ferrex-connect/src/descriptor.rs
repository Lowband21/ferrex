//! DNS/socket adaptation for the pure shared connection descriptor.
use crate::ConnectionDescriptor;
use anyhow::ensure;
use iroh::{EndpointAddr, EndpointId, TransportAddr};
use std::{str::FromStr, time::Duration};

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
    ensure!(!addresses.is_empty(), "no direct address resolved");
    Ok(EndpointAddr::from_parts(
        id,
        addresses.into_iter().map(TransportAddr::Ip),
    ))
}
