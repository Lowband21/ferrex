//! Exercise same-PathId migration using only public APIs and owned packets.
//! A local forwarding adapter moves an authenticated peer's control packets to
//! the relay. No application payload is injected into the relay by the adapter.
use super::lab::{ALPN, WAIT};
use anyhow::{Context, Result, ensure};
use futures_util::{SinkExt, StreamExt};
use iroh::{
    Endpoint, EndpointAddr, RelayMode, TransportAddr,
    endpoint::{QuicTransportConfig, presets},
};
use iroh_relay::{
    client::ClientBuilder,
    protos::relay::{ClientToRelayMsg, RelayToClientMsg},
    server::{RelayConfig, Server, ServerConfig},
};
use noq::StreamAffinity;
use std::{
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{net::UdpSocket, sync::mpsc};

/// Largest server datagram the buffered case forwards after the route change.
/// Observed control-only packets are under 64 bytes; payload packets in this
/// fixture exceed 1,200 bytes.
const MAX_CONTROL_DATAGRAM: usize = 128;

pub async fn run(name: &str) -> Result<()> {
    let allow_migration = name == "migration-positive-control";
    let buffered = name == "migration-buffered";
    let lab = patchbay::Lab::new().await?;
    let router = lab.add_router("local").build().await?;
    let device = lab
        .add_device("fixture")
        .uplink(router.id())
        .build()
        .await?;
    let output = PathBuf::from(
        std::env::var_os("FERREX_ASSISTED_OUTPUT")
            .context("evidence directory")?,
    )
    .join(name);
    std::fs::create_dir_all(&output)?;
    ensure!(
        std::fs::read_dir(&output)?.next().is_none(),
        "use a fresh evidence directory"
    );
    let mut command = tokio::process::Command::new("tcpdump");
    command
        .args(["-U", "-i", "lo", "-w"])
        .arg(output.join("network.pcap"))
        .kill_on_drop(true);
    let mut capture = device.spawn_command(command)?;
    tokio::time::timeout(WAIT, async {
        while !output.join("network.pcap").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    let result = device
        .spawn(async move |_| attempt(output, allow_migration, buffered).await)?
        .await?;
    super::lab::stop_capture(&mut capture).await?;
    lab.cleanup();
    result
}

async fn attempt(
    output: PathBuf,
    allow_migration: bool,
    buffered: bool,
) -> Result<()> {
    let mut config = ServerConfig::default();
    config.relay = Some(RelayConfig::new((Ipv4Addr::LOCALHOST, 0)));
    let relay = Server::spawn(config).await?;
    let relay_url = relay.http_url().unwrap();
    let relay_map =
        iroh_relay::RelayConfig::new(relay_url.clone(), None).into();
    let endpoint = |name: &str, mode| {
        Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .relay_mode(mode)
            .clear_address_lookup()
            .clear_ip_transports()
            .bind_addr((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .transport_config(
                QuicTransportConfig::builder()
                    .max_idle_timeout(Some(
                        Duration::from_secs(10).try_into().unwrap(),
                    ))
                    .send_window(if buffered { 4096 } else { 64 * 1024 })
                    .max_concurrent_uni_streams(0u32.into())
                    .datagram_send_buffer_size(0)
                    .keep_alive_interval(Duration::from_millis(100))
                    .default_path_keep_alive_interval(Duration::from_millis(
                        100,
                    ))
                    .datagram_receive_buffer_size(None)
                    .qlog_factory(super::qlog::factory(&output, name))
                    .build(),
            )
    };
    let server = endpoint("server", RelayMode::Custom(relay_map))
        .bind()
        .await?;
    let client = endpoint("client", RelayMode::Disabled).bind().await?;
    tokio::time::timeout(WAIT, server.online()).await?;
    let socket_addr = |endpoint: &Endpoint| -> SocketAddr {
        endpoint
            .addr()
            .addrs
            .iter()
            .find_map(|a| match a {
                TransportAddr::Ip(a) => Some(*a),
                _ => None,
            })
            .unwrap()
    };
    let server_addr = socket_addr(&server);
    let client_addr = socket_addr(&client);
    let proxy = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?);
    let proxy_addr = proxy.local_addr()?;
    let through_relay = Arc::new(AtomicBool::new(false));
    let drop_direct = Arc::new(AtomicBool::new(false));
    let forward_control = Arc::new(AtomicBool::new(false));
    let dropped = Arc::new(AtomicUsize::new(0));
    let (packets_tx, mut packets_rx) = mpsc::channel::<Vec<u8>>(64);
    let forward = tokio::spawn({
        let proxy = proxy.clone();
        let through_relay = through_relay.clone();
        let drop_direct = drop_direct.clone();
        let forward_control = forward_control.clone();
        let dropped = dropped.clone();
        async move {
            let mut bytes = vec![0; 65536];
            loop {
                let (size, from) = proxy.recv_from(&mut bytes).await?;
                if from == server_addr {
                    // Noq requeues STREAM data only once a packet is declared
                    // lost, which needs an ACK of a later packet; tail-loss
                    // probes carry only control frames. Once the server has
                    // processed relayed control, the buffered case passes
                    // server datagrams too small to hold payload (ACK, PING,
                    // IMMEDIATE_ACK) so that relayed ACKs drive loss detection
                    // and the outstanding flight must be retransmitted.
                    let control_only = size <= MAX_CONTROL_DATAGRAM
                        && forward_control.load(Ordering::SeqCst);
                    if !drop_direct.load(Ordering::SeqCst) || control_only {
                        proxy.send_to(&bytes[..size], client_addr).await?;
                    } else {
                        dropped.fetch_add(size, Ordering::SeqCst);
                    }
                } else if from == client_addr {
                    if through_relay.load(Ordering::SeqCst) {
                        packets_tx.send(bytes[..size].to_vec()).await?;
                    } else {
                        proxy.send_to(&bytes[..size], server_addr).await?;
                    }
                }
            }
            #[allow(unreachable_code)]
            anyhow::Ok(())
        }
    });
    let target =
        EndpointAddr::from_parts(server.id(), [TransportAddr::Ip(proxy_addr)]);
    let server_config = Arc::new(
        server
            .create_server_config_builder(vec![ALPN.to_vec()])
            .set_migration(allow_migration)
            .build(),
    );
    let (client_conn, server_conn) = tokio::time::timeout(WAIT, async {
        tokio::try_join!(
            async { client.connect(target, ALPN).await.context("direct dial") },
            async {
                server
                    .accept()
                    .await
                    .context("server closed")?
                    .accept_with(server_config)?
                    .await
                    .context("direct accept")
            }
        )
    })
    .await??;
    let client_path = client_conn
        .paths()
        .iter()
        .find(|p| p.remote_addr() == &TransportAddr::Ip(proxy_addr))
        .context("client proxy path")?
        .id();
    let server_path = server_conn
        .paths()
        .iter()
        .find(|p| p.remote_addr() == &TransportAddr::Ip(proxy_addr))
        .context("server proxy path")?
        .id();
    let (mut request, mut response) = client_conn.open_bi().await?;
    request.set_affinity(StreamAffinity::Sticky(client_path))?;
    request.write_all(b"probe").await?;
    let (mut media, mut incoming) = server_conn.accept_bi().await?;
    media.set_affinity(StreamAffinity::Sticky(server_path))?;
    let mut before = [0; 5];
    incoming.read_exact(&mut before).await?;
    media.write_all(b"ready").await?;
    response.read_exact(&mut before).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let sent_application_frames = client_conn.stats().frame_tx.stream;

    // This adapter acts for the fixture's own authenticated peer. It changes
    // routing of already encrypted QUIC control packets, without a transport
    // fork, forged authentication, or writes to either application stream.
    let mut relay_client = ClientBuilder::new(
        relay_url,
        client.secret_key().clone(),
        client.dns_resolver()?.clone(),
    )
    .tls_client_config(
        iroh::tls::CaTlsConfig::default()
            .client_config(iroh_relay::tls::default_provider())?,
    )
    .connect()
    .await?;
    let relay_received = Arc::new(AtomicUsize::new(0));
    let relay_sent = Arc::new(AtomicUsize::new(0));
    let routing = tokio::spawn({
        let proxy = proxy.clone();
        let relay_received = relay_received.clone();
        let relay_sent = relay_sent.clone();
        let server_id = server.id();
        async move {
            loop {
                tokio::select! {
                    Some(packet) = packets_rx.recv() => {
                        relay_client.send(ClientToRelayMsg::Datagrams { dst_endpoint_id: server_id, datagrams: packet.into() }).await?;
                        relay_sent.fetch_add(1, Ordering::SeqCst);
                    }
                    message = relay_client.next() => {
                        match message.context("relay client closed")?? {
                            RelayToClientMsg::Datagrams { remote_endpoint_id, datagrams } if remote_endpoint_id == server_id => {
                                relay_received.fetch_add(datagrams.contents.len(), Ordering::SeqCst);
                                let segment = datagrams.segment_size.map(|n| usize::from(n.get())).unwrap_or(datagrams.contents.len());
                                for bytes in datagrams.contents.chunks(segment) { proxy.send_to(bytes, client_addr).await?; }
                            }
                            RelayToClientMsg::Ping(value) => relay_client.send(ClientToRelayMsg::Pong(value)).await?,
                            _ => {}
                        }
                    }
                }
            }
            #[allow(unreachable_code)]
            anyhow::Ok(())
        }
    });
    let outcome = async {
        // Keep the original path observation without consuming path events. The
        // restriction must hold without a watcher noticing a change in time.
        let observed_ip = server_conn.paths().get(server_path)
            .is_some_and(|p| p.is_ip());
        ensure!(observed_ip);
        drop_direct.store(true, Ordering::SeqCst);
        let payload = vec![0x5a; 256 * 1024];
        let queued = if buffered {
            let before = server_conn.stats().frame_tx.stream;
            // Fill a window smaller than the congestion window. Dropping its
            // first flight leaves only unacknowledged bytes at migration, so
            // loss recovery must retransmit them rather than send new offsets.
            let queued = media.write(&payload).await?;
            ensure!(queued > 0 && queued < payload.len());
            tokio::time::timeout(WAIT, async {
                while dropped.load(Ordering::SeqCst) == 0
                    || server_conn.stats().frame_tx.stream <= before
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.context("no outstanding direct data before migration")?;
            queued
        } else { 0 };
        let received_pings = server_conn.stats().frame_rx.ping;
        through_relay.store(true, Ordering::SeqCst);
        tokio::time::timeout(WAIT, async {
            // Sender submission alone is not delivery: require the server to
            // process authenticated control after the adapter changes route.
            while relay_sent.load(Ordering::SeqCst) < 3
                || server_conn.stats().frame_rx.ping <= received_pings
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.context("relayed control did not reach the server")?;
        // Forwarded server packets reset the client's keep-alive timer, so
        // start them only after the server has received relayed PINGs.
        forward_control.store(buffered, Ordering::SeqCst);
        ensure!(
            client_conn.stats().frame_tx.stream == sent_application_frames,
            "adapter forwarded application frames instead of only control"
        );
        let queued = if buffered { queued } else {
            media.write(&payload[..65536]).await?
        };
        ensure!(queued > 0);
        if allow_migration {
            let mut actual = vec![0; queued];
            tokio::time::timeout(WAIT, response.read_exact(&mut actual))
                .await.context("migration control failed to relay data")??;
            ensure!(actual == payload[..queued]);
            println!("MIGRATION CONTROL: {queued} synthetic bytes relayed with Sticky({server_path})");
        } else {
            // Wait through several PTOs with pending data. Even one received
            // byte is a failure, including data buffered before route change.
            let mut byte = [0];
            let received = tokio::time::timeout(super::direct::STALL,
                response.read_exact(&mut byte)).await;
            ensure!(!matches!(received, Ok(Ok(_))), "pinned application data crossed relay");
            println!("MIGRATION BLOCKED: queued={queued}, buffered={buffered}, stale_ip_observation={observed_ip}, relayed_control_packets={}, dropped_direct_bytes={}, server_stream_frames={}, lost_packets={}",
                relay_sent.load(Ordering::SeqCst), dropped.load(Ordering::SeqCst),
                server_conn.stats().frame_tx.stream, server_conn.stats().lost_packets);
        }
        ensure!(client_conn.stats().frame_tx.stream == sent_application_frames,
            "adapter forwarded application data during observation");
        anyhow::Ok(())
    }.await;
    client_conn.close(0u32.into(), b"done");
    server_conn.close(0u32.into(), b"done");
    tokio::join!(client.close(), server.close());
    drop((
        request,
        response,
        media,
        incoming,
        client_conn,
        server_conn,
        client,
        server,
    ));
    forward.abort();
    routing.abort();
    relay.shutdown().await?;
    // Audit after closing every handle, including failures; no buffered tail is
    // allowed to escape the packet-level oracle.
    let summary = super::qlog::check(&output, allow_migration, 2).await?;
    outcome?;
    if buffered {
        ensure!(
            summary.retransmitted_stream_frames > 0,
            "buffered migration case did not exercise retransmitted STREAM data"
        );
    }
    Ok(())
}
