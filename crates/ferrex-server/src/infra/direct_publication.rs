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
use std::time::Duration;
use tokio::{sync::watch, time::Instant};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

use super::direct_status::GatewayMapping;

const REFRESH: Duration = Duration::from_secs(120);
// The directory accepts six publications per minute from an endpoint.
const MIN_PUBLISH_INTERVAL: Duration = Duration::from_secs(11);
/// The last address that the directory took.
pub const PUBLISHED: &str = "published.json";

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
        let endpoint_key = key.public().to_string();
        let found = disk.read::<Sequence>("sequence.json", 4096)?;
        // The backup of another server brings its identity along. What the
        // one from before has published means nothing then.
        let ours = found.filter(|found| {
            found.server_id == server_id && found.endpoint_key == endpoint_key
        });
        let sequence = match ours {
            Some(sequence) => sequence,
            // The directory only takes higher numbers. A server that came out
            // of a backup does not know its last one, but the time is higher:
            // each number stands for several seconds.
            None => {
                let _ = std::fs::remove_file(disk.path().join(PUBLISHED));
                Sequence {
                    version: 1,
                    server_id,
                    endpoint_key,
                    reserved: unix_now()?,
                }
            }
        };
        ensure!(sequence.version == 1, "unknown kind of publication state");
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
    mut mapping: watch::Receiver<GatewayMapping>,
    cancel: CancellationToken,
    tasks: &TaskTracker,
) {
    tasks.spawn(async move {
        // Invalid/corrupt sequence state disables publication, not ordinary service.
        let result = async {
            let mut state = PublisherState::open(&config.key_file, server_id, &key)?;
            let directory = config.directory_url.as_deref().context("missing publication directory")?;
            let client = DirectoryClient::new(directory)?;
            let mut delay = Duration::from_secs(2);
            let mut allowed = Instant::now();
            loop {
                let observed = mapping.borrow_and_update().clone();
                let sequence = state.sequence.reserved;
                let result = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Ok::<_, anyhow::Error>(()),
                    result = publish_once(&config, &key, server_id, &endpoint, &mapping, &client, &mut state) => result,
                };
                // No candidate means no outgoing request. In particular a
                // gateway lease learned just after startup can publish now.
                if state.sequence.reserved != sequence {
                    allowed = Instant::now() + MIN_PUBLISH_INTERVAL;
                }
                let refresh = if result.is_ok() {
                    delay = Duration::from_secs(2);
                    REFRESH
                } else {
                    tracing::warn!("direct address publication unavailable; direct service continues with configured addresses");
                    let retry = delay;
                    delay = (delay * 2).min(REFRESH);
                    retry
                };
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Ok(()),
                    _ = next_publication(&mut mapping, &observed, refresh, allowed) => {}
                }
            }
        }.await;
        if result.is_err() { tracing::error!("direct publication state could not be opened; check its permissions, identity binding and backup"); }
    });
}

/// A mapper reports its state every poll. Only changes can accelerate
/// publication. A disabled mapper drops its sender, which must not spin.
async fn next_publication(
    mapping: &mut watch::Receiver<GatewayMapping>,
    observed: &GatewayMapping,
    refresh: Duration,
    allowed: Instant,
) {
    let changed = tokio::select! {
        _ = tokio::time::sleep(refresh) => false,
        Ok(_) = mapping.wait_for(|now| now != observed) => true,
    };
    if changed {
        // Iroh refreshes the endpoint address snapshot asynchronously.
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    tokio::time::sleep_until(allowed).await;
}

fn select_candidates(
    mut addresses: Vec<String>,
    mapping: Option<&GatewayMapping>,
) -> Vec<String> {
    addresses.sort();
    addresses.dedup();
    // The address snapshot can still be catching up with the mapper. Keep
    // the current public lease even when DNS fills the entire record.
    if let Some(GatewayMapping::Active { address }) = mapping
        && is_public_candidate((*address).into())
    {
        let lease = address.to_string();
        addresses.retain(|candidate| candidate != &lease);
        addresses.truncate(7);
        addresses.push(lease);
        addresses.sort();
    } else {
        addresses.truncate(8);
    }
    addresses
}

async fn publish_once(
    config: &ferrexctl::models::direct::DirectConfig,
    key: &SecretKey,
    server_id: Uuid,
    endpoint: &ferrex_connect::Endpoint,
    mapping: &watch::Receiver<GatewayMapping>,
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
    let addresses = select_candidates(
        addresses,
        config.map_port.then_some(&*mapping.borrow()),
    );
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
        PUBLISHED,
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
    fn public_lease_survives_stale_snapshot_and_full_dns_results() {
        let lease = GatewayMapping::Active {
            address: "93.184.216.34:43100".parse().unwrap(),
        };
        let old = (1..=10).map(|port| format!("1.1.1.1:{port}")).collect();
        let selected = select_candidates(old, Some(&lease));
        assert_eq!(selected.len(), 8);
        assert!(selected.windows(2).all(|w| w[0] < w[1]));
        assert!(selected.iter().any(|s| s == "93.184.216.34:43100"));
        let private = GatewayMapping::Active {
            address: "192.168.0.4:1234".parse().unwrap(),
        };
        assert!(select_candidates(vec![], Some(&private)).is_empty());
    }

    #[tokio::test]
    async fn a_new_mapping_wakes_publication_without_republishing_unchanged_leases()
     {
        let lease = GatewayMapping::Active {
            address: "203.0.113.1:43100".parse().unwrap(),
        };
        let (tx, mut rx) = watch::channel(GatewayMapping::Requested);
        tx.send_replace(lease.clone());
        let allowed = Instant::now() + Duration::from_millis(350);
        tokio::time::timeout(
            Duration::from_secs(2),
            next_publication(
                &mut rx,
                &GatewayMapping::Requested,
                REFRESH,
                allowed,
            ),
        )
        .await
        .expect("a lease arriving during a failed publication did not wake it");
        assert!(Instant::now() >= allowed);
        tx.send_replace(lease.clone());
        drop(tx);
        let start = Instant::now();
        let delay = Duration::from_millis(350);
        next_publication(&mut rx, &lease, delay, start).await;
        assert!(start.elapsed() >= delay);
    }
    #[test]
    fn reserved_sequences_survive_failures_restarts_and_exclude_other_writers()
    {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("identity.json");
        let key = SecretKey::generate();
        let server = Uuid::new_v4();
        let now = unix_now().unwrap();
        let mut first = PublisherState::open(&path, server, &key).unwrap();
        let lost = first.reserve().unwrap(); // Imagine the POST response was lost.
        assert!(lost > now, "a restored server could not publish any more");
        assert!(PublisherState::open(&path, server, &key).is_err());
        drop(first);
        let mut resumed = PublisherState::open(&path, server, &key).unwrap();
        assert_eq!(resumed.reserve().unwrap(), lost + 1);
        resumed.sequence.reserved += 1_000;
        resumed.reserve().unwrap();
        drop(resumed);
        // Another server came out of a backup, or it has a new key.
        let published = state_path(&path).join(PUBLISHED);
        for (server, key) in
            [(Uuid::new_v4(), &key), (server, &SecretKey::generate())]
        {
            std::fs::write(&published, "{}").unwrap();
            let mut other = PublisherState::open(&path, server, key).unwrap();
            let number = other.reserve().unwrap();
            assert!(number > now && number < lost + 1_000, "{number}");
            assert!(!published.exists());
        }
        std::fs::write(state_path(&path).join("sequence.json"), "partial")
            .unwrap();
        assert!(PublisherState::open(&path, server, &key).is_err());
    }
}
