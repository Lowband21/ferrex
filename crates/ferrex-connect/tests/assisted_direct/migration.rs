//! Characterize same-PathId migration using only public APIs and owned packets.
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

pub async fn run() -> Result<()> {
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
    .join("migration-counterexample");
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
        .spawn(async move |_| counterexample(output).await)?
        .await?;
    super::lab::stop_capture(&mut capture).await?;
    lab.cleanup();
    result
}

async fn counterexample(output: PathBuf) -> Result<()> {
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
    let (packets_tx, mut packets_rx) = mpsc::channel::<Vec<u8>>(64);
    let forward = tokio::spawn({
        let proxy = proxy.clone();
        let through_relay = through_relay.clone();
        async move {
            let mut bytes = vec![0; 65536];
            loop {
                let (size, from) = proxy.recv_from(&mut bytes).await?;
                if from == server_addr {
                    if !through_relay.load(Ordering::SeqCst) {
                        proxy.send_to(&bytes[..size], client_addr).await?;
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
    let (client_conn, server_conn) = tokio::time::timeout(WAIT, async {
        tokio::try_join!(
            async { client.connect(target, ALPN).await.context("direct dial") },
            async {
                server
                    .accept()
                    .await
                    .context("server closed")?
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
    let routing = tokio::spawn({
        let proxy = proxy.clone();
        let relay_received = relay_received.clone();
        let server_id = server.id();
        async move {
            loop {
                tokio::select! {
                    Some(packet) = packets_rx.recv() => {
                        relay_client.send(ClientToRelayMsg::Datagrams { dst_endpoint_id: server_id, datagrams: packet.into() }).await?;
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
    through_relay.store(true, Ordering::SeqCst);
    tokio::time::timeout(WAIT, async {
        while relay_received.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("control-packet migration did not reach relay")?;
    ensure!(
        client_conn.stats().frame_tx.stream == sent_application_frames,
        "adapter forwarded application frames instead of only control"
    );
    let still_labelled_ip = server_conn
        .paths()
        .get(server_path)
        .is_some_and(|p| p.is_ip());
    println!(
        "after control migration: server path={server_path}, PathList still labels IP={still_labelled_ip}, relayed response bytes={}",
        relay_received.load(Ordering::SeqCst)
    );
    // Affinity has never been changed. Direct responses through the proxy have
    // been disabled. Receiving this payload proves the sender used the relay.
    let payload = vec![0x5a; 65536];
    media.write_all(&payload).await?;
    let mut actual = vec![0; payload.len()];
    tokio::time::timeout(WAIT, response.read_exact(&mut actual))
        .await
        .context("pinned payload did not cross migrated path")??;
    ensure!(actual == payload);
    println!(
        "COUNTEREXAMPLE: {} synthetic application bytes delivered through relay while Sticky({server_path}) was unchanged",
        actual.len()
    );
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
    super::qlog::check(&output, true, 2).await?;
    Ok(())
}
