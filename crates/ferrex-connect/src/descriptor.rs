use std::{net::SocketAddr, str::FromStr, time::Duration};

use anyhow::{Context, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use iroh::{EndpointAddr, EndpointId, TransportAddr};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const PREFIX: &str = "ferrex://connect/v1/";
const MAX_DESCRIPTOR_BYTES: usize = 16 * 1024;

/// Owner-supplied server identity and address hints. It grants no account access.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionDescriptor {
    /// Descriptor protocol version, currently one.
    pub version: u32,
    /// Ferrex's existing persistent server UUID.
    pub server_id: Uuid,
    /// Pinned Iroh endpoint public key, encoded as hex.
    pub endpoint_key: String,
    /// Explicit socket addresses or DNS names with a port; at most eight.
    pub addresses: Vec<String>,
    /// Optional HTTPS address directory, never a media proxy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory_url: Option<String>,
}

impl ConnectionDescriptor {
    /// Validate a connection descriptor before storing or using it.
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.version == 1,
            "unsupported connection descriptor version"
        );
        ensure!(!self.server_id.is_nil(), "missing server identity");
        EndpointId::from_str(&self.endpoint_key)
            .context("invalid endpoint key")?;
        ensure!(
            !self.addresses.is_empty() && self.addresses.len() <= 8,
            "a connection requires one to eight direct addresses"
        );
        for address in &self.addresses {
            validate_address(address)?;
        }
        if let Some(directory) = &self.directory_url {
            let url =
                url::Url::parse(directory).context("invalid directory URL")?;
            ensure!(
                url.scheme() == "https"
                    && url.host_str().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "directory must be an HTTPS URL without credentials, query or fragment"
            );
        }
        Ok(())
    }

    /// Encode a connection link without credentials or ephemeral bridge details.
    pub fn to_link(&self) -> anyhow::Result<String> {
        self.validate()?;
        let json = serde_json::to_vec(self)?;
        ensure!(
            json.len() <= MAX_DESCRIPTOR_BYTES,
            "connection descriptor too large"
        );
        Ok(format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(json)))
    }

    /// Decode and validate a copied connection link.
    pub fn from_link(input: &str) -> anyhow::Result<Self> {
        let input = input.trim();
        ensure!(
            input.len() <= MAX_DESCRIPTOR_BYTES * 2,
            "connection link too large"
        );
        let encoded = input
            .strip_prefix(PREFIX)
            .context("not a Ferrex connection link")?;
        let json = URL_SAFE_NO_PAD
            .decode(encoded)
            .context("invalid connection encoding")?;
        ensure!(
            json.len() <= MAX_DESCRIPTOR_BYTES,
            "connection descriptor too large"
        );
        let descriptor: Self = serde_json::from_slice(&json)
            .context("invalid connection descriptor")?;
        descriptor.validate()?;
        Ok(descriptor)
    }

    /// Logical identity independent of the current network route or local port.
    pub fn identity_key(&self) -> anyhow::Result<String> {
        self.validate()?;
        let key = EndpointId::from_str(&self.endpoint_key)?;
        Ok(format!("ferrex:{}:{key}", self.server_id))
    }

    pub(crate) async fn resolve(&self) -> anyhow::Result<EndpointAddr> {
        self.validate()?;
        let id = EndpointId::from_str(&self.endpoint_key)?;
        let mut addresses = Vec::new();
        for address in &self.addresses {
            let resolved = tokio::time::timeout(
                Duration::from_secs(3),
                tokio::net::lookup_host(address.as_str()),
            )
            .await;
            if let Ok(Ok(resolved)) = resolved {
                for addr in resolved.take(16) {
                    if valid_ip(addr) && !addresses.contains(&addr) {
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
}

fn valid_ip(addr: SocketAddr) -> bool {
    addr.port() != 0 && !addr.ip().is_unspecified() && !addr.ip().is_multicast()
}

fn validate_address(address: &str) -> anyhow::Result<()> {
    ensure!(
        address.len() <= 300 && !address.chars().any(char::is_whitespace),
        "invalid direct address"
    );
    if let Ok(addr) = address.parse::<SocketAddr>() {
        ensure!(valid_ip(addr), "invalid direct address");
        return Ok(());
    }
    let url = url::Url::parse(&format!("quic://{address}"))?;
    ensure!(
        url.host_str().is_some()
            && url.port().is_some_and(|p| p != 0)
            && url.username().is_empty()
            && url.password().is_none()
            && url.path().is_empty()
            && url.query().is_none()
            && url.fragment().is_none(),
        "direct address must be a host and port"
    );
    Ok(())
}
