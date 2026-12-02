//! Runtime facts for the owner. A bind or gateway lease is not an internet probe.
use ferrex_connect::{
    Endpoint,
    discovery::{is_public_candidate, unix_now},
    persistence::{atomic_json, read_json},
};
use serde::{Deserialize, Serialize};
use std::{
    net::{SocketAddr, SocketAddrV4},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GatewayMapping {
    Disabled,
    Requested,
    Active { address: SocketAddrV4 },
    Unavailable,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectReport {
    pub version: u32,
    pub server_id: Uuid,
    pub endpoint_key: String,
    pub bind: SocketAddr,
    pub running: bool,
    pub updated_at: u64,
    pub mapping: GatewayMapping,
    pub public_candidates: Vec<String>,
}
impl DirectReport {
    pub fn matches(
        &self,
        config: &ferrexctl::models::direct::DirectConfig,
        server: Uuid,
        key: &str,
        now: u64,
    ) -> bool {
        self.version == 1
            && self.running
            && self.server_id == server
            && self.endpoint_key == key
            && self.bind == config.bind
            && self.updated_at <= now.saturating_add(30)
            && now.saturating_sub(self.updated_at) <= 90
            && self.public_candidates.len() <= 8
            && self.public_candidates.iter().all(|address| {
                address.parse::<SocketAddr>().is_ok_and(is_public_candidate)
            })
    }
}
pub fn report_path(key: &Path) -> PathBuf {
    key.with_extension("status.json")
}
pub fn read_report(key: &Path) -> anyhow::Result<Option<DirectReport>> {
    read_json(&report_path(key), 16 * 1024)
}

/// Own one mapper after explicit opt-in; Iroh's duplicate mapper stays disabled.
pub async fn mapping_loop(
    endpoint: Endpoint,
    client: portmapper::Client,
    status: watch::Sender<GatewayMapping>,
    cancel: CancellationToken,
) {
    let mut lease = client.watch_external_address();
    let mut previous = None;
    let began = Instant::now();
    let mut poll = tokio::time::interval(Duration::from_secs(30));
    loop {
        let current = *lease.borrow_and_update();
        apply_mapping(&endpoint, &mut previous, current).await;
        status.send_replace(match current {
            Some(address) => GatewayMapping::Active { address },
            None if began.elapsed() < Duration::from_secs(30) => {
                GatewayMapping::Requested
            }
            None => GatewayMapping::Unavailable,
        });
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                client.deactivate();
                let _ = tokio::time::timeout(Duration::from_secs(2), async {
                    loop {
                        let active = lease.borrow_and_update().is_some();
                        if !active || lease.changed().await.is_err() { break; }
                    }
                }).await;
                apply_mapping(&endpoint, &mut previous, None).await;
                status.send_replace(GatewayMapping::Disabled);
                break;
            },
            changed = lease.changed() => if changed.is_err() {
                apply_mapping(&endpoint, &mut previous, None).await;
                status.send_replace(GatewayMapping::Unavailable); break;
            },
            _ = poll.tick() => client.procure_mapping(),
        }
    }
}

async fn apply_mapping(
    endpoint: &Endpoint,
    previous: &mut Option<SocketAddrV4>,
    current: Option<SocketAddrV4>,
) {
    if *previous == current {
        return;
    }
    if let Some(old) = previous.take() {
        endpoint.remove_external_addr(&SocketAddr::V4(old)).await;
    }
    if let Some(address) = current {
        endpoint.add_external_addr(SocketAddr::V4(address)).await;
    }
    *previous = current;
}

