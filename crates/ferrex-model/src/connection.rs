//! Persistable connection information and identity. This module performs no I/O.
use std::net::SocketAddr;

use anyhow::{Context, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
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
        validate_endpoint_key(&self.endpoint_key)?;
        ensure!(
            !self.addresses.is_empty() && self.addresses.len() <= 8,
            "a connection requires one to eight direct addresses"
        );
        for address in &self.addresses {
            validate_address(address)?;
        }
        if let Some(directory) = &self.directory_url {
            ensure!(directory.len() <= 2048, "directory URL too long");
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
        Ok(format!(
            "ferrex://server/{}/{}",
            self.server_id,
            self.endpoint_key.to_ascii_lowercase()
        ))
    }
}

/// A configured profile survives ephemeral routes and grants no account authority.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServerProfile {
    Http { url: String },
    Direct { descriptor: ConnectionDescriptor },
}

impl ServerProfile {
    pub fn parse(input: &str) -> anyhow::Result<Self> {
        if input.trim().starts_with(PREFIX) {
            Ok(Self::Direct {
                descriptor: ConnectionDescriptor::from_link(input)?,
            })
        } else {
            Ok(Self::Http {
                url: normalize_http_endpoint(input)?,
            })
        }
    }
    pub fn identity_key(&self) -> anyhow::Result<String> {
        match self {
            Self::Http { url } => normalize_http_endpoint(url),
            Self::Direct { descriptor } => descriptor.identity_key(),
        }
    }
    pub fn saved_endpoint(&self) -> anyhow::Result<String> {
        match self {
            Self::Http { url } => normalize_http_endpoint(url),
            Self::Direct { descriptor } => descriptor.to_link(),
        }
    }
    pub fn expected_server_id(&self) -> Option<Uuid> {
        match self {
            Self::Direct { descriptor } => Some(descriptor.server_id),
            _ => None,
        }
    }
}

/// Canonical durable scope. Direct identities cannot be entered as routes: only
/// a descriptor, carrying the original key pin, can establish a direct profile.
pub fn normalize_identity(input: &str) -> anyhow::Result<String> {
    if let Some(value) = input.strip_prefix("ferrex://server/") {
        let (server, key) =
            value.split_once('/').context("invalid server identity")?;
        let server: Uuid = server.parse().context("invalid server identity")?;
        ensure!(!server.is_nil(), "missing server identity");
        validate_endpoint_key(key)?;
        return Ok(format!(
            "ferrex://server/{server}/{}",
            key.to_ascii_lowercase()
        ));
    }
    ServerProfile::parse(input)?.identity_key()
}

pub fn normalize_http_endpoint(input: &str) -> anyhow::Result<String> {
    let input = input.trim();
    ensure!(!input.is_empty(), "Enter a server address");
    let input = if input.contains("://") {
        input.to_owned()
    } else {
        format!("http://{input}")
    };
    let url = url::Url::parse(&input)
        .map_err(|_| anyhow::anyhow!("Enter a valid server address"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Use an HTTP or HTTPS server address without credentials, query or fragment"
    );
    let mut value = url.to_string().trim_end_matches('/').to_owned();
    for suffix in ["/api/v1", "/api/v2"] {
        if value.ends_with(suffix) {
            value.truncate(value.len() - suffix.len());
            value = value.trim_end_matches('/').to_owned();
            break;
        }
    }
    Ok(value)
}

fn validate_endpoint_key(key: &str) -> anyhow::Result<()> {
    ensure!(
        key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid endpoint key"
    );
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn routes_change_without_merging_server_pins_or_legacy_http_accounts() {
        let original = ConnectionDescriptor {
            version: 1,
            server_id: Uuid::new_v4(),
            endpoint_key: "ab".repeat(32),
            addresses: vec!["media.example:33111".into()],
            directory_url: None,
        };
        let first = ServerProfile::parse(&original.to_link().unwrap()).unwrap();
        let mut moved = original.clone();
        moved.addresses = vec!["[2001:db8::4]:33112".into()];
        moved.directory_url = Some("https://directory.example".into());
        assert_eq!(
            first.identity_key().unwrap(),
            moved.identity_key().unwrap()
        );
        assert_eq!(
            normalize_identity(&first.saved_endpoint().unwrap()).unwrap(),
            first.identity_key().unwrap()
        );
        assert_eq!(
            normalize_identity(&first.identity_key().unwrap()).unwrap(),
            first.identity_key().unwrap()
        );
        assert!(ServerProfile::parse(&first.identity_key().unwrap()).is_err());
        moved.endpoint_key = "cd".repeat(32);
        assert_ne!(
            first.identity_key().unwrap(),
            moved.identity_key().unwrap()
        );
        moved = original.clone();
        moved.server_id = Uuid::new_v4();
        assert_ne!(
            first.identity_key().unwrap(),
            moved.identity_key().unwrap()
        );
        assert_ne!(
            first.identity_key().unwrap(),
            ServerProfile::parse("https://media.example:33111")
                .unwrap()
                .identity_key()
                .unwrap()
        );
        assert_eq!(
            normalize_http_endpoint("https://EXAMPLE.org:443/Ferrex/api/v1/")
                .unwrap(),
            "https://example.org/Ferrex"
        );
        assert_ne!(
            normalize_identity("https://example.org/Ferrex").unwrap(),
            normalize_identity("https://example.org/ferrex").unwrap()
        );
    }
}
