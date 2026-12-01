//! Optional publication has no media path and never delays server startup.
use anyhow::{Context, ensure};
use ferrex_connect::{
    SecretKey,
    discovery::{
        AddressRecord, DirectoryClient, PublicationReceipt,
        SignedAddressRecord, is_public_candidate, unix_now,
    },
    persistence::StateDirectory,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sequence {
    version: u32,
    server_id: Uuid,
    endpoint_key: String,
    reserved: u64,
}

/// Public information only; owner CLI reads it without access to the running task.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishedConnection {
    pub directory_url: String,
    pub record: SignedAddressRecord,
    pub receipt: PublicationReceipt,
}

pub fn state_path(key_file: &Path) -> PathBuf {
    key_file.with_extension("publication")
}

#[derive(Debug)]
struct PublisherState {
    disk: StateDirectory,
    sequence: Sequence,
}
impl PublisherState {
    fn open(
        key_file: &Path,
        server_id: Uuid,
        key: &SecretKey,
    ) -> anyhow::Result<Self> {
        let disk = StateDirectory::open(&state_path(key_file))?;
        let sequence =
            disk.read::<Sequence>("sequence.json", 4096)?
                .unwrap_or(Sequence {
                    version: 1,
                    server_id,
                    endpoint_key: key.public().to_string(),
                    reserved: 0,
                });
        ensure!(
            sequence.version == 1
                && sequence.server_id == server_id
                && sequence.endpoint_key == key.public().to_string(),
            "publication state does not match the server identity"
        );
        Ok(Self { disk, sequence })
    }
    fn reserve(&mut self) -> anyhow::Result<u64> {
        self.sequence.reserved = self
            .sequence
            .reserved
            .checked_add(1)
            .context("publication sequence exhausted")?;
        self.disk.write("sequence.json", &self.sequence)?;
        Ok(self.sequence.reserved)
    }
}

pub fn start(
    config: ferrexctl::models::direct::DirectConfig,
    server_id: Uuid,
    key: SecretKey,
    endpoint: ferrex_connect::Endpoint,
    cancel: CancellationToken,
    tasks: &TaskTracker,
) {
    tasks.spawn(async move {
        // Invalid/corrupt sequence state disables publication, not ordinary service.
        let result = async {
            let mut state = PublisherState::open(config.key_file.as_deref().context("missing identity path")?, server_id, &key)?;
            let directory = config.directory_url.as_deref().context("missing publication directory")?;
            let client = DirectoryClient::new(directory)?;
            loop {
                let result = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Ok::<_, anyhow::Error>(()),
                    result = publish_once(&config, &key, server_id, &endpoint, &client, &mut state) => result,
                };
                if result.is_err() { tracing::warn!("direct address publication unavailable; direct service continues with configured addresses"); }
                tokio::select! { biased; _ = cancel.cancelled() => return Ok(()), _ = tokio::time::sleep(std::time::Duration::from_secs(120)) => {} }
            }
        }.await;
        if result.is_err() { tracing::error!("direct publication state could not be opened; check its permissions, identity binding and backup"); }
    });
}

async fn publish_once(
    config: &ferrexctl::models::direct::DirectConfig,
    key: &SecretKey,
    server_id: Uuid,
    endpoint: &ferrex_connect::Endpoint,
    client: &DirectoryClient,
    state: &mut PublisherState,
) -> anyhow::Result<()> {
    // At most eight owner hints, resolved concurrently so a broken DNS name
    // cannot hide another working candidate. Clients receive literals only.
    let resolved = futures_util::future::join_all(
        config.advertised_addresses.iter().map(|hint| async move {
            match tokio::time::timeout(
                std::time::Duration::from_secs(2),
                tokio::net::lookup_host(hint.as_str()),
            )
            .await
            {
                Ok(Ok(addresses)) => addresses
                    .take(16)
                    .filter(|a| is_public_candidate(*a))
                    .map(|a| a.to_string())
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            }
        }),
    )
    .await;
    let mut addresses: Vec<_> = resolved.into_iter().flatten().collect();
    if config.map_port {
        addresses.extend(
            endpoint
                .addr()
                .ip_addrs()
                .copied()
                .filter(|address| is_public_candidate(*address))
                .map(|address| address.to_string()),
        );
    }
    addresses.sort();
    addresses.dedup();
    addresses.truncate(8);
    ensure!(!addresses.is_empty(), "no public candidates to publish");
    let now = unix_now()?;
    // Reserve durably BEFORE any outgoing publication, including failed POSTs.
    let sequence = state.reserve()?;
    let record = SignedAddressRecord::sign(
        key,
        AddressRecord {
            version: 1,
            server_id,
            endpoint_key: key.public().to_string(),
            sequence,
            issued_at: now,
            expires_at: now.checked_add(300).context("invalid clock")?,
            addresses,
        },
    )?;
    let receipt = client.publish(&record).await?;
    state.disk.write(
        "published.json",
        &PublishedConnection {
            directory_url: config
                .directory_url
                .clone()
                .context("missing directory")?,
            record,
            receipt,
        },
    )?;
    tracing::debug!(sequence, "direct address record published");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reserved_sequences_survive_failures_restarts_and_exclude_other_writers()
    {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("identity.json");
        let key = SecretKey::generate();
        let server = Uuid::new_v4();
        let mut first = PublisherState::open(&path, server, &key).unwrap();
        assert_eq!(first.reserve().unwrap(), 1); // Imagine the POST response was lost.
        assert!(PublisherState::open(&path, server, &key).is_err());
        drop(first);
        let mut resumed = PublisherState::open(&path, server, &key).unwrap();
        assert_eq!(resumed.reserve().unwrap(), 2);
        drop(resumed);
        assert!(PublisherState::open(&path, Uuid::new_v4(), &key).is_err());
        std::fs::write(state_path(&path).join("sequence.json"), "partial")
            .unwrap();
        assert!(PublisherState::open(&path, server, &key).is_err());
    }
}