pub async fn report_loop(
    endpoint: Endpoint,
    server_id: Uuid,
    bind: SocketAddr,
    key_file: PathBuf,
    mut mapping: watch::Receiver<GatewayMapping>,
    cancel: CancellationToken,
) {
    let mut poll = tokio::time::interval(Duration::from_secs(30));
    let mut watch_open = true;
    loop {
        let running = !cancel.is_cancelled() && !endpoint.is_closed();
        let mut public_candidates: Vec<_> = endpoint
            .addr()
            .ip_addrs()
            .copied()
            .filter(|address| is_public_candidate(*address))
            .map(|address| address.to_string())
            .collect();
        public_candidates.sort();
        public_candidates.dedup();
        public_candidates.truncate(8);
        let report = DirectReport {
            version: 1,
            server_id,
            endpoint_key: endpoint.id().to_string(),
            bind,
            running,
            updated_at: unix_now().unwrap_or(0),
            mapping: mapping.borrow_and_update().clone(),
            public_candidates,
        };
        if atomic_json(&report_path(&key_file), &report).is_err() {
            tracing::warn!("could not save direct connection status");
        }
        if !running {
            break;
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {},
            changed = mapping.changed(), if watch_open => if changed.is_err() { watch_open = false; },
            _ = poll.tick() => {},
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn wait_candidate(
        endpoint: &Endpoint,
        address: SocketAddrV4,
        present: bool,
    ) {
        tokio::time::timeout(Duration::from_secs(2), async {
            while endpoint
                .addr()
                .ip_addrs()
                .any(|candidate| *candidate == SocketAddr::V4(address))
                != present
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("external address observation");
    }

    #[tokio::test]
    async fn reported_lease_changes_only_the_owned_external_candidate() {
        // Feed the observer directly: never construct a gateway client in a test.
        let endpoint = ferrex_connect::direct_endpoint(
            ferrex_connect::SecretKey::generate(),
            "127.0.0.1:0".parse().unwrap(),
            false,
            None,
        )
        .await
        .unwrap();
        let mut previous = None;
        let first = "8.8.8.8:33111".parse().unwrap();
        let second = "1.1.1.1:33112".parse().unwrap();
        apply_mapping(&endpoint, &mut previous, Some(first)).await;
        wait_candidate(&endpoint, first, true).await;
        apply_mapping(&endpoint, &mut previous, Some(second)).await;
        wait_candidate(&endpoint, first, false).await;
        wait_candidate(&endpoint, second, true).await;
        apply_mapping(&endpoint, &mut previous, None).await;
        wait_candidate(&endpoint, second, false).await;
        assert!(!endpoint.bound_sockets().is_empty());
        endpoint.close().await;
    }

    #[tokio::test]
    async fn disabled_mapping_report_survives_closed_watch_and_records_shutdown()
     {
        let endpoint = ferrex_connect::direct_endpoint(
            ferrex_connect::SecretKey::generate(),
            "127.0.0.1:0".parse().unwrap(),
            false,
            None,
        )
        .await
        .unwrap();
        let temp = tempfile::tempdir().unwrap();
        let key = temp.path().join("identity.json");
        let server = Uuid::new_v4();
        let config = ferrexctl::models::direct::DirectConfig {
            enabled: true,
            bind: "127.0.0.1:33111".parse().unwrap(),
            key_file: Some(key.clone()),
            advertised_addresses: vec![],
            map_port: false,
            directory_url: None,
            publish: false,
            relay_url: None,
        };
        let (sender, receiver) = watch::channel(GatewayMapping::Disabled);
        drop(sender);
        let cancel = CancellationToken::new();
        let task = tokio::spawn(report_loop(
            endpoint.clone(),
            server,
            config.bind,
            key.clone(),
            receiver,
            cancel.clone(),
        ));
        tokio::time::timeout(Duration::from_secs(2), async {
            while read_report(&key).unwrap().is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let report = read_report(&key).unwrap().unwrap();
        assert!(report.matches(
            &config,
            server,
            &endpoint.id().to_string(),
            report.updated_at
        ));
        assert!(!report.matches(
            &config,
            Uuid::new_v4(),
            &endpoint.id().to_string(),
            report.updated_at
        ));
        assert!(!report.matches(
            &config,
            server,
            &endpoint.id().to_string(),
            report.updated_at + 91
        ));
        assert!(
            !task.is_finished(),
            "a disabled mapper must not end reporting"
        );
        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        let report = read_report(&key).unwrap().unwrap();
        assert!(!report.running);
        assert!(!report.matches(
            &config,
            server,
            &endpoint.id().to_string(),
            report.updated_at
        ));
        endpoint.close().await;
    }
}
