//! Real UDP/TCP sockets in owned Linux namespaces, with no route to production.
use std::{
    collections::BTreeMap, net::Ipv4Addr, path::PathBuf, sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use futures_util::{FutureExt, StreamExt};
use iroh::{
    Endpoint, EndpointAddr, RelayMap, RelayMode, TransportAddr,
    endpoint::{
        Connection, PathEvent, PathEventStream, PathId, PathStats,
        QuicTransportConfig, presets,
    },
    tls::CaTlsConfig,
};
use iroh_relay::server::{
    CertConfig, QuicConfig, RelayConfig, Server, ServerConfig, TlsConfig,
    testing::self_signed_tls_certs_and_config,
};
use patchbay::{Device, Firewall, IpSupport, Lab, Nat, Router};
use tokio::{process::Child, sync::oneshot, task::JoinHandle};

pub const ALPN: &[u8] = b"ferrex/assisted-direct-prototype/1";
pub const WAIT: Duration = Duration::from_secs(15);

pub struct Network {
    pub lab: Lab,
    pub client: Device,
    pub server: Device,
    pub client_nat: Router,
    pub server_nat: Router,
    pub relay_map: RelayMap,
    pub output: PathBuf,
    client_key: iroh::SecretKey,
    server_key: iroh::SecretKey,
    relay: JoinHandle<()>,
    relay_stop: Option<oneshot::Sender<()>>,
    capture: Child,
}

impl Network {
    pub async fn new(name: &str, blocked: bool) -> Result<Self> {
        let base = std::env::var_os("FERREX_ASSISTED_OUTPUT")
            .map(PathBuf::from).context("set FERREX_ASSISTED_OUTPUT to an evidence directory outside the source tree")?;
        let output = base.join(name);
        std::fs::create_dir_all(&output)?;
        ensure!(
            std::fs::read_dir(&output)?.next().is_none(),
            "use a fresh evidence directory"
        );
        let lab = Lab::builder().label(name).build().await?;
        let dc = lab
            .add_router("dc")
            .ip_support(IpSupport::V4Only)
            .build()
            .await?;
        let relay_device =
            lab.add_device("relay").uplink(dc.id()).build().await?;
        lab.dns_server()?
            .set_host("relay.test", relay_device.ip().unwrap().into())?;
        let client_nat = lab
            .add_router("home-client")
            .ip_support(IpSupport::V4Only)
            .nat(Nat::Moderate)
            .build()
            .await?;
        let server_nat = lab
            .add_router("home-server")
            .ip_support(IpSupport::V4Only)
            .nat(Nat::Moderate)
            .build()
            .await?;
        if blocked {
            client_nat.set_firewall(Firewall::Corporate).await?;
            server_nat.set_firewall(Firewall::Corporate).await?;
        }
        let client = lab
            .add_device("client")
            .uplink(client_nat.id())
            .build()
            .await?;
        let server = lab
            .add_device("server")
            .uplink(server_nat.id())
            .build()
            .await?;
        let (ready_tx, ready_rx) = oneshot::channel();
        let (stop_tx, stop_rx) = oneshot::channel();
        let relay = relay_device.spawn(async move |_| {
            let (_, tls) = self_signed_tls_certs_and_config();
            let mut relay = RelayConfig::new((Ipv4Addr::UNSPECIFIED, 80));
            relay.tls = Some(TlsConfig::new(
                (Ipv4Addr::UNSPECIFIED, 443),
                CertConfig::Manual { server_config: tls },
            ));
            let mut config = ServerConfig::default();
            config.relay = Some(relay);
            config.quic = Some(QuicConfig::new((Ipv4Addr::UNSPECIFIED, 7842)));
            let server = Server::spawn(config).await.unwrap();
            ready_tx.send(()).unwrap();
            let _ = stop_rx.await;
            println!(
                "relay: bytes_sent={} packets_sent={}",
                server.metrics().server.bytes_sent.get(),
                server.metrics().server.send_packets_sent.get()
            );
            server.shutdown().await.unwrap();
        })?;
        tokio::time::timeout(WAIT, ready_rx).await??;
        let relay_map = iroh_relay::RelayConfig::new(
            "https://relay.test".parse()?,
            Some(iroh_relay::RelayQuicConfig::new(7842)),
        )
        .into();
        let mut command = tokio::process::Command::new("tcpdump");
        command
            .args(["-U", "-i", "any", "-w"])
            .arg(output.join("network.pcap"))
            .kill_on_drop(true);
        let capture = lab.ix().spawn_command(command)?;
        // Wait for tcpdump to open the capture before starting any connection.
        tokio::time::timeout(WAIT, async {
            while !output.join("network.pcap").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;
        Ok(Self {
            lab,
            client,
            server,
            client_nat,
            server_nat,
            relay_map,
            output,
            client_key: iroh::SecretKey::generate(),
            server_key: iroh::SecretKey::generate(),
            relay,
            relay_stop: Some(stop_tx),
            capture,
        })
    }

    pub async fn endpoint(
        &self,
        device: &Device,
        name: &str,
    ) -> Result<Endpoint> {
        self.build_endpoint(device, name, false).await
    }

    pub async fn product_endpoint(
        &self,
        device: &Device,
        name: &str,
    ) -> Result<Endpoint> {
        self.build_endpoint(device, name, true).await
    }

    async fn build_endpoint(
        &self,
        device: &Device,
        name: &str,
        product: bool,
    ) -> Result<Endpoint> {
        let relay_map = self.relay_map.clone();
        let output = self.output.clone();
        let key = if name == "client" {
            self.client_key.clone()
        } else {
            self.server_key.clone()
        };
        let name = name.to_owned();
        device
            .spawn(async move |_| {
                let qlog = super::qlog::factory(&output, &name);
                let builder = if product {
                    ferrex_connect::assisted_builder_for_lab(
                        key, relay_map, qlog,
                    )?
                } else {
                    let config = QuicTransportConfig::builder()
                        .max_idle_timeout(Some(
                            Duration::from_secs(10).try_into()?,
                        ))
                        .default_path_max_idle_timeout(Duration::from_secs(3))
                        .default_path_keep_alive_interval(
                            Duration::from_millis(300),
                        )
                        .keep_alive_interval(Duration::from_millis(300))
                        .send_window(256 * 1024)
                        .max_concurrent_uni_streams(0u32.into())
                        .datagram_receive_buffer_size(None)
                        .datagram_send_buffer_size(0)
                        .qlog_factory(qlog)
                        .build();
                    Endpoint::builder(presets::Minimal)
                        .secret_key(key)
                        .alpns(vec![ALPN.to_vec()])
                        .relay_mode(RelayMode::Custom(relay_map))
                        .transport_config(config)
                };
                let endpoint = builder
                    // Only the private lab's throwaway self-signed relay certificate.
                    .ca_tls_config(CaTlsConfig::insecure_skip_verify())
                    .clear_address_lookup()
                    .clear_ip_transports()
                    .bind_addr((Ipv4Addr::UNSPECIFIED, 0))?
                    .bind()
                    .await?;
                tokio::time::timeout(WAIT, endpoint.online()).await?;
                anyhow::Ok(endpoint)
            })?
            .await?
    }

    pub async fn pair(&self) -> Result<Pair> {
        let (client, server) = tokio::try_join!(
            self.endpoint(&self.client, "client"),
            self.endpoint(&self.server, "server")
        )?;
        let target = EndpointAddr::from_parts(
            server.id(),
            server
                .addr()
                .addrs
                .into_iter()
                .filter(TransportAddr::is_relay),
        );
        ensure!(target.addrs.iter().all(TransportAddr::is_relay));
        let server_config = Arc::new(
            server
                .create_server_config_builder(vec![ALPN.to_vec()])
                .set_migration(false)
                .build(),
        );
        let (client_conn, server_conn) = tokio::time::timeout(WAIT, async {
            tokio::try_join!(
                async {
                    client
                        .connect(target, ALPN)
                        .await
                        .context("relay bootstrap")
                },
                async {
                    server
                        .accept()
                        .await
                        .context("endpoint closed")?
                        .accept_with(server_config)?
                        .await
                        .context("accept bootstrap")
                }
            )
        })
        .await??;
        ensure!(
            client_conn.paths().iter().any(|p| p.is_relay()),
            "bootstrap did not open a relay path"
        );
        let client_audit = Audit::new(client_conn.clone());
        let server_audit = Audit::new(server_conn.clone());
        Ok(Pair {
            client,
            server,
            client_conn,
            server_conn,
            client_audit,
            server_audit,
        })
    }

    pub async fn cut_direct(&self, cut: bool) -> Result<()> {
        for router in [&self.client_nat, &self.server_nat] {
            // Priority -100 precedes conntrack's established-flow accept rules.
            // TCP to the relay remains usable. DNS is irrelevant after bootstrap.
            let script = if cut {
                "add table inet ferrex_cut\nadd chain inet ferrex_cut forward { type filter hook forward priority -100; policy accept; }\nadd rule inet ferrex_cut forward meta l4proto udp counter drop\n"
            } else {
                "delete table inet ferrex_cut\n"
            };
            router
                .spawn(async move |_| {
                    use tokio::io::AsyncWriteExt;
                    let mut child = tokio::process::Command::new("nft")
                        .args(["-f", "-"])
                        .stdin(std::process::Stdio::piped())
                        .spawn()?;
                    child
                        .stdin
                        .take()
                        .unwrap()
                        .write_all(script.as_bytes())
                        .await?;
                    ensure!(
                        child.wait().await?.success(),
                        "fault injection failed"
                    );
                    anyhow::Ok(())
                })?
                .await??;
        }
        Ok(())
    }

    pub async fn stop_relay(&mut self) -> Result<()> {
        if let Some(stop) = self.relay_stop.take() {
            let _ = stop.send(());
        }
        tokio::time::timeout(WAIT, &mut self.relay).await??;
        Ok(())
    }

    pub async fn close(mut self) -> Result<()> {
        if self.relay_stop.is_some() {
            self.stop_relay().await?;
        }
        stop_capture(&mut self.capture).await?;
        self.lab.cleanup();
        Ok(())
    }
}
impl Drop for Network {
    fn drop(&mut self) {
        self.relay.abort();
    }
}

pub struct Pair {
    pub client: Endpoint,
    pub server: Endpoint,
    pub client_conn: Connection,
    pub server_conn: Connection,
    pub client_audit: Audit,
    pub server_audit: Audit,
}
impl Pair {
    pub fn assert_no_relay_data(&mut self) -> Result<()> {
        self.client_audit.assert_no_relay_data("client")?;
        self.server_audit.assert_no_relay_data("server")
    }
    pub async fn close(mut self) -> Result<()> {
        self.client_conn.close(0u32.into(), b"fixture done");
        self.server_conn.close(0u32.into(), b"fixture done");
        tokio::join!(self.client.close(), self.server.close());
        self.client_audit.report("client final")?;
        self.server_audit.report("server final")?;
        Ok(())
    }
}

/// Retains closed-path counters and fails if the observer loses events. qlogs and
/// a wire capture provide independent records (plaintext marker searches do not).
pub struct Audit {
    connection: Connection,
    events: PathEventStream,
    paths: BTreeMap<PathId, (TransportAddr, PathStats)>,
}
impl Audit {
    fn new(connection: Connection) -> Self {
        let events = connection.path_events();
        Self {
            connection,
            events,
            paths: BTreeMap::new(),
        }
    }
    fn refresh(&mut self) -> Result<()> {
        while let Some(Some(event)) = self.events.next().now_or_never() {
            match event {
                PathEvent::Closed {
                    id,
                    remote_addr,
                    last_stats,
                    ..
                } => {
                    self.paths.insert(id, (remote_addr, *last_stats));
                }
                PathEvent::Lagged { missed, .. } => {
                    bail!("audit lost {missed} path events")
                }
                _ => {}
            }
        }
        for path in self.connection.paths().iter() {
            self.paths
                .insert(path.id(), (path.remote_addr().clone(), path.stats()));
        }
        Ok(())
    }
    pub fn report(&mut self, label: &str) -> Result<()> {
        self.refresh()?;
        for (id, (addr, stats)) in &self.paths {
            println!(
                "{label} path={id} addr={addr} tx_stream={} rx_stream={} tx_datagram={} rx_datagram={} tx_bytes={} rx_bytes={} lost={}",
                stats.frame_tx.stream,
                stats.frame_rx.stream,
                stats.frame_tx.datagram,
                stats.frame_rx.datagram,
                stats.udp_tx.bytes,
                stats.udp_rx.bytes,
                stats.lost_packets
            );
        }
        Ok(())
    }
    pub fn relay_streams(&mut self) -> Result<u64> {
        self.refresh()?;
        Ok(self
            .paths
            .values()
            .filter(|(a, _)| a.is_relay())
            .map(|(_, s)| s.frame_tx.stream + s.frame_rx.stream)
            .sum())
    }
    pub fn assert_no_relay_data(&mut self, label: &str) -> Result<()> {
        self.report(label)?;
        for (id, (addr, stats)) in &self.paths {
            if addr.is_relay() {
                ensure!(
                    stats.frame_tx.stream == 0
                        && stats.frame_rx.stream == 0
                        && stats.frame_tx.datagram == 0
                        && stats.frame_rx.datagram == 0,
                    "{label}: application frame crossed relay path {id}"
                );
            }
        }
        Ok(())
    }
}

/// Ask the owned tcpdump process to flush and report capture drops before exit.
pub async fn stop_capture(capture: &mut Child) -> Result<()> {
    let pid = capture.id().context("capture process exited early")?;
    ensure!(
        tokio::process::Command::new("bash")
            .args(["-c", "kill -INT \"$1\"", "bash"])
            .arg(pid.to_string())
            .status()
            .await?
            .success(),
        "could not stop owned capture"
    );
    ensure!(
        tokio::time::timeout(WAIT, capture.wait()).await??.success(),
        "capture failed"
    );
    Ok(())
}
