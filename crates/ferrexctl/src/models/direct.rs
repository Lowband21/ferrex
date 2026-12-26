//! Direct access is opt-in and never changes the conventional HTTP listener.
use anyhow::{Context, ensure};
use ferrex_settings::{Settings, catalog::remote};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
};

/// The file with the key that paired devices know this server by. It lies in
/// the server's home unless a setting names another place. A backup has it by
/// this name in any case, and so a restore puts it into the home.
pub const IDENTITY: &str = "remote.json";

/// Listener, identity and address publication settings for direct access.
#[derive(Clone, Debug)]
pub struct DirectConfig {
    /// Whether to start the direct listener.
    pub enabled: bool,
    /// Local UDP address and port.
    pub bind: SocketAddr,
    /// Persistent private file; never a cache or generated release input.
    pub key_file: PathBuf,
    /// Addresses clients can try, which may differ from the local binding.
    pub advertised_addresses: Vec<String>,
    /// Request that a compatible gateway map the listener's UDP port.
    pub map_port: bool,
    /// Optional HTTPS directory for signed address updates.
    pub directory_url: Option<String>,
    /// Publish signed address records to the configured directory.
    pub publish: bool,
    /// Optional HTTPS relay that helps clients find a direct path to this
    /// server. It carries connection setup only, never Ferrex data.
    pub relay_url: Option<String>,
}

impl DirectConfig {
    /// The catalog checks each value. What is checked here also has to hold
    /// for values that a file or the environment gave.
    pub(crate) fn from_settings(
        settings: &Settings,
        home: &Path,
    ) -> anyhow::Result<Self> {
        let enabled = settings.get(&remote::ENABLED);
        let bind: SocketAddr = settings
            .get(&remote::LISTEN)
            .parse()
            .context("remote.listen must be a socket address")?;
        ensure!(
            bind.port() != 0 && !bind.ip().is_multicast(),
            "remote.listen needs a fixed unicast UDP port"
        );
        let key_file = settings
            .get(&remote::IDENTITY)
            .unwrap_or_else(|| home.join(IDENTITY));
        let publish = settings.get(&remote::PUBLISH);
        let map_port = settings.get(&remote::MAP_PORT);
        let advertised_addresses = settings.get(&remote::ADDRESSES);
        let directory_url = settings.get(&remote::DIRECTORY);
        ensure!(
            !publish
                || (enabled
                    && directory_url.is_some()
                    && (!advertised_addresses.is_empty() || map_port)),
            "publication requires direct access, an HTTPS directory and \
             advertised addresses or requested gateway mapping"
        );
        Ok(Self {
            enabled,
            bind,
            key_file,
            advertised_addresses,
            map_port,
            directory_url,
            publish,
            relay_url: settings.get(&remote::RELAY),
        })
    }
}
