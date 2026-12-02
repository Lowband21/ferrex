//! Direct access is opt-in and never changes the conventional HTTP listener.
use super::sources::EnvConfig;
use anyhow::{Context, ensure};
use std::{net::SocketAddr, path::PathBuf};

#[derive(Clone, Debug)]
pub struct DirectConfig {
    pub enabled: bool,
    pub bind: SocketAddr,
    /// Persistent private file; never a cache or generated release input.
    pub key_file: Option<PathBuf>,
    pub advertised_addresses: Vec<String>,
    pub map_port: bool,
    pub directory_url: Option<String>,
    pub publish: bool,
    /// Optional HTTPS relay that helps clients find a direct path to this
    /// server. It carries connection setup only, never Ferrex data.
    pub relay_url: Option<String>,
}

impl DirectConfig {
    pub(crate) fn from_source(env: &EnvConfig) -> anyhow::Result<Self> {
        let enabled =
            flag(env.direct_enabled.as_deref(), "FERREX_DIRECT_ENABLED")?;
        let map_port =
            flag(env.direct_map_port.as_deref(), "FERREX_DIRECT_MAP_PORT")?;
        let bind: SocketAddr = env
            .direct_bind
            .as_deref()
            .unwrap_or("0.0.0.0:33111")
            .parse()
            .context("FERREX_DIRECT_BIND must be a socket address")?;
        ensure!(
            bind.port() != 0 && !bind.ip().is_multicast(),
            "FERREX_DIRECT_BIND needs a fixed unicast UDP port"
        );
        if enabled {
            ensure!(
                env.direct_key_file
                    .as_ref()
                    .is_some_and(|p| p.is_absolute()),
                "set FERREX_DIRECT_KEY_FILE to an absolute persistent path before enabling remote access"
            );
        }
        let addresses = env.direct_addresses.clone().unwrap_or_default();
        let publish =
            flag(env.direct_publish.as_deref(), "FERREX_DIRECT_PUBLISH")?;
        let directory_url = env.direct_directory_url.clone();
        if let Some(url) = &directory_url {
            https_url(url, "FERREX_DIRECT_DIRECTORY_URL")?;
        }
        let relay_url = env.direct_relay_url.clone();
        if let Some(url) = &relay_url {
            https_url(url, "FERREX_DIRECT_RELAY_URL")?;
        }
        ensure!(
            !publish
                || (enabled
                    && directory_url.is_some()
                    && (!addresses.is_empty() || map_port)),
            "publication requires direct access, an HTTPS directory and advertised addresses or requested gateway mapping"
        );
        ensure!(
            addresses.len() <= 8 && addresses.iter().all(|a| a.len() <= 300),
            "too many or oversized direct addresses"
        );
        Ok(Self {
            enabled,
            bind,
            key_file: env.direct_key_file.clone(),
            advertised_addresses: addresses,
            map_port,
            directory_url,
            publish,
            relay_url,
        })
    }
}
fn https_url(value: &str, name: &str) -> anyhow::Result<()> {
    let url =
        url::Url::parse(value).with_context(|| format!("invalid {name}"))?;
    ensure!(
        url.as_str().len() <= 2048
            && url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "{name} must be HTTPS without credentials, query or fragment"
    );
    Ok(())
}
fn flag(value: Option<&str>, name: &str) -> anyhow::Result<bool> {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(false),
        Some(value) => crate::util::parse_bool(value)
            .with_context(|| format!("{name} must be true or false")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_defaults_need_no_identity_but_enabled_access_must_persist_one()
    {
        let mut env = EnvConfig::default();
        let default = DirectConfig::from_source(&env).unwrap();
        assert!(!default.enabled && !default.map_port && !default.publish);
        env.direct_enabled = Some("true".into());
        assert!(DirectConfig::from_source(&env).is_err());
        env.direct_key_file = Some("/var/lib/ferrex/direct.key".into());
        assert!(DirectConfig::from_source(&env).unwrap().enabled);
        env.direct_directory_url = Some("https://directory.example".into());
        assert!(!DirectConfig::from_source(&env).unwrap().publish);
        env.direct_publish = Some("true".into());
        assert!(DirectConfig::from_source(&env).is_err());
        env.direct_addresses = Some(vec!["media.example:33111".into()]);
        assert!(DirectConfig::from_source(&env).unwrap().publish);
        env.direct_directory_url = Some("http://directory.example".into());
        assert!(DirectConfig::from_source(&env).is_err());
        env.direct_directory_url = None;
        env.direct_publish = None;
        env.direct_enabled = Some("tru".into());
        assert!(DirectConfig::from_source(&env).is_err());
        env.direct_enabled = Some("true".into());
        env.direct_relay_url = Some("https://relay.example".into());
        assert!(DirectConfig::from_source(&env).unwrap().relay_url.is_some());
        env.direct_relay_url = Some("http://relay.example".into());
        assert!(DirectConfig::from_source(&env).is_err());
    }
}
